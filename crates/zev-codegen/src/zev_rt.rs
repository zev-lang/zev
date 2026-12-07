use std::fs;
use std::path::PathBuf;
use std::process::Command;

pub const ZEV_RT_C: &str = r#"
#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <dirent.h>
#include <fcntl.h>
#ifdef __linux__
#include <sys/epoll.h>
#else
#include <poll.h>
#endif
#include <pthread.h>
#include <unistd.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>

int32_t zev_tcp_bind(uint16_t port) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    int opt = 1;
    setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &opt, sizeof(opt));
    struct sockaddr_in addr = {0};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_ANY);
    addr.sin_port = htons(port);
    if (bind(fd, (struct sockaddr*)&addr, sizeof(addr)) < 0 || listen(fd, 128) < 0) {
        perror("zev_tcp_bind");
        abort();
    }
    return fd;
}

uint16_t zev_tcp_local_port(int32_t fd) {
    struct sockaddr_in addr = {0};
    socklen_t len = sizeof(addr);
    getsockname(fd, (struct sockaddr*)&addr, &len);
    return ntohs(addr.sin_port);
}

int32_t zev_tcp_accept(int32_t fd) {
    return accept(fd, NULL, NULL);
}

int32_t zev_tcp_connect(const char* host, uint16_t port) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in addr = {0};
    addr.sin_family = AF_INET;
    addr.sin_port = htons(port);
    inet_pton(AF_INET, host, &addr.sin_addr);
    if (connect(fd, (struct sockaddr*)&addr, sizeof(addr)) < 0) {
        perror("zev_tcp_connect");
        abort();
    }
    return fd;
}

int64_t zev_tcp_read(int32_t fd, uint8_t* ptr, int64_t len) {
    return (int64_t)read(fd, ptr, (size_t)len);
}

int64_t zev_tcp_write_all(int32_t fd, const char* data) {
    return (int64_t)write(fd, data, strlen(data));
}

void zev_tcp_close(int32_t fd) {
    close(fd);
}

void* zev_file_create(const char* path) {
    FILE* fp = fopen(path, "wb");
    if (!fp) { perror("zev_file_create"); abort(); }
    return (void*)fp;
}

void* zev_file_open(const char* path) {
    FILE* fp = fopen(path, "rb");
    if (!fp) { perror("zev_file_open"); abort(); }
    return (void*)fp;
}

void zev_file_write_str(void* fp, const char* s) {
    fwrite(s, 1, strlen(s), (FILE*)fp);
}

int64_t zev_file_read(void* fp, uint8_t* ptr, int64_t len) {
    return (int64_t)fread(ptr, 1, (size_t)len, (FILE*)fp);
}

void zev_file_close(void* fp) {
    fclose((FILE*)fp);
}

typedef struct {
    void* buf;
    size_t elem_sz;
    size_t cap;
    size_t head;
    size_t tail;
    size_t count;
    bool closed;
    pthread_mutex_t mu;
    pthread_cond_t not_empty;
    pthread_cond_t not_full;
} ZevRtChannel;

void* zev_chan_new(int64_t cap, int64_t elem_sz) {
    ZevRtChannel* ch = (ZevRtChannel*)calloc(1, sizeof(ZevRtChannel));
    ch->cap = cap > 0 ? (size_t)cap : 16;
    ch->elem_sz = elem_sz > 0 ? (size_t)elem_sz : 8;
    ch->buf = calloc(ch->cap, ch->elem_sz);
    pthread_mutex_init(&ch->mu, NULL);
    pthread_cond_init(&ch->not_empty, NULL);
    pthread_cond_init(&ch->not_full, NULL);
    return ch;
}

void zev_chan_send(void* raw, const void* val) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    pthread_mutex_lock(&ch->mu);
    while (ch->count == ch->cap && !ch->closed) {
        pthread_cond_wait(&ch->not_full, &ch->mu);
    }
    if (!ch->closed) {
        memcpy((uint8_t*)ch->buf + ch->tail * ch->elem_sz, val, ch->elem_sz);
        ch->tail = (ch->tail + 1) % ch->cap;
        ch->count++;
        pthread_cond_signal(&ch->not_empty);
    }
    pthread_mutex_unlock(&ch->mu);
}

