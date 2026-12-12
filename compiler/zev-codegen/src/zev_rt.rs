use std::fs;
use std::path::PathBuf;
use std::process::Command;

pub const ZEV_RT_C: &str = r#"
#if !defined(_POSIX_C_SOURCE) && !defined(__APPLE__) && !defined(_WIN32)
#define _POSIX_C_SOURCE 200809L
#endif
#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <stdatomic.h>
#include <io.h>
#include <process.h>
typedef SRWLOCK pthread_mutex_t;
typedef CONDITION_VARIABLE pthread_cond_t;
typedef struct { SRWLOCK lock; volatile LONG exclusive; } zev_rwlock_t;
typedef HANDLE pthread_t;
typedef INIT_ONCE pthread_once_t;
#define PTHREAD_MUTEX_INITIALIZER SRWLOCK_INIT
#define PTHREAD_COND_INITIALIZER CONDITION_VARIABLE_INIT
#define PTHREAD_ONCE_INIT INIT_ONCE_STATIC_INIT
static inline int pthread_mutex_init(pthread_mutex_t* m, const void* a) { (void)a; InitializeSRWLock(m); return 0; }
static inline int pthread_mutex_destroy(pthread_mutex_t* m) { (void)m; return 0; }
static inline int pthread_mutex_lock(pthread_mutex_t* m) { AcquireSRWLockExclusive(m); return 0; }
static inline int pthread_mutex_trylock(pthread_mutex_t* m) { return TryAcquireSRWLockExclusive(m) ? 0 : 1; }
static inline int pthread_mutex_unlock(pthread_mutex_t* m) { ReleaseSRWLockExclusive(m); return 0; }
static inline int pthread_cond_init(pthread_cond_t* c, const void* a) { (void)a; InitializeConditionVariable(c); return 0; }
static inline int pthread_cond_destroy(pthread_cond_t* c) { (void)c; return 0; }
static inline int pthread_cond_wait(pthread_cond_t* c, pthread_mutex_t* m) { SleepConditionVariableSRW(c, m, INFINITE, 0); return 0; }
static inline int pthread_cond_signal(pthread_cond_t* c) { WakeConditionVariable(c); return 0; }
static inline int pthread_cond_broadcast(pthread_cond_t* c) { WakeAllConditionVariable(c); return 0; }
typedef struct { void* (*fn)(void*); void* arg; } zev_win_thread_arg_t;
static DWORD WINAPI zev_win_thread_trampoline(LPVOID p) {
    zev_win_thread_arg_t a = *(zev_win_thread_arg_t*)p;
    free(p);
    a.fn(a.arg);
    return 0;
}
static inline int pthread_create(pthread_t* t, const void* a, void* (*fn)(void*), void* arg) {
    (void)a;
    zev_win_thread_arg_t* p = (zev_win_thread_arg_t*)malloc(sizeof(zev_win_thread_arg_t));
    if (!p) return -1;
    p->fn = fn; p->arg = arg;
    HANDLE h = CreateThread(NULL, 0, zev_win_thread_trampoline, p, 0, NULL);
    if (!h) { free(p); return -1; }
    *t = h;
    return 0;
}
static inline int pthread_join(pthread_t t, void** res) { (void)res; WaitForSingleObject(t, INFINITE); CloseHandle(t); return 0; }
static inline int pthread_detach(pthread_t t) { CloseHandle(t); return 0; }
static BOOL CALLBACK zev_win_once_cb(PINIT_ONCE o, PVOID p, PVOID* ctx) { (void)o; (void)ctx; ((void (*)(void))p)(); return TRUE; }
static inline int pthread_once(pthread_once_t* o, void (*fn)(void)) { InitOnceExecuteOnce(o, zev_win_once_cb, (PVOID)fn, NULL); return 0; }
static inline int pthread_atfork(void (*a)(void), void (*b)(void), void (*c)(void)) { (void)a; (void)b; (void)c; return 0; }
#define close closesocket
#else
#include <dirent.h>
#include <fcntl.h>
#include <sys/wait.h>
#include <time.h>
#ifdef __linux__
#include <sys/epoll.h>
#elif defined(__APPLE__)
#include <sys/event.h>
#include <sys/time.h>
#else
#include <poll.h>
#endif
#include <pthread.h>
#include <stdatomic.h>
#include <unistd.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <netdb.h>
#endif

int32_t zev_tcp_bind(uint16_t port) {
#ifdef _WIN32
    WSADATA wsa;
    WSAStartup(MAKEWORD(2, 2), &wsa);
#endif
    int fd = (int)socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) {
        return -1;
    }
    int opt = 1;
    setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, (const char*)&opt, sizeof(opt));
    struct sockaddr_in addr = {0};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_ANY);
    addr.sin_port = htons(port);
    if (bind(fd, (struct sockaddr*)&addr, sizeof(addr)) < 0 || listen(fd, 128) < 0) {
        close(fd);
        return -1;
    }
    return fd;
}

uint16_t zev_tcp_local_port(int32_t fd) {
    struct sockaddr_in addr = {0};
    socklen_t len = sizeof(addr);
    if (getsockname(fd, (struct sockaddr*)&addr, &len) < 0) {
        return 0;
    }
    return ntohs(addr.sin_port);
}

int32_t zev_tcp_accept(int32_t fd) {
    return (int32_t)accept(fd, NULL, NULL);
}

int64_t zev_tcp_read(int32_t fd, void* buf, int64_t len) {
#ifdef _WIN32
    return (int64_t)recv((SOCKET)fd, (char*)buf, (int)len, 0);
#else
    return (int64_t)read(fd, buf, (size_t)len);
#endif
}

int64_t zev_tcp_write(int32_t fd, const void* buf, int64_t len) {
#ifdef _WIN32
    return (int64_t)send((SOCKET)fd, (const char*)buf, (int)len, 0);
#else
    return (int64_t)write(fd, buf, (size_t)len);
#endif
}

int32_t zev_tcp_close(int32_t fd) {
#ifdef _WIN32
    return closesocket((SOCKET)fd);
#else
    return close(fd);
#endif
}

int32_t zev_tcp_connect(const char* host, uint16_t port) {
    if (!host) {
        return -1;
    }
#ifdef _WIN32
    WSADATA wsa;
    WSAStartup(MAKEWORD(2, 2), &wsa);
#endif
    char port_buf[16];
    snprintf(port_buf, sizeof(port_buf), "%u", (unsigned)port);
    struct addrinfo hints = {0};
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    struct addrinfo* res = NULL;
    int gai = getaddrinfo(host, port_buf, &hints, &res);
    if (gai != 0 || !res) {
        return -1;
    }
    int fd = -1;
    for (struct addrinfo* p = res; p != NULL; p = p->ai_next) {
        fd = socket(p->ai_family, p->ai_socktype, p->ai_protocol);
        if (fd < 0) continue;
        if (connect(fd, p->ai_addr, p->ai_addrlen) == 0) {
            break;
        }
        close(fd);
        fd = -1;
    }
    freeaddrinfo(res);
    return fd;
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
    if (cap <= 0 || elem_sz < 0) {
        fprintf(stderr, "zev_chan_new: invalid capacity (%lld) or element size (%lld)\n",
                (long long)cap, (long long)elem_sz);
        abort();
    }
    ZevRtChannel* ch = (ZevRtChannel*)calloc(1, sizeof(ZevRtChannel));
    if (!ch) {
        fprintf(stderr, "zev_chan_new: out of memory\n");
        abort();
    }
    ch->cap = (size_t)cap;
    ch->elem_sz = (size_t)elem_sz;
    if (ch->elem_sz > 0) {
        if (ch->cap > SIZE_MAX / ch->elem_sz) {
            fprintf(stderr, "zev_chan_new: capacity overflow\n");
            free(ch);
            abort();
        }
        ch->buf = calloc(ch->cap, ch->elem_sz);
        if (!ch->buf) {
            fprintf(stderr, "zev_chan_new: buffer out of memory\n");
            free(ch);
            abort();
        }
    } else {
        ch->buf = NULL;
    }
    pthread_mutex_init(&ch->mu, NULL);
    pthread_cond_init(&ch->not_empty, NULL);
    pthread_cond_init(&ch->not_full, NULL);
    return ch;
}

void zev_chan_free(void* raw) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    if (!ch) return;
    pthread_mutex_destroy(&ch->mu);
    pthread_cond_destroy(&ch->not_empty);
    pthread_cond_destroy(&ch->not_full);
    free(ch->buf);
    free(ch);
}

bool zev_chan_send(void* raw, const void* val) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    if (!ch) return false;
    pthread_mutex_lock(&ch->mu);
    while (ch->count == ch->cap && !ch->closed) {
        pthread_cond_wait(&ch->not_full, &ch->mu);
    }
    if (ch->closed) {
        pthread_mutex_unlock(&ch->mu);
        return false;
    }
    if (ch->elem_sz > 0 && val) {
        memcpy((uint8_t*)ch->buf + ch->tail * ch->elem_sz, val, ch->elem_sz);
    }
    ch->tail = (ch->tail + 1) % ch->cap;
    ch->count++;
    pthread_cond_signal(&ch->not_empty);
    pthread_mutex_unlock(&ch->mu);
    return true;
}