void zev_chan_recv(void* raw, void* out) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    pthread_mutex_lock(&ch->mu);
    while (ch->count == 0 && !ch->closed) {
        pthread_cond_wait(&ch->not_empty, &ch->mu);
    }
    if (ch->count > 0) {
        memcpy(out, (uint8_t*)ch->buf + ch->head * ch->elem_sz, ch->elem_sz);
        ch->head = (ch->head + 1) % ch->cap;
        ch->count--;
        pthread_cond_signal(&ch->not_full);
    } else {
        memset(out, 0, ch->elem_sz);
    }
    pthread_mutex_unlock(&ch->mu);
}

void zev_chan_close(void* raw) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    pthread_mutex_lock(&ch->mu);
    ch->closed = true;
    pthread_cond_broadcast(&ch->not_empty);
    pthread_cond_broadcast(&ch->not_full);
    pthread_mutex_unlock(&ch->mu);
}

bool zev_chan_try_send(void* raw, const void* val) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    pthread_mutex_lock(&ch->mu);
    if (ch->closed || ch->count == ch->cap) {
        pthread_mutex_unlock(&ch->mu);
        return false;
    }
    memcpy((uint8_t*)ch->buf + ch->tail * ch->elem_sz, val, ch->elem_sz);
    ch->tail = (ch->tail + 1) % ch->cap;
    ch->count++;
    pthread_cond_signal(&ch->not_empty);
    pthread_mutex_unlock(&ch->mu);
    return true;
}

bool zev_chan_recv_opt(void* raw, void* out) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    pthread_mutex_lock(&ch->mu);
    while (ch->count == 0 && !ch->closed) {
        pthread_cond_wait(&ch->not_empty, &ch->mu);
    }
    if (ch->count > 0) {
        memcpy(out, (uint8_t*)ch->buf + ch->head * ch->elem_sz, ch->elem_sz);
        ch->head = (ch->head + 1) % ch->cap;
        ch->count--;
        pthread_cond_signal(&ch->not_full);
        pthread_mutex_unlock(&ch->mu);
        return true;
    }
    memset(out, 0, ch->elem_sz);
    pthread_mutex_unlock(&ch->mu);
    return false;
}

bool zev_chan_try_recv(void* raw, void* out) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    pthread_mutex_lock(&ch->mu);
    if (ch->count == 0) {
        memset(out, 0, ch->elem_sz);
        pthread_mutex_unlock(&ch->mu);
        return false;
    }
    memcpy(out, (uint8_t*)ch->buf + ch->head * ch->elem_sz, ch->elem_sz);
    ch->head = (ch->head + 1) % ch->cap;
    ch->count--;
    pthread_cond_signal(&ch->not_full);
    pthread_mutex_unlock(&ch->mu);
    return true;
}

typedef struct {
    pthread_t* threads;
    size_t count;
    size_t cap;
} ZevRtScope;

typedef struct {
    void* (*fn)(void*);
    void* env;
} ZevRtClosureCall;

static void* zev_scope_trampoline(void* raw) {
    ZevRtClosureCall* c = (ZevRtClosureCall*)raw;
    void* (*fn)(void*) = c->fn;
    void* env = c->env;
    free(c);
    return fn(env);
}

void* zev_scope_new(void) {
    return calloc(1, sizeof(ZevRtScope));
}

void zev_scope_spawn(void* raw, void* fn_ptr, void* env_ptr) {
    ZevRtScope* s = (ZevRtScope*)raw;
    if (s->count == s->cap) {
        size_t next_cap = s->cap > 0 ? s->cap * 2 : 16;
        s->threads = (pthread_t*)realloc(s->threads, next_cap * sizeof(pthread_t));
        s->cap = next_cap;
    }
    ZevRtClosureCall* c = (ZevRtClosureCall*)malloc(sizeof(ZevRtClosureCall));
    c->fn = (void* (*)(void*))fn_ptr;
    c->env = env_ptr;
    pthread_create(&s->threads[s->count++], NULL, zev_scope_trampoline, c);
}