void zev_chan_recv(void* raw, void* out) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    if (!ch) return;
    pthread_mutex_lock(&ch->mu);
    while (ch->count == 0 && !ch->closed) {
        pthread_cond_wait(&ch->not_empty, &ch->mu);
    }
    if (ch->count > 0) {
        if (ch->elem_sz > 0 && out) {
            memcpy(out, (uint8_t*)ch->buf + ch->head * ch->elem_sz, ch->elem_sz);
        }
        ch->head = (ch->head + 1) % ch->cap;
        ch->count--;
        pthread_cond_signal(&ch->not_full);
    } else if (ch->elem_sz > 0 && out) {
        memset(out, 0, ch->elem_sz);
    }
    pthread_mutex_unlock(&ch->mu);
}

void zev_chan_close(void* raw) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    if (!ch) return;
    pthread_mutex_lock(&ch->mu);
    ch->closed = true;
    pthread_cond_broadcast(&ch->not_empty);
    pthread_cond_broadcast(&ch->not_full);
    pthread_mutex_unlock(&ch->mu);
}

bool zev_chan_try_send(void* raw, const void* val) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    if (!ch) return false;
    pthread_mutex_lock(&ch->mu);
    if (ch->closed || ch->count == ch->cap) {
        pthread_mutex_unlock(&ch->mu);
        return false;
    }
    if (ch->elem_sz > 0 && val) {
        memcpy((uint8_t*)ch->buf + ch->tail * ch->elem_sz, val, ch->elem_sz);
    }
    ch->tail = (ch->tail + 1) % ch->cap;
    ch->count++;
    pthread_cond_signal(&ch->not_empty);
    pthread_mutex_unlock(&ch->mu);
    return true;
}

bool zev_chan_recv_opt(void* raw, void* out) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    if (!ch) return false;
    pthread_mutex_lock(&ch->mu);
    while (ch->count == 0 && !ch->closed) {
        pthread_cond_wait(&ch->not_empty, &ch->mu);
    }
    if (ch->count > 0) {
        if (ch->elem_sz > 0 && out) {
            memcpy(out, (uint8_t*)ch->buf + ch->head * ch->elem_sz, ch->elem_sz);
        }
        ch->head = (ch->head + 1) % ch->cap;
        ch->count--;
        pthread_cond_signal(&ch->not_full);
        pthread_mutex_unlock(&ch->mu);
        return true;
    }
    if (ch->elem_sz > 0 && out) {
        memset(out, 0, ch->elem_sz);
    }
    pthread_mutex_unlock(&ch->mu);
    return false;
}

bool zev_chan_try_recv(void* raw, void* out) {
    ZevRtChannel* ch = (ZevRtChannel*)raw;
    if (!ch) return false;
    pthread_mutex_lock(&ch->mu);
    if (ch->count == 0) {
        if (ch->elem_sz > 0 && out) {
            memset(out, 0, ch->elem_sz);
        }
        pthread_mutex_unlock(&ch->mu);
        return false;
    }
    if (ch->elem_sz > 0 && out) {
        memcpy(out, (uint8_t*)ch->buf + ch->head * ch->elem_sz, ch->elem_sz);
    }
    ch->head = (ch->head + 1) % ch->cap;
    ch->count--;
    pthread_cond_signal(&ch->not_full);
    pthread_mutex_unlock(&ch->mu);
    return true;
}

typedef struct {
    pthread_mutex_t mu;
    pthread_t* threads;
    void** envs;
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
    ZevRtScope* s = (ZevRtScope*)calloc(1, sizeof(ZevRtScope));
    if (!s) {
        fprintf(stderr, "zev_scope_new: out of memory\n");
        abort();
    }
    pthread_mutex_init(&s->mu, NULL);
    return s;
}

void zev_scope_spawn(void* raw, void* fn_ptr, void* env_ptr) {
    ZevRtScope* s = (ZevRtScope*)raw;
    if (!s || !fn_ptr) return;
    ZevRtClosureCall* c = (ZevRtClosureCall*)malloc(sizeof(ZevRtClosureCall));
    if (!c) {
        fprintf(stderr, "zev_scope_spawn: out of memory\n");
        abort();
    }
    c->fn = (void* (*)(void*))fn_ptr;
    c->env = env_ptr;

    pthread_mutex_lock(&s->mu);
    if (s->count == s->cap) {
        size_t next_cap = s->cap > 0 ? s->cap * 2 : 16;
        pthread_t* nt = (pthread_t*)realloc(s->threads, next_cap * sizeof(pthread_t));
        if (!nt) {
            pthread_mutex_unlock(&s->mu);
            free(c);
            fprintf(stderr, "zev_scope_spawn: threads out of memory\n");
            abort();
        }
        s->threads = nt;
        void** ne = (void**)realloc(s->envs, next_cap * sizeof(void*));
        if (!ne) {
            pthread_mutex_unlock(&s->mu);
            free(c);
            fprintf(stderr, "zev_scope_spawn: envs out of memory\n");
            abort();
        }
        s->envs = ne;
        s->cap = next_cap;
    }
    pthread_t th;
    int rc = pthread_create(&th, NULL, zev_scope_trampoline, c);
    if (rc != 0) {
        pthread_mutex_unlock(&s->mu);
        free(c);
        fprintf(stderr, "zev_scope_spawn: pthread_create failed (%d)\n", rc);
        abort();
    }
    s->threads[s->count] = th;
    s->envs[s->count] = env_ptr;
    s->count++;
    pthread_mutex_unlock(&s->mu);
}