void zev_scope_join(void* raw) {
    ZevRtScope* s = (ZevRtScope*)raw;
    for (size_t i = 0; i < s->count; i++) {
        pthread_join(s->threads[i], NULL);
    }
    free(s->threads);
    free(s);
}

typedef struct {
    void* data;
    int64_t rows;
    int64_t cols;
    int64_t len;
} ZevRtTensor;

void zev_contract_fail(const char* kind) {
    fprintf(stderr, "zev: contract `%s` failed\n", kind);
    abort();
}

void zev_npu_matmul_f32(const ZevRtTensor* a, const ZevRtTensor* b, ZevRtTensor* out) {
    if (a->cols != b->rows) {
        fprintf(stderr, "zev: tensor matmul shape mismatch (%lld vs %lld)\n", (long long)a->cols, (long long)b->rows);
        abort();
    }
    int64_t len = a->rows * b->cols;
    float* c = (float*)calloc((size_t)(len > 0 ? len : 1), sizeof(float));
    float* ap = (float*)a->data;
    float* bp = (float*)b->data;
    for (int64_t i = 0; i < a->rows; i++) {
        for (int64_t j = 0; j < b->cols; j++) {
            float acc = 0.0f;
            for (int64_t k = 0; k < a->cols; k++) {
                acc += ap[i * a->cols + k] * bp[k * b->cols + j];
            }
            c[i * b->cols + j] = acc;
        }
    }
    *out = (ZevRtTensor){ .data = c, .rows = a->rows, .cols = b->cols, .len = len };
}

void zev_npu_relu_f32(const ZevRtTensor* a, ZevRtTensor* out) {
    float* c = (float*)calloc((size_t)(a->len > 0 ? a->len : 1), sizeof(float));
    float* ap = (float*)a->data;
    for (int64_t i = 0; i < a->len; i++) {
        float v = ap[i];
        c[i] = v > 0.0f ? v : 0.0f;
    }
    *out = (ZevRtTensor){ .data = c, .rows = a->rows, .cols = a->cols, .len = a->len };
}

void zev_npu_matmul_i32(const ZevRtTensor* a, const ZevRtTensor* b, ZevRtTensor* out) {
    if (a->cols != b->rows) {
        fprintf(stderr, "zev: tensor matmul shape mismatch (%lld vs %lld)\n", (long long)a->cols, (long long)b->rows);
        abort();
    }
    int64_t len = a->rows * b->cols;
    int32_t* c = (int32_t*)calloc((size_t)(len > 0 ? len : 1), sizeof(int32_t));
    int32_t* ap = (int32_t*)a->data;
    int32_t* bp = (int32_t*)b->data;
    for (int64_t i = 0; i < a->rows; i++) {
        for (int64_t j = 0; j < b->cols; j++) {
            int32_t acc = 0;
            for (int64_t k = 0; k < a->cols; k++) {
                acc += ap[i * a->cols + k] * bp[k * b->cols + j];
            }
            c[i * b->cols + j] = acc;
        }
    }
    *out = (ZevRtTensor){ .data = c, .rows = a->rows, .cols = b->cols, .len = len };
}

void zev_npu_relu_i32(const ZevRtTensor* a, ZevRtTensor* out) {
    int32_t* c = (int32_t*)calloc((size_t)(a->len > 0 ? a->len : 1), sizeof(int32_t));
    int32_t* ap = (int32_t*)a->data;
    for (int64_t i = 0; i < a->len; i++) {
        int32_t v = ap[i];
        c[i] = v > 0 ? v : 0;
    }
    *out = (ZevRtTensor){ .data = c, .rows = a->rows, .cols = a->cols, .len = a->len };
}

typedef struct {
    pthread_mutex_t mu;
    pthread_cond_t work_cv;
    pthread_cond_t done_cv;
    pthread_once_t once;
    size_t num_workers;
    uint64_t gen;
    size_t pending;
    void (*fn)(int64_t, void*);
    void* ctx;
    int64_t total;
    size_t parts;
} ZevRtPool;

static ZevRtPool g_zev_pool = {
    .mu = PTHREAD_MUTEX_INITIALIZER,
    .work_cv = PTHREAD_COND_INITIALIZER,
    .done_cv = PTHREAD_COND_INITIALIZER,
    .once = PTHREAD_ONCE_INIT,
    .num_workers = 0,
    .gen = 0,
    .pending = 0,
    .fn = NULL,
    .ctx = NULL,
    .total = 0,
    .parts = 0,
};

static void* zev_pool_worker(void* raw) {
    size_t wid = (size_t)(uintptr_t)raw;
    uint64_t seen_gen = 0;
    for (;;) {
        pthread_mutex_lock(&g_zev_pool.mu);
        while (g_zev_pool.gen == seen_gen) {
            pthread_cond_wait(&g_zev_pool.work_cv, &g_zev_pool.mu);
        }
        seen_gen = g_zev_pool.gen;
        void (*fn)(int64_t, void*) = g_zev_pool.fn;
        void* ctx = g_zev_pool.ctx;
        int64_t total = g_zev_pool.total;
        size_t parts = g_zev_pool.parts;
        pthread_mutex_unlock(&g_zev_pool.mu);

        if (wid < parts) {
            int64_t chunk = (total + (int64_t)parts - 1) / (int64_t)parts;
            int64_t s = (int64_t)wid * chunk;
            int64_t e = s + chunk;
            if (e > total) e = total;
            for (int64_t i = s; i < e; i++) {
                fn(i, ctx);
            }
        }

        pthread_mutex_lock(&g_zev_pool.mu);
        if (g_zev_pool.pending > 0) {
            g_zev_pool.pending--;
            if (g_zev_pool.pending == 0) {
                pthread_cond_signal(&g_zev_pool.done_cv);
            }
        }
        pthread_mutex_unlock(&g_zev_pool.mu);
    }
    return NULL;
}

static void zev_pool_init(void) {
    long ncpu = sysconf(_SC_NPROCESSORS_ONLN);
    size_t nt = ncpu > 1 ? (size_t)ncpu : 2;
    if (nt > 16) nt = 16;
    g_zev_pool.num_workers = nt;
    for (size_t i = 0; i < nt; i++) {
        pthread_t t;
        pthread_create(&t, NULL, zev_pool_worker, (void*)(uintptr_t)i);
        pthread_detach(t);
    }
}

static pthread_mutex_t g_zev_pool_call_mu = PTHREAD_MUTEX_INITIALIZER;

void zev_gpu_parallel_for(int64_t total, void* fn_ptr, void* ctx) {
    void (*fn)(int64_t, void*) = (void (*)(int64_t, void*))fn_ptr;
    if (total < 256) {
        for (int64_t i = 0; i < total; i++) {
            fn(i, ctx);
        }
        return;
    }
    pthread_mutex_lock(&g_zev_pool_call_mu);
    pthread_once(&g_zev_pool.once, zev_pool_init);
    pthread_mutex_lock(&g_zev_pool.mu);
    size_t parts = g_zev_pool.num_workers;
    if (parts > (size_t)total) parts = (size_t)total;
    g_zev_pool.fn = fn;
    g_zev_pool.ctx = ctx;
    g_zev_pool.total = total;
    g_zev_pool.parts = parts;
    g_zev_pool.pending = g_zev_pool.num_workers;
    g_zev_pool.gen++;
    pthread_cond_broadcast(&g_zev_pool.work_cv);
    while (g_zev_pool.pending > 0) {
        pthread_cond_wait(&g_zev_pool.done_cv, &g_zev_pool.mu);
    }
    pthread_mutex_unlock(&g_zev_pool.mu);
    pthread_mutex_unlock(&g_zev_pool_call_mu);
}