void zev_scope_join(void* raw) {
    ZevRtScope* s = (ZevRtScope*)raw;
    if (!s) return;
    for (;;) {
        pthread_mutex_lock(&s->mu);
        if (s->count == 0) {
            pthread_mutex_unlock(&s->mu);
            break;
        }
        pthread_t th = s->threads[--s->count];
        void* env = s->envs[s->count];
        pthread_mutex_unlock(&s->mu);
        pthread_join(th, NULL);
        if (env) {
            bool dup = false;
            pthread_mutex_lock(&s->mu);
            for (size_t j = 0; j < s->count; j++) {
                if (s->envs[j] == env) {
                    dup = true;
                    break;
                }
            }
            pthread_mutex_unlock(&s->mu);
            if (!dup) free(env);
        }
    }
    pthread_mutex_destroy(&s->mu);
    free(s->threads);
    free(s->envs);
    free(s);
}

void zev_contract_fail(const char* kind) {
    fprintf(stderr, "zev: contract `%s` failed\n", kind);
    abort();
}

void zev_panic(const char* msg) {
    fprintf(stderr, "zev panic: %s\n", msg ? msg : "(null)");
    abort();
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

static _Thread_local bool g_zev_in_pool_worker = false;
static pthread_mutex_t g_zev_pool_call_mu = PTHREAD_MUTEX_INITIALIZER;

static void zev_pool_atfork_child(void) {
    pthread_mutex_init(&g_zev_pool.mu, NULL);
    pthread_mutex_init(&g_zev_pool_call_mu, NULL);
    pthread_cond_init(&g_zev_pool.work_cv, NULL);
    pthread_cond_init(&g_zev_pool.done_cv, NULL);
    pthread_once_t init_once = PTHREAD_ONCE_INIT;
    g_zev_pool.once = init_once;
    g_zev_pool.num_workers = 0;
    g_zev_pool.gen = 0;
    g_zev_pool.pending = 0;
    g_zev_in_pool_worker = false;
}

static void* zev_pool_worker(void* raw) {
    g_zev_in_pool_worker = true;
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

        if (wid < parts && total > 0 && parts > 0) {
            int64_t chunk = (total - 1) / (int64_t)parts + 1;
            if ((int64_t)wid <= total / chunk) {
                int64_t s = (int64_t)wid * chunk;
                if (s < total) {
                    int64_t e = (s <= total - chunk) ? (s + chunk) : total;
                    for (int64_t i = s; i < e; i++) {
                        fn(i, ctx);
                    }
                }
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
    pthread_atfork(NULL, NULL, zev_pool_atfork_child);
#ifdef _WIN32
    SYSTEM_INFO si;
    GetSystemInfo(&si);
    long ncpu = (long)si.dwNumberOfProcessors;
#else
    long ncpu = sysconf(_SC_NPROCESSORS_ONLN);
#endif
    size_t nt = ncpu > 1 ? (size_t)ncpu : 2;
    if (nt > 16) nt = 16;
    size_t created = 0;
    for (size_t i = 0; i < nt; i++) {
        pthread_t t;
        if (pthread_create(&t, NULL, zev_pool_worker, (void*)(uintptr_t)i) != 0) {
            break;
        }
        pthread_detach(t);
        created++;
    }
    g_zev_pool.num_workers = created;
}

void zev_gpu_parallel_for(int64_t total, void* fn_ptr, void* ctx) {
    void (*fn)(int64_t, void*) = (void (*)(int64_t, void*))fn_ptr;
    if (total <= 0) return;
    if (total < 256 || g_zev_in_pool_worker || pthread_mutex_trylock(&g_zev_pool_call_mu) != 0) {
        for (int64_t i = 0; i < total; i++) {
            fn(i, ctx);
        }
        return;
    }
    pthread_once(&g_zev_pool.once, zev_pool_init);
    if (g_zev_pool.num_workers == 0) {
        pthread_mutex_unlock(&g_zev_pool_call_mu);
        for (int64_t i = 0; i < total; i++) {
            fn(i, ctx);
        }
        return;
    }
    pthread_mutex_lock(&g_zev_pool.mu);
    size_t parts = g_zev_pool.num_workers;
    if ((uint64_t)total < (uint64_t)parts) parts = (size_t)total;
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
#ifdef _WIN32
    size_t plen = strlen(path);
    char* pattern = (char*)malloc(plen + 3);
    if (!pattern) return NULL;
    memcpy(pattern, path, plen);
    if (plen > 0 && (path[plen - 1] == '/' || path[plen - 1] == '\\')) {
        pattern[plen] = '*';
        pattern[plen + 1] = '\0';
    } else {
        pattern[plen] = '\\';
        pattern[plen + 1] = '*';
        pattern[plen + 2] = '\0';
    }
    WIN32_FIND_DATAA ffd;
    HANDLE h = FindFirstFileA(pattern, &ffd);
    free(pattern);
    if (h == INVALID_HANDLE_VALUE) return NULL;
    size_t cap = 256;
    size_t len = 0;
    char* buf = (char*)malloc(cap);
    if (!buf) { FindClose(h); return NULL; }
    do {
        const char* name = ffd.cFileName;
        if (strcmp(name, ".") == 0 || strcmp(name, "..") == 0) continue;
        size_t nlen = strlen(name);
        if (len + nlen + 2 > cap) {
            while (len + nlen + 2 > cap) cap *= 2;
            char* nb = (char*)realloc(buf, cap);
            if (!nb) { free(buf); FindClose(h); return NULL; }
            buf = nb;
        }
        memcpy(buf + len, name, nlen);
        len += nlen;
        buf[len++] = '\n';
    } while (FindNextFileA(h, &ffd));
    FindClose(h);
    buf[len] = '\0';
    return buf;
#else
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
    buf[len] = '\0';
    return buf;
#endif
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
    snprintf(b, 64, "%.15g", v);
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
        if (parts[i]) {
            size_t len = strlen(parts[i]);
            if (len > SIZE_MAX - 1 - total) {
                if (owned) {
                    for (int32_t j = 0; j < count; j++) {
                        if (parts[j] && owned[j]) free((void*)parts[j]);
                    }
                }
                return NULL;
            }
            total += len;
        }
    }
    char* out = (char*)malloc(total + 1);
    if (!out) {
        if (owned) {
            for (int32_t i = 0; i < count; i++) {
                if (parts[i] && owned[i]) free((void*)parts[i]);
            }
        }
        return NULL;
    }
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

void zev_eprint(const char* s, int32_t nl) {
    if (s) fputs(s, stderr);
    if (nl) fputc('\n', stderr);
}

int32_t zev_net_set_nonblocking(int32_t fd) {
#ifdef _WIN32
    u_long mode = 1;
    return ioctlsocket((SOCKET)fd, FIONBIO, &mode) == 0 ? 0 : -1;
#else
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags < 0) return -1;
    return fcntl(fd, F_SETFL, flags | O_NONBLOCK);
#endif
}

int32_t zev_evloop_new(void) {
#ifdef __linux__
    return epoll_create1(0);
#elif defined(__APPLE__)
    return kqueue();
#elif defined(_WIN32)
    static volatile LONG g_evloop_seq = 1;
    return (int32_t)InterlockedIncrement(&g_evloop_seq);
#else
    return -1;
#endif
}

#ifdef _WIN32
typedef struct {
    int32_t loop_id;
    SOCKET fd;
    uint32_t events;
} zev_win_ev_entry_t;
static zev_win_ev_entry_t g_win_ev_entries[256];
static int g_win_ev_count = 0;
#endif

int32_t zev_evloop_add(int32_t loop_fd, int32_t fd, uint32_t events) {
#ifdef __linux__
    struct epoll_event ev;
    memset(&ev, 0, sizeof(ev));
    if (events & 1u) ev.events |= EPOLLIN;
    if (events & 2u) ev.events |= EPOLLOUT;
    ev.data.fd = fd;
    return epoll_ctl(loop_fd, EPOLL_CTL_ADD, fd, &ev);
#elif defined(__APPLE__)
    struct kevent evs[2];
    int n = 0;
    if (events & 1u) EV_SET(&evs[n++], (uintptr_t)fd, EVFILT_READ, EV_ADD | EV_ENABLE, 0, 0, NULL);
    if (events & 2u) EV_SET(&evs[n++], (uintptr_t)fd, EVFILT_WRITE, EV_ADD | EV_ENABLE, 0, 0, NULL);
    if (n == 0) return 0;
    return kevent(loop_fd, evs, n, NULL, 0, NULL);
#elif defined(_WIN32)
    if (g_win_ev_count >= 256) return -1;
    g_win_ev_entries[g_win_ev_count].loop_id = loop_fd;
    g_win_ev_entries[g_win_ev_count].fd = (SOCKET)fd;
    g_win_ev_entries[g_win_ev_count].events = events;
    g_win_ev_count++;
    return 0;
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
#elif defined(__APPLE__)
    struct kevent evs[2];
    EV_SET(&evs[0], (uintptr_t)fd, EVFILT_READ, (events & 1u) ? (EV_ADD | EV_ENABLE) : EV_DELETE, 0, 0, NULL);
    EV_SET(&evs[1], (uintptr_t)fd, EVFILT_WRITE, (events & 2u) ? (EV_ADD | EV_ENABLE) : EV_DELETE, 0, 0, NULL);
    return kevent(loop_fd, evs, 2, NULL, 0, NULL);
#elif defined(_WIN32)
    for (int i = 0; i < g_win_ev_count; i++) {
        if (g_win_ev_entries[i].loop_id == loop_fd && g_win_ev_entries[i].fd == (SOCKET)fd) {
            g_win_ev_entries[i].events = events;
            return 0;
        }
    }
    return -1;
#else
    (void)loop_fd; (void)fd; (void)events;
    return -1;
#endif
}

int32_t zev_evloop_del(int32_t loop_fd, int32_t fd) {
#ifdef __linux__
    return epoll_ctl(loop_fd, EPOLL_CTL_DEL, fd, NULL);
#elif defined(__APPLE__)
    struct kevent evs[2];
    EV_SET(&evs[0], (uintptr_t)fd, EVFILT_READ, EV_DELETE, 0, 0, NULL);
    EV_SET(&evs[1], (uintptr_t)fd, EVFILT_WRITE, EV_DELETE, 0, 0, NULL);
    kevent(loop_fd, evs, 2, NULL, 0, NULL);
    return 0;
#elif defined(_WIN32)
    for (int i = 0; i < g_win_ev_count; i++) {
        if (g_win_ev_entries[i].loop_id == loop_fd && g_win_ev_entries[i].fd == (SOCKET)fd) {
            g_win_ev_entries[i] = g_win_ev_entries[--g_win_ev_count];
            return 0;
        }
    }
    return 0;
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
#elif defined(__APPLE__)
    if (max_events <= 0) return 0;
    if (max_events > 256) max_events = 256;
    struct kevent evs[256];
    struct timespec ts;
    struct timespec* tsp = NULL;
    if (timeout_ms >= 0) {
        ts.tv_sec = timeout_ms / 1000;
        ts.tv_nsec = (long)(timeout_ms % 1000) * 1000000L;
        tsp = &ts;
    }
    int n = kevent(loop_fd, NULL, 0, evs, max_events, tsp);
    if (n <= 0) return n;
    for (int i = 0; i < n; i++) {
        out_fds[i] = (int32_t)evs[i].ident;
        uint32_t mask = 0;
        if (evs[i].filter == EVFILT_READ) mask |= 1u;
        if (evs[i].filter == EVFILT_WRITE) mask |= 2u;
        if (evs[i].flags & (EV_EOF | EV_ERROR)) mask |= 4u;
        out_events[i] = mask;
    }
    return n;
#elif defined(_WIN32)
    if (max_events <= 0) return 0;
    WSAPOLLFD pfds[256];
    ULONG count = 0;
    for (int i = 0; i < g_win_ev_count && (int)count < max_events && count < 256; i++) {
        if (g_win_ev_entries[i].loop_id == loop_fd) {
            pfds[count].fd = g_win_ev_entries[i].fd;
            pfds[count].events = 0;
            if (g_win_ev_entries[i].events & 1u) pfds[count].events |= POLLRDNORM;
            if (g_win_ev_entries[i].events & 2u) pfds[count].events |= POLLWRNORM;
            pfds[count].revents = 0;
            count++;
        }
    }
    if (count == 0) return 0;
    int r = WSAPoll(pfds, count, timeout_ms);
    if (r <= 0) return r;
    int out_n = 0;
    for (ULONG i = 0; i < count; i++) {
        if (pfds[i].revents != 0) {
            out_fds[out_n] = (int32_t)pfds[i].fd;
            uint32_t mask = 0;
            if (pfds[i].revents & POLLRDNORM) mask |= 1u;
            if (pfds[i].revents & POLLWRNORM) mask |= 2u;
            if (pfds[i].revents & (POLLERR | POLLHUP | POLLNVAL)) mask |= 4u;
            out_events[out_n] = mask;
            out_n++;
        }
    }
    return out_n;
#else
    (void)loop_fd; (void)out_fds; (void)out_events; (void)max_events; (void)timeout_ms;
    return -1;
#endif
}

void zev_evloop_close(int32_t loop_fd) {
#ifdef _WIN32
    for (int i = 0; i < g_win_ev_count; ) {
        if (g_win_ev_entries[i].loop_id == loop_fd) {
            g_win_ev_entries[i] = g_win_ev_entries[--g_win_ev_count];
        } else {
            i++;
        }
    }
#else
    if (loop_fd >= 0) close(loop_fd);
#endif
}

int64_t zev_time_realtime_ns(void) {
#ifdef _WIN32
    FILETIME ft;
    GetSystemTimeAsFileTime(&ft);
    uint64_t t = ((uint64_t)ft.dwHighDateTime << 32) | (uint64_t)ft.dwLowDateTime;
    const uint64_t EPOCH_DIFF_100NS = 116444736000000000ULL;
    if (t < EPOCH_DIFF_100NS) return -1;
    return (int64_t)((t - EPOCH_DIFF_100NS) * 100ULL);
#else
    struct timespec ts;
    if (clock_gettime(CLOCK_REALTIME, &ts) != 0) return -1;
    return (int64_t)ts.tv_sec * 1000000000LL + (int64_t)ts.tv_nsec;
#endif
}

int64_t zev_time_monotonic_ns(void) {
#ifdef _WIN32
    LARGE_INTEGER freq, cnt;
    if (!QueryPerformanceFrequency(&freq) || !QueryPerformanceCounter(&cnt) || freq.QuadPart == 0) return -1;
    return (int64_t)(((double)cnt.QuadPart / (double)freq.QuadPart) * 1000000000.0);
#else
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return -1;
    return (int64_t)ts.tv_sec * 1000000000LL + (int64_t)ts.tv_nsec;
#endif
}

void zev_time_sleep_ms(uint64_t ms) {
#ifdef _WIN32
    Sleep((DWORD)ms);
#else
    struct timespec req, rem;
    req.tv_sec = (time_t)(ms / 1000);
    req.tv_nsec = (long)((ms % 1000) * 1000000ULL);
    while (nanosleep(&req, &rem) != 0) {
        req = rem;
    }
#endif
}

static memory_order zev_map_order(int32_t ord) {
    switch (ord) {
        case 0: return memory_order_relaxed;
        case 1: return memory_order_acquire;
        case 2: return memory_order_release;
        case 3: return memory_order_acq_rel;
        default: return memory_order_seq_cst;
    }
}

int64_t zev_atomic_load_i64(const _Atomic(int64_t)* p, int32_t ord) {
    return atomic_load_explicit(p, zev_map_order(ord));
}

void zev_atomic_store_i64(_Atomic(int64_t)* p, int64_t val, int32_t ord) {
    atomic_store_explicit(p, val, zev_map_order(ord));
}

int64_t zev_atomic_add_i64(_Atomic(int64_t)* p, int64_t delta, int32_t ord) {
    return atomic_fetch_add_explicit(p, delta, zev_map_order(ord));
}

int64_t zev_atomic_sub_i64(_Atomic(int64_t)* p, int64_t delta, int32_t ord) {
    return atomic_fetch_sub_explicit(p, delta, zev_map_order(ord));
}

int64_t zev_atomic_xchg_i64(_Atomic(int64_t)* p, int64_t val, int32_t ord) {
    return atomic_exchange_explicit(p, val, zev_map_order(ord));
}

bool zev_atomic_cas_i64(_Atomic(int64_t)* p, int64_t expected, int64_t desired, int32_t succ_ord, int32_t fail_ord) {
    int64_t exp = expected;
    return atomic_compare_exchange_strong_explicit(p, &exp, desired, zev_map_order(succ_ord), zev_map_order(fail_ord));
}

size_t zev_pthread_mutex_size(void) { return sizeof(pthread_mutex_t); }
size_t zev_pthread_rwlock_size(void) {
#ifdef _WIN32
    return sizeof(zev_rwlock_t);
#else
    return sizeof(pthread_rwlock_t);
#endif
}
size_t zev_pthread_cond_size(void) { return sizeof(pthread_cond_t); }

int32_t zev_mutex_init(void* mtx) { return pthread_mutex_init((pthread_mutex_t*)mtx, NULL); }
int32_t zev_mutex_destroy(void* mtx) { return pthread_mutex_destroy((pthread_mutex_t*)mtx); }
int32_t zev_mutex_lock(void* mtx) { return pthread_mutex_lock((pthread_mutex_t*)mtx); }
int32_t zev_mutex_unlock(void* mtx) { return pthread_mutex_unlock((pthread_mutex_t*)mtx); }

int32_t zev_rwlock_init(void* rw) {
#ifdef _WIN32
    zev_rwlock_t* r = (zev_rwlock_t*)rw;
    InitializeSRWLock(&r->lock);
    r->exclusive = 0;
    return 0;
#else
    return pthread_rwlock_init((pthread_rwlock_t*)rw, NULL);
#endif
}
int32_t zev_rwlock_destroy(void* rw) {
#ifdef _WIN32
    (void)rw;
    return 0;
#else
    return pthread_rwlock_destroy((pthread_rwlock_t*)rw);
#endif
}
int32_t zev_rwlock_rdlock(void* rw) {
#ifdef _WIN32
    zev_rwlock_t* r = (zev_rwlock_t*)rw;
    AcquireSRWLockShared(&r->lock);
    return 0;
#else
    return pthread_rwlock_rdlock((pthread_rwlock_t*)rw);
#endif
}
int32_t zev_rwlock_wrlock(void* rw) {
#ifdef _WIN32
    zev_rwlock_t* r = (zev_rwlock_t*)rw;
    AcquireSRWLockExclusive(&r->lock);
    r->exclusive = 1;
    return 0;
#else
    return pthread_rwlock_wrlock((pthread_rwlock_t*)rw);
#endif
}
int32_t zev_rwlock_unlock(void* rw) {
#ifdef _WIN32
    zev_rwlock_t* r = (zev_rwlock_t*)rw;
    if (r->exclusive) {
        r->exclusive = 0;
        ReleaseSRWLockExclusive(&r->lock);
    } else {
        ReleaseSRWLockShared(&r->lock);
    }
    return 0;
#else
    return pthread_rwlock_unlock((pthread_rwlock_t*)rw);
#endif
}

int32_t zev_cond_init(void* cond) { return pthread_cond_init((pthread_cond_t*)cond, NULL); }
int32_t zev_cond_destroy(void* cond) { return pthread_cond_destroy((pthread_cond_t*)cond); }
int32_t zev_cond_wait(void* cond, void* mtx) { return pthread_cond_wait((pthread_cond_t*)cond, (pthread_mutex_t*)mtx); }
int32_t zev_cond_signal(void* cond) { return pthread_cond_signal((pthread_cond_t*)cond); }
int32_t zev_cond_broadcast(void* cond) { return pthread_cond_broadcast((pthread_cond_t*)cond); }

int32_t zev_fs_is_dir(const char* path) {
#ifdef _WIN32
    DWORD attrs = GetFileAttributesA(path);
    return (attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY)) ? 1 : 0;
#else
    DIR* d = opendir(path);
    if (!d) return 0;
    closedir(d);
    return 1;
#endif
}

void* zev_popen(const char* cmd, const char* mode) {
#ifdef _WIN32
    return (void*)_popen(cmd, mode);
#else
    return (void*)popen(cmd, mode);
#endif
}

int32_t zev_pclose(void* fp) {
#ifdef _WIN32
    return _pclose((FILE*)fp);
#else
    int st = pclose((FILE*)fp);
    if (st < 0) return -1;
    return WIFEXITED(st) ? WEXITSTATUS(st) : -1;
#endif
}

int32_t zev_process_run_args(const char* prog, const char* const* argv) {
#ifdef _WIN32
    intptr_t rc = _spawnvp(_P_WAIT, prog, argv);
    return (int32_t)rc;
#else
    pid_t pid = fork();
    if (pid < 0) return -1;
    if (pid == 0) {
        execvp(prog, (char* const*)argv);
        _exit(127);
    }
    int status = 0;
    if (waitpid(pid, &status, 0) < 0) return -1;
    if (WIFEXITED(status)) return WEXITSTATUS(status);
    if (WIFSIGNALED(status)) return 128 + WTERMSIG(status);
    return -1;
#endif
}
"#;

pub fn ensure_rt_object(cc: &str) -> Result<PathBuf, String> {
    let hash = crate::fnv1a_hash(ZEV_RT_C.as_bytes()) ^ crate::fnv1a_hash(b"gc_sections_v1");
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
        .arg("-ffunction-sections")
        .arg("-fdata-sections")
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
    static ZEV_VK_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = ZEV_VK_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_c = std::env::temp_dir().join(format!(
        "zev_vk_rt_{}_{seq}_{hash:016x}.c",
        std::process::id()
    ));
    let tmp_o = dir.join(format!("zev_vk_rt_{hash:016x}.tmp.{}.{seq}.o", std::process::id()));
    fs::write(&tmp_c, &vk_c).map_err(|e| format!("failed to write zev_vk_rt.c: {e}"))?;
    let status = Command::new(cc)
        .arg("-std=c11")
        .arg("-O2")
        .arg("-ffunction-sections")
        .arg("-fdata-sections")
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