char* zev_fs_list_dir(const char* path) {
    if (!path) return NULL;
    DIR* d = opendir(path);
    if (!d) return NULL;
    size_t cap = 256;
    size_t len = 0;
    char* buf = (char*)malloc(cap);
    if (!buf) {
        closedir(d);
        return NULL;
    }
    struct dirent* ent;
    while ((ent = readdir(d)) != NULL) {
        const char* name = ent->d_name;
        if (strcmp(name, ".") == 0 || strcmp(name, "..") == 0) continue;
        size_t nlen = strlen(name);
        if (len + nlen + 2 > cap) {
            while (len + nlen + 2 > cap) cap *= 2;
            char* nb = (char*)realloc(buf, cap);
            if (!nb) {
                free(buf);
                closedir(d);
                return NULL;
            }
            buf = nb;
        }
        memcpy(buf + len, name, nlen);
        len += nlen;
        buf[len++] = '\n';
    }
    closedir(d);
    if (len == 0) {
        free(buf);
        return NULL;
    }
    buf[len] = '\0';
    return buf;
}

char* zev_fmt_i64(int64_t v) {
    char* b = (char*)malloc(32);
    if (!b) return NULL;
    snprintf(b, 32, "%lld", (long long)v);
    return b;
}

char* zev_fmt_u64(uint64_t v) {
    char* b = (char*)malloc(32);
    if (!b) return NULL;
    snprintf(b, 32, "%llu", (unsigned long long)v);
    return b;
}

char* zev_fmt_f64(double v) {
    char* b = (char*)malloc(64);
    if (!b) return NULL;
    snprintf(b, 64, "%g", v);
    return b;
}

char* zev_fmt_bool(bool v) {
    const char* s = v ? "true" : "false";
    size_t n = strlen(s) + 1;
    char* b = (char*)malloc(n);
    if (!b) return NULL;
    memcpy(b, s, n);
    return b;
}

char* zev_fmt_join(int32_t count, const char** parts, const uint8_t* owned) {
    size_t total = 0;
    for (int32_t i = 0; i < count; i++) {
        if (parts[i]) total += strlen(parts[i]);
    }
    char* out = (char*)malloc(total + 1);
    if (!out) return NULL;
    size_t off = 0;
    for (int32_t i = 0; i < count; i++) {
        if (parts[i]) {
            size_t len = strlen(parts[i]);
            memcpy(out + off, parts[i], len);
            off += len;
            if (owned && owned[i]) free((void*)parts[i]);
        }
    }
    out[off] = '\0';
    return out;
}

int32_t zev_net_set_nonblocking(int32_t fd) {
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags < 0) return -1;
    return fcntl(fd, F_SETFL, flags | O_NONBLOCK);
}

int32_t zev_evloop_new(void) {
#ifdef __linux__
    return epoll_create1(0);
#else
    return -1;
#endif
}

int32_t zev_evloop_add(int32_t loop_fd, int32_t fd, uint32_t events) {
#ifdef __linux__
    struct epoll_event ev;
    memset(&ev, 0, sizeof(ev));
    if (events & 1u) ev.events |= EPOLLIN;
    if (events & 2u) ev.events |= EPOLLOUT;
    ev.data.fd = fd;
    return epoll_ctl(loop_fd, EPOLL_CTL_ADD, fd, &ev);
#else
    (void)loop_fd; (void)fd; (void)events;
    return -1;
#endif
}

int32_t zev_evloop_mod(int32_t loop_fd, int32_t fd, uint32_t events) {
#ifdef __linux__
    struct epoll_event ev;
    memset(&ev, 0, sizeof(ev));
    if (events & 1u) ev.events |= EPOLLIN;
    if (events & 2u) ev.events |= EPOLLOUT;
    ev.data.fd = fd;
    return epoll_ctl(loop_fd, EPOLL_CTL_MOD, fd, &ev);
#else
    (void)loop_fd; (void)fd; (void)events;
    return -1;
#endif
}

int32_t zev_evloop_del(int32_t loop_fd, int32_t fd) {
#ifdef __linux__
    return epoll_ctl(loop_fd, EPOLL_CTL_DEL, fd, NULL);
#else
    (void)loop_fd; (void)fd;
    return -1;
#endif
}

int32_t zev_evloop_wait(int32_t loop_fd, int32_t* out_fds, uint32_t* out_events, int32_t max_events, int32_t timeout_ms) {
#ifdef __linux__
    if (max_events <= 0) return 0;
    if (max_events > 256) max_events = 256;
    struct epoll_event evs[256];
    int n = epoll_wait(loop_fd, evs, max_events, timeout_ms);
    if (n <= 0) return n;
    for (int i = 0; i < n; i++) {
        out_fds[i] = evs[i].data.fd;
        uint32_t mask = 0;
        if (evs[i].events & EPOLLIN) mask |= 1u;
        if (evs[i].events & EPOLLOUT) mask |= 2u;
        if (evs[i].events & (EPOLLERR | EPOLLHUP)) mask |= 4u;
        out_events[i] = mask;
    }
    return n;
#else
    (void)loop_fd; (void)out_fds; (void)out_events; (void)max_events; (void)timeout_ms;
    return -1;
#endif
}

void zev_evloop_close(int32_t loop_fd) {
    if (loop_fd >= 0) close(loop_fd);
}
"#;

pub fn ensure_rt_object(cc: &str) -> Result<PathBuf, String> {
    let hash = crate::fnv1a_hash(ZEV_RT_C.as_bytes());
    let dir = crate::cache_dir();
    let obj_path = dir.join(format!("zev_rt_{hash:016x}.o"));
    if obj_path.exists() {
        return Ok(obj_path);
    }
    let _ = fs::create_dir_all(&dir);
    static ZEV_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = ZEV_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_c = std::env::temp_dir().join(format!(
        "zev_rt_{}_{seq}_{hash:016x}.c",
        std::process::id()
    ));
    let tmp_o = dir.join(format!("zev_rt_{hash:016x}.tmp.{}.{seq}.o", std::process::id()));
    fs::write(&tmp_c, ZEV_RT_C).map_err(|e| format!("failed to write zev_rt.c: {e}"))?;
    let status = Command::new(cc)
        .arg("-std=c11")
        .arg("-O2")
        .arg("-c")
        .arg(&tmp_c)
        .arg("-o")
        .arg(&tmp_o)
        .status()
        .map_err(|e| format!("failed to compile zev_rt.c: {e}"))?;
    let _ = fs::remove_file(&tmp_c);
    if !status.success() {
        let _ = fs::remove_file(&tmp_o);
        return Err(format!("`{cc}` failed compiling zev_rt.c: {status}"));
    }
    let _ = fs::rename(&tmp_o, &obj_path);
    Ok(obj_path)
}

pub fn ensure_vk_rt_object(cc: &str) -> Result<PathBuf, String> {
    let vk_body = crate::gpu_vk::emit_vulkan_runtime_c().replacen(
        "static bool zev_vk_dispatch(",
        "bool zev_vk_dispatch(",
        1,
    );
    let vk_c = format!(
        "#include <stdbool.h>\n#include <stdint.h>\n#include <stddef.h>\n#include <stdlib.h>\n#include <string.h>\n{vk_body}"
    );
    let hash = crate::fnv1a_hash(vk_c.as_bytes());
    let dir = crate::cache_dir();
    let obj_path = dir.join(format!("zev_vk_rt_{hash:016x}.o"));
    if obj_path.exists() {
        return Ok(obj_path);
    }
    let _ = fs::create_dir_all(&dir);
    let tmp_c = std::env::temp_dir().join(format!("zev_vk_rt_{}_{hash:016x}.c", std::process::id()));
    let tmp_o = dir.join(format!("zev_vk_rt_{hash:016x}.tmp.{}.o", std::process::id()));
    fs::write(&tmp_c, &vk_c).map_err(|e| format!("failed to write zev_vk_rt.c: {e}"))?;
    let status = Command::new(cc)
        .arg("-std=c11")
        .arg("-O2")
        .arg("-c")
        .arg(&tmp_c)
        .arg("-o")
        .arg(&tmp_o)
        .status()
        .map_err(|e| format!("failed to compile zev_vk_rt.c: {e}"))?;
    let _ = fs::remove_file(&tmp_c);
    if !status.success() {
        let _ = fs::remove_file(&tmp_o);
        return Err(format!("`{cc}` failed compiling zev_vk_rt.c: {status}"));
    }
    let _ = fs::rename(&tmp_o, &obj_path);
    Ok(obj_path)
}
