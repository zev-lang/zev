use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use zev_syntax::ast::*;

pub fn emit_c(prog: &Program) -> Result<String, String> {
    let mut e = CEmitter {
        out: String::new(),
        indent: 0,
        mut_vars: HashSet::new(),
        active_regions: HashSet::new(),
        fn_mut_params: HashMap::new(),
        fn_ret_types: HashMap::new(),
        var_types: HashMap::new(),
        imported_modules: HashSet::new(),
        structs: HashSet::new(),
        impl_methods: HashMap::new(),
        enums: HashMap::new(),
        slice_types: HashMap::new(),
        slice_defs: Vec::new(),
        channel_types: HashMap::new(),
        channel_defs: Vec::new(),
        simd_types: HashMap::new(),
        simd_defs: Vec::new(),
        result_types: HashMap::new(),
        result_defs: Vec::new(),
        task_fns: Vec::new(),
        task_scope_var: None,
        defer_stack: Vec::new(),
        pre_stmts: Vec::new(),
        tmp_counter: 0,
        current_fn_ret: None,
        current_fn_name: String::new(),
        current_ensures: Vec::new(),
        current_impl_type: None,
    };
    e.emit_program(prog)?;
    Ok(e.out)
}

#[derive(Debug, Clone)]
struct EnumVariantInfo {
    tag: usize,
    payload: Vec<(Option<String>, String)>, // (field_name, c_type)
}

#[derive(Debug, Clone)]
struct EnumInfo {
    has_payload: bool,
    variants: HashMap<String, EnumVariantInfo>,
}

#[derive(Debug, Clone)]
struct SliceTypeInfo {
    c_name: String,
    elem_c: String,
    at_fn: String,
    sub_fn: String,
}

#[derive(Debug, Clone)]
struct ChannelTypeInfo {
    c_name: String,
    elem_c: String,
    new_fn: String,
    send_fn: String,
    recv_fn: String,
    close_fn: String,
}

#[derive(Debug, Clone)]
struct SimdTypeInfo {
    c_name: String,
    elem_c: String,
    lanes: usize,
    splat_fn: String,
    reduce_add_fn: String,
    reduce_max_fn: String,
}

#[derive(Debug, Clone)]
struct ResultTypeInfo {
    c_name: String,
    ok_c: String,  // "void" when ()
    err_c: String,
}

#[derive(Debug, Clone)]
struct ImplMethodInfo {
    c_name: String,
    has_self: bool,
    mut_self: bool,
    ret_type: Option<TypeExpr>,
}

struct CEmitter {
    out: String,
    indent: usize,
    mut_vars: HashSet<String>,
    active_regions: HashSet<String>,
    fn_mut_params: HashMap<String, Vec<bool>>,
    fn_ret_types: HashMap<String, TypeExpr>,
    var_types: HashMap<String, TypeExpr>,
    imported_modules: HashSet<String>,
    structs: HashSet<String>,
    impl_methods: HashMap<(String, String), ImplMethodInfo>,
    enums: HashMap<String, EnumInfo>,
    slice_types: HashMap<String, SliceTypeInfo>,
    slice_defs: Vec<SliceTypeInfo>,
    channel_types: HashMap<String, ChannelTypeInfo>,
    channel_defs: Vec<ChannelTypeInfo>,
    simd_types: HashMap<(String, usize), SimdTypeInfo>,
    simd_defs: Vec<SimdTypeInfo>,
    result_types: HashMap<(String, String), ResultTypeInfo>,
    result_defs: Vec<ResultTypeInfo>,
    task_fns: Vec<String>,
    task_scope_var: Option<String>,
    defer_stack: Vec<Vec<String>>,
    pre_stmts: Vec<String>,
    tmp_counter: usize,
    current_fn_ret: Option<TypeExpr>,
    current_fn_name: String,
    current_ensures: Vec<Expr>,
    current_impl_type: Option<String>,
}

impl CEmitter {
    fn next_tmp(&mut self, prefix: &str) -> String {
        let id = self.tmp_counter;
        self.tmp_counter += 1;
        format!("__zev_{prefix}_{id}")
    }

    fn write_indent(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
    }

    fn flush_pre_stmts(&mut self) {
        let stmts: Vec<String> = self.pre_stmts.drain(..).collect();
        for s in stmts {
            self.write_indent();
            self.out.push_str(&s);
            self.out.push('\n');
        }
    }

    fn sanitize_c_ident(s: &str) -> String {
        s.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect()
    }

    fn get_or_register_slice(&mut self, elem_c: &str) -> SliceTypeInfo {
        if let Some(existing) = self.slice_types.get(elem_c) {
            return existing.clone();
        }
        let safe = Self::sanitize_c_ident(elem_c);
        let c_name = format!("ZevSlice_{safe}_{}", self.slice_defs.len());
        let at_fn = format!("zev_slice_at_{safe}_{}", self.slice_defs.len());
        let sub_fn = format!("zev_slice_sub_{safe}_{}", self.slice_defs.len());
        let info = SliceTypeInfo {
            c_name,
            elem_c: elem_c.to_string(),
            at_fn,
            sub_fn,
        };
        self.slice_types.insert(elem_c.to_string(), info.clone());
        self.slice_defs.push(info.clone());
        info
    }

    fn register_slices_in_type(&mut self, ty: &TypeExpr) {
        match ty {
            TypeExpr::Named { name, args } if name == "Simd" => {
                let (lanes, elem_c) = self.extract_simd_args(args);
                self.get_or_register_simd(&elem_c, lanes);
            }
            TypeExpr::Named { name, args } if name == "Channel" => {
                let elem_c = args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.c_type(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "int32_t".to_string());
                self.get_or_register_channel(&elem_c);
            }
            TypeExpr::Named { name, args } if name == "Slice" || name == "MutSlice" => {
                let elem_c = args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.c_type(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "uint8_t".to_string());
                self.get_or_register_slice(&elem_c);
            }
            TypeExpr::View { inner, .. } => self.register_slices_in_type(inner),
            TypeExpr::ErrorUnion { ok, err } => {
                self.register_slices_in_type(ok);
                self.register_slices_in_type(err);
            }
            _ => {}
        }
    }

    fn get_or_register_channel(&mut self, elem_c: &str) -> ChannelTypeInfo {
        if let Some(existing) = self.channel_types.get(elem_c) {
            return existing.clone();
        }
        let safe = Self::sanitize_c_ident(elem_c);
        let id = self.channel_defs.len();
        let c_name = format!("ZevChan_{safe}_{id}");
        let info = ChannelTypeInfo {
            c_name,
            elem_c: elem_c.to_string(),
            new_fn: format!("zev_chan_new_{safe}_{id}"),
            send_fn: format!("zev_chan_send_{safe}_{id}"),
            recv_fn: format!("zev_chan_recv_{safe}_{id}"),
            close_fn: format!("zev_chan_close_{safe}_{id}"),
        };
        self.channel_types.insert(elem_c.to_string(), info.clone());
        self.channel_defs.push(info.clone());
        info
    }

    fn get_or_register_simd(&mut self, elem_c: &str, lanes: usize) -> SimdTypeInfo {
        let key = (elem_c.to_string(), lanes);
        if let Some(existing) = self.simd_types.get(&key) {
            return existing.clone();
        }
        let safe = Self::sanitize_c_ident(elem_c);
        let id = self.simd_defs.len();
        let c_name = format!("ZevSimd_{safe}_{lanes}_{id}");
        let info = SimdTypeInfo {
            c_name,
            elem_c: elem_c.to_string(),
            lanes,
            splat_fn: format!("zev_simd_splat_{safe}_{lanes}_{id}"),
            reduce_add_fn: format!("zev_simd_radd_{safe}_{lanes}_{id}"),
            reduce_max_fn: format!("zev_simd_rmax_{safe}_{lanes}_{id}"),
        };
        self.simd_types.insert(key, info.clone());
        self.simd_defs.push(info.clone());
        info
    }

    fn get_or_register_result(&mut self, ok_ty: &TypeExpr, err_ty: &TypeExpr) -> ResultTypeInfo {
        let ok_c = self.c_type(ok_ty);
        let err_c = self.c_type(err_ty);
        let key = (ok_c.clone(), err_c.clone());
        if let Some(existing) = self.result_types.get(&key) {
            return existing.clone();
        }
        let c_name = format!("ZevResult_{}", self.result_defs.len());
        let info = ResultTypeInfo {
            c_name,
            ok_c,
            err_c,
        };
        self.result_types.insert(key, info.clone());
        self.result_defs.push(info.clone());
        info
    }

    fn emit_program(&mut self, prog: &Program) -> Result<(), String> {
        let mut header = String::new();
        header.push_str(
            "#include <stdint.h>\n#include <stdbool.h>\n#include <stddef.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n#include <pthread.h>\n#include <unistd.h>\n#include <sys/socket.h>\n#include <netinet/in.h>\n#include <arpa/inet.h>\n\n",
        );
        header.push_str(concat!(
            "typedef struct { pthread_t threads[1024]; size_t count; } ZevTaskScope;\n",
            "typedef struct { int fd; } ZevTcpListener;\n",
            "typedef struct { int fd; } ZevTcpStream;\n",
            "typedef struct { FILE* fp; } ZevFile;\n",
            "static inline ZevTcpListener zev_tcp_bind(uint16_t port) {\n",
            "    int fd = socket(AF_INET, SOCK_STREAM, 0);\n",
            "    int opt = 1; setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &opt, sizeof(opt));\n",
            "    struct sockaddr_in addr = {0};\n",
            "    addr.sin_family = AF_INET; addr.sin_addr.s_addr = htonl(INADDR_ANY); addr.sin_port = htons(port);\n",
            "    if (bind(fd, (struct sockaddr*)&addr, sizeof(addr)) < 0 || listen(fd, 128) < 0) { perror(\"zev_tcp_bind\"); abort(); }\n",
            "    return (ZevTcpListener){ .fd = fd };\n",
            "}\n",
            "static inline uint16_t zev_tcp_local_port(ZevTcpListener l) {\n",
            "    struct sockaddr_in addr = {0}; socklen_t len = sizeof(addr);\n",
            "    getsockname(l.fd, (struct sockaddr*)&addr, &len);\n",
            "    return ntohs(addr.sin_port);\n",
            "}\n",
            "static inline ZevTcpStream zev_tcp_accept(ZevTcpListener l) {\n",
            "    int cfd = accept(l.fd, NULL, NULL);\n",
            "    return (ZevTcpStream){ .fd = cfd };\n",
            "}\n",
            "static inline ZevTcpStream zev_tcp_connect(const char* host, uint16_t port) {\n",
            "    int fd = socket(AF_INET, SOCK_STREAM, 0);\n",
            "    struct sockaddr_in addr = {0};\n",
            "    addr.sin_family = AF_INET; addr.sin_port = htons(port); inet_pton(AF_INET, host, &addr.sin_addr);\n",
            "    if (connect(fd, (struct sockaddr*)&addr, sizeof(addr)) < 0) { perror(\"zev_tcp_connect\"); abort(); }\n",
            "    return (ZevTcpStream){ .fd = fd };\n",
            "}\n",
            "static inline ZevFile zev_file_create(const char* path) {\n",
            "    FILE* fp = fopen(path, \"wb\"); if (!fp) { perror(\"zev_file_create\"); abort(); }\n",
            "    return (ZevFile){ .fp = fp };\n",
            "}\n",
            "static inline ZevFile zev_file_open(const char* path) {\n",
            "    FILE* fp = fopen(path, \"rb\"); if (!fp) { perror(\"zev_file_open\"); abort(); }\n",
            "    return (ZevFile){ .fp = fp };\n",
            "}\n",
            "typedef struct { uint8_t* buf; size_t cap; size_t offset; } ZevArena;\n",
            "static inline ZevArena zev_arena_new(size_t cap) {\n",
            "    return (ZevArena){ .buf = (uint8_t*)malloc(cap), .cap = cap, .offset = 0 };\n",
            "}\n",
            "static inline void* zev_arena_alloc(ZevArena* a, size_t size, size_t align) {\n",
            "    size_t aligned = (a->offset + (align - 1)) & ~(align - 1);\n",
            "    if (aligned + size > a->cap) { fprintf(stderr, \"zev: region arena out of memory\\n\"); abort(); }\n",
            "    a->offset = aligned + size;\n",
            "    return a->buf + aligned;\n",
            "}\n",
            "static inline void zev_arena_free(ZevArena* a) {\n",
            "    free(a->buf); a->buf = NULL; a->cap = 0; a->offset = 0;\n",
            "}\n\n"
        ));

        for u in &prog.uses {
            if let Some(last) = u.path.last() {
                self.imported_modules.insert(last.clone());
            }
        }

        // Collect function signatures, slice types, and enum metadata
        for item in &prog.items {
            match item {
                Item::Fn(f) => {
                    self.fn_mut_params.insert(
                        f.name.clone(),
                        f.params.iter().map(|p| p.intent == Intent::Mut).collect(),
                    );
                    for p in &f.params {
                        if let Some(ty) = &p.ty {
                            self.register_slices_in_type(ty);
                        }
                    }
                    if let Some(ret) = &f.ret_type {
                        self.register_slices_in_type(ret);
                        self.fn_ret_types.insert(f.name.clone(), ret.clone());
                        if let TypeExpr::ErrorUnion { ok, err } = ret {
                            self.get_or_register_result(ok, err);
                        }
                    }
                    if let Some(body) = &f.body {
                        self.collect_slices_in_block(body);
                    }
                }
                Item::Struct(s) => {
                    self.structs.insert(s.name.clone());
                    for field in &s.fields {
                        self.register_slices_in_type(&field.ty);
                    }
                }
                Item::Impl(im) => {
                    if let TypeExpr::Named { name: target_name, .. } = &im.target {
                        for m in &im.methods {
                            let c_name = format!("{target_name}_{}", m.name);
                            let has_self = m.params.first().is_some_and(|p| p.name == "self");
                            let mut_self = m.params.first().is_some_and(|p| p.name == "self" && p.intent == Intent::Mut);
                            for p in &m.params {
                                if let Some(ty) = &p.ty {
                                    self.register_slices_in_type(ty);
                                }
                            }
                            if let Some(ret) = &m.ret_type {
                                self.register_slices_in_type(ret);
                                if let TypeExpr::ErrorUnion { ok, err } = ret {
                                    self.get_or_register_result(ok, err);
                                }
                            }
                            if let Some(body) = &m.body {
                                self.collect_slices_in_block(body);
                            }
                            self.impl_methods.insert(
                                (target_name.clone(), m.name.clone()),
                                ImplMethodInfo {
                                    c_name,
                                    has_self,
                                    mut_self,
                                    ret_type: m.ret_type.clone(),
                                },
                            );
                        }
                    }
                }
                _ => {}
            }
        }

        // Forward-declare structs
        for item in &prog.items {
            if let Item::Struct(s) = item {
                let _ = writeln!(header, "typedef struct {} {};", s.name, s.name);
            }
        }
        if prog.items.iter().any(|i| matches!(i, Item::Struct(_))) {
            header.push('\n');
        }

        // Emit enums first (needed by Result typedefs)
        for item in &prog.items {
            if let Item::Enum(en) = item {
                header.push_str(&self.emit_enum_str(en));
            }
        }

        // Emit Slice typedefs & bounds-checked helpers
        for s in &self.slice_defs {
            let _ = writeln!(header, "typedef struct {{ {}* ptr; size_t len; }} {};", s.elem_c, s.c_name);
            let _ = writeln!(
                header,
                "static inline {}* {}({} s, size_t idx) {{ if (idx >= s.len) {{ fprintf(stderr, \"zev: slice index %zu out of bounds (len=%zu)\\n\", idx, s.len); abort(); }} return &s.ptr[idx]; }}",
                s.elem_c, s.at_fn, s.c_name
            );
            let _ = writeln!(
                header,
                "static inline {} {}({} s, size_t start, size_t end) {{ if (start > end || end > s.len) {{ fprintf(stderr, \"zev: slice range %zu..%zu out of bounds (len=%zu)\\n\", start, end, s.len); abort(); }} return ({}){{ .ptr = s.ptr + start, .len = end - start }}; }}",
                s.c_name, s.sub_fn, s.c_name, s.c_name
            );
            if s.elem_c == "uint8_t" {
                let _ = writeln!(
                    header,
                    "static inline bool zev_u8slice_eq_str({} s, const char* lit) {{ size_t n = strlen(lit); return s.len == n && memcmp(s.ptr, lit, n) == 0; }}",
                    s.c_name
                );
                let _ = writeln!(
                    header,
                    "typedef struct {{ {} left; {} right; }} ZevSplitPair;",
                    s.c_name, s.c_name
                );
                let _ = writeln!(
                    header,
                    "static inline ZevSplitPair zev_bytes_split_once({} s, const char* delim) {{ size_t dlen = strlen(delim); for (size_t i = 0; i + dlen <= s.len; i++) {{ if (memcmp(s.ptr + i, delim, dlen) == 0) {{ return (ZevSplitPair){{ .left = ({}){{ .ptr = s.ptr, .len = i }}, .right = ({}){{ .ptr = s.ptr + i + dlen, .len = s.len - i - dlen }} }}; }} }} return (ZevSplitPair){{ .left = s, .right = ({}){{ .ptr = s.ptr + s.len, .len = 0 }} }}; }}",
                    s.c_name, s.c_name, s.c_name, s.c_name
                );
            }
        }
        if !self.slice_defs.is_empty() {
            header.push('\n');
        }

        // Emit Channel typedefs & thread-safe ring buffer helpers
        for ch in &self.channel_defs {
            let _ = writeln!(
                header,
                "typedef struct {{ {}* buf; size_t cap; size_t head; size_t tail; size_t count; bool closed; pthread_mutex_t mu; pthread_cond_t not_empty; pthread_cond_t not_full; }} {};",
                ch.elem_c, ch.c_name
            );
            let _ = writeln!(
                header,
                "static inline {}* {}(size_t cap) {{ {}* c = ({}*)calloc(1, sizeof({})); c->cap = cap > 0 ? cap : 1; c->buf = ({}*)calloc(c->cap, sizeof({})); pthread_mutex_init(&c->mu, NULL); pthread_cond_init(&c->not_empty, NULL); pthread_cond_init(&c->not_full, NULL); return c; }}",
                ch.c_name, ch.new_fn, ch.c_name, ch.c_name, ch.c_name, ch.elem_c, ch.elem_c
            );
            let _ = writeln!(
                header,
                "static inline void {}({}* c, {} val) {{ pthread_mutex_lock(&c->mu); while (c->count == c->cap && !c->closed) {{ pthread_cond_wait(&c->not_full, &c->mu); }} if (!c->closed) {{ c->buf[c->tail] = val; c->tail = (c->tail + 1) % c->cap; c->count++; pthread_cond_signal(&c->not_empty); }} pthread_mutex_unlock(&c->mu); }}",
                ch.send_fn, ch.c_name, ch.elem_c
            );
            let _ = writeln!(
                header,
                "static inline {} {}({}* c) {{ pthread_mutex_lock(&c->mu); while (c->count == 0 && !c->closed) {{ pthread_cond_wait(&c->not_empty, &c->mu); }} {} val = ({})0; if (c->count > 0) {{ val = c->buf[c->head]; c->head = (c->head + 1) % c->cap; c->count--; pthread_cond_signal(&c->not_full); }} pthread_mutex_unlock(&c->mu); return val; }}",
                ch.elem_c, ch.recv_fn, ch.c_name, ch.elem_c, ch.elem_c
            );
            let _ = writeln!(
                header,
                "static inline void {}({}* c) {{ pthread_mutex_lock(&c->mu); c->closed = true; pthread_cond_broadcast(&c->not_empty); pthread_cond_broadcast(&c->not_full); pthread_mutex_unlock(&c->mu); }}\n",
                ch.close_fn, ch.c_name
            );
        }

        // Emit Simd<N, T> vector typedefs & lane helpers
        for sv in &self.simd_defs {
            let _ = writeln!(
                header,
                "typedef {} {} __attribute__((vector_size({} * sizeof({}))));",
                sv.elem_c, sv.c_name, sv.lanes, sv.elem_c
            );
            let _ = writeln!(
                header,
                "static inline {} {}({} v) {{ {} r; for (size_t i = 0; i < {}; i++) r[i] = v; return r; }}",
                sv.c_name, sv.splat_fn, sv.elem_c, sv.c_name, sv.lanes
            );
            let _ = writeln!(
                header,
                "static inline {} {}({} v) {{ {} acc = 0; for (size_t i = 0; i < {}; i++) acc += v[i]; return acc; }}",
                sv.elem_c, sv.reduce_add_fn, sv.c_name, sv.elem_c, sv.lanes
            );
            let _ = writeln!(
                header,
                "static inline {} {}({} v) {{ {} m = v[0]; for (size_t i = 1; i < {}; i++) if (v[i] > m) m = v[i]; return m; }}\n",
                sv.elem_c, sv.reduce_max_fn, sv.c_name, sv.elem_c, sv.lanes
            );
        }

        // Emit Result typedefs
        for r in &self.result_defs {
            let _ = writeln!(header, "typedef struct {{");
            let _ = writeln!(header, "    bool is_ok;");
            let _ = writeln!(header, "    union {{");
            if r.ok_c != "void" {
                let _ = writeln!(header, "        {} ok;", r.ok_c);
            }
            let _ = writeln!(header, "        {} err;", r.err_c);
            let _ = writeln!(header, "    }} data;");
            let _ = writeln!(header, "}} {};\n", r.c_name);
        }

        // Emit structs, type aliases, consts
        for item in &prog.items {
            match item {
                Item::Struct(s) => header.push_str(&self.emit_struct_str(s)),
                Item::TypeAlias { name, ty, .. } => {
                    let c_ty = self.c_type(ty);
                    let _ = writeln!(header, "typedef {c_ty} {name};");
                }
                Item::Const {
                    name, ty, value, ..
                } => {
                    let c_ty = ty
                        .as_ref()
                        .map(|t| self.c_type(t))
                        .unwrap_or_else(|| "int64_t".to_string());
                    let val = self.emit_expr_str(value)?;
                    let _ = writeln!(header, "static const {c_ty} {name} = {val};");
                }
                _ => {}
            }
        }

        self.out.push_str(&header);

        // Forward-declare functions and impl methods
        for item in &prog.items {
            match item {
                Item::Fn(f) => {
                    self.emit_fn_sig(f, None);
                    self.out.push_str(";\n");
                }
                Item::ExternBlock { fns, .. } => {
                    for f in fns {
                        if !matches!(
                            f.name.as_str(),
                            "abs" | "puts" | "strlen" | "malloc" | "free" | "exit" | "fopen" | "fclose"
                        ) {
                            self.emit_fn_sig(f, None);
                            self.out.push_str(";\n");
                        }
                    }
                }
                Item::Impl(im) => {
                    if let TypeExpr::Named { name: target_name, .. } = &im.target {
                        self.current_impl_type = Some(target_name.clone());
                        for m in &im.methods {
                            let mangled = format!("{target_name}_{}", m.name);
                            self.emit_fn_sig(m, Some(&mangled));
                            self.out.push_str(";\n");
                        }
                        self.current_impl_type = None;
                    }
                }
                _ => {}
            }
        }
        self.out.push('\n');

        // Emit function and impl method bodies into a temporary buffer so task_fns can be placed above them
        let saved_out = std::mem::take(&mut self.out);
        for item in &prog.items {
            match item {
                Item::Fn(f) => self.emit_fn(f, None)?,
                Item::Impl(im) => {
                    if let TypeExpr::Named { name: target_name, .. } = &im.target {
                        self.current_impl_type = Some(target_name.clone());
                        for m in &im.methods {
                            let mangled = format!("{target_name}_{}", m.name);
                            self.emit_fn(m, Some(&mangled))?;
                        }
                        self.current_impl_type = None;
                    }
                }
                _ => {}
            }
        }
        let fn_bodies = std::mem::replace(&mut self.out, saved_out);
        for tfn in &self.task_fns {
            self.out.push_str(tfn);
            self.out.push('\n');
        }
        self.out.push_str(&fn_bodies);

        Ok(())
    }

    fn emit_struct_str(&self, s: &StructDecl) -> String {
        let mut buf = String::new();
        let mut align_attr = String::new();
        for a in &s.attrs {
            if a.name == "align" {
                if let Some(Expr::Int(n)) = a.args.first() {
                    align_attr = format!("_Alignas({n}) ");
                }
            }
        }
        let _ = writeln!(buf, "struct {} {{", s.name);
        for (idx, field) in s.fields.iter().enumerate() {
            let c_ty = self.c_type(&field.ty);
            let prefix = if idx == 0 { align_attr.as_str() } else { "" };
            let _ = writeln!(buf, "    {prefix}{c_ty} {};", field.name);
        }
        buf.push_str("};\n\n");
        buf
    }

    fn emit_enum_str(&mut self, e: &EnumDecl) -> String {
        let mut buf = String::new();
        let has_payload = e.variants.iter().any(|v| !v.payload.is_empty());
        let mut variants_map = HashMap::new();

        if !has_payload {
            let _ = writeln!(buf, "typedef enum {{");
            for (idx, v) in e.variants.iter().enumerate() {
                let _ = writeln!(buf, "    {}_{} = {},", e.name, v.name, idx);
                variants_map.insert(
                    v.name.clone(),
                    EnumVariantInfo {
                        tag: idx,
                        payload: Vec::new(),
                    },
                );
            }
            let _ = writeln!(buf, "}} {};\n", e.name);
        } else {
            let _ = writeln!(buf, "typedef struct {{");
            let _ = writeln!(buf, "    int32_t tag;");
            let _ = writeln!(buf, "    union {{");
            for (idx, v) in e.variants.iter().enumerate() {
                let mut fields_info = Vec::new();
                if !v.payload.is_empty() {
                    let _ = writeln!(buf, "        struct {{");
                    for (p_idx, (p_name, p_ty)) in v.payload.iter().enumerate() {
                        let fname = p_name
                            .clone()
                            .unwrap_or_else(|| format!("f{p_idx}"));
                        let c_ty = self.c_type(p_ty);
                        let _ = writeln!(buf, "            {c_ty} {fname};");
                        fields_info.push((Some(fname), c_ty));
                    }
                    let _ = writeln!(buf, "        }} {};", v.name);
                }
                variants_map.insert(
                    v.name.clone(),
                    EnumVariantInfo {
                        tag: idx,
                        payload: fields_info,
                    },
                );
            }
            let _ = writeln!(buf, "    }} data;");
            let _ = writeln!(buf, "}} {};\n", e.name);
        }

        self.enums.insert(
            e.name.clone(),
            EnumInfo {
                has_payload,
                variants: variants_map,
            },
        );
        buf
    }

    fn emit_fn_sig(&mut self, f: &FnDecl, override_name: Option<&str>) {
        let fn_name = override_name.unwrap_or(&f.name);
        let ret = if fn_name == "main" && f.ret_type.is_none() {
            "int".to_string()
        } else {
            f.ret_type
                .as_ref()
                .map(|t| self.c_type(t))
                .unwrap_or_else(|| "void".to_string())
        };
        let _ = write!(self.out, "{ret} {fn_name}(");
        if f.params.is_empty() {
            self.out.push_str("void");
        } else {
            for (i, p) in f.params.iter().enumerate() {
                if i > 0 {
                    self.out.push_str(", ");
                }
                let mut c_ty = if p.name == "self" {
                    self.current_impl_type
                        .clone()
                        .unwrap_or_else(|| "int64_t".to_string())
                } else {
                    p.ty.as_ref()
                        .map(|t| self.c_type(t))
                        .unwrap_or_else(|| "int64_t".to_string())
                };
                if p.intent == Intent::Mut {
                    c_ty.push('*');
                }
                let _ = write!(self.out, "{c_ty} {}", p.name);
            }
        }
        self.out.push(')');
    }

    fn emit_fn(&mut self, f: &FnDecl, override_name: Option<&str>) -> Result<(), String> {
        let Some(body) = &f.body else { return Ok(()) };
        self.mut_vars.clear();
        self.var_types.clear();
        self.current_fn_ret = f.ret_type.clone();
        self.current_fn_name = override_name.unwrap_or(&f.name).to_string();
        self.current_ensures = f
            .contracts
            .iter()
            .filter(|c| c.is_ensures)
            .map(|c| c.expr.clone())
            .collect();
        for p in &f.params {
            if p.intent == Intent::Mut {
                self.mut_vars.insert(p.name.clone());
            }
            if p.name == "self" {
                if let Some(tname) = &self.current_impl_type {
                    self.var_types.insert(
                        "self".to_string(),
                        TypeExpr::Named {
                            name: tname.clone(),
                            args: Vec::new(),
                        },
                    );
                }
            } else if let Some(ty) = &p.ty {
                self.var_types.insert(p.name.clone(), ty.clone());
            }
        }

        self.emit_fn_sig(f, override_name);
        self.out.push_str(" {\n");
        self.indent += 1;
        for c in f.contracts.iter().filter(|c| !c.is_ensures) {
            let cond = self.emit_expr_str(&c.expr)?;
            self.flush_pre_stmts();
            self.write_indent();
            let _ = writeln!(
                self.out,
                "if (!({cond})) {{ fprintf(stderr, \"zev: contract `requires` failed in `{}`\\n\"); abort(); }}",
                self.current_fn_name
            );
        }
        self.defer_stack.push(Vec::new());
        for stmt in &body.stmts {
            self.emit_stmt(stmt)?;
        }
        if f.ret_type.is_none() {
            self.emit_ensures_checks()?;
        }
        self.emit_defers_for_current_scope()?;
        self.defer_stack.pop();
        if f.name == "main" && f.ret_type.is_none() {
            self.write_indent();
            self.out.push_str("return 0;\n");
        }
        self.indent -= 1;
        self.out.push_str("}\n\n");
        self.current_fn_ret = None;
        self.current_ensures.clear();
        Ok(())
    }

    fn emit_ensures_checks(&mut self) -> Result<(), String> {
        let ensures = self.current_ensures.clone();
        for expr in ensures {
            let cond = self.emit_expr_str(&expr)?;
            self.flush_pre_stmts();
            self.write_indent();
            let _ = writeln!(
                self.out,
                "if (!({cond})) {{ fprintf(stderr, \"zev: contract `ensures` failed in `{}`\\n\"); abort(); }}",
                self.current_fn_name
            );
        }
        Ok(())
    }

    fn emit_block(&mut self, block: &Block) -> Result<(), String> {
        self.out.push_str("{\n");
        self.indent += 1;
        self.defer_stack.push(Vec::new());
        for stmt in &block.stmts {
            self.emit_stmt(stmt)?;
        }
        self.emit_defers_for_current_scope()?;
        self.defer_stack.pop();
        self.indent -= 1;
        self.write_indent();
        self.out.push('}');
        Ok(())
    }

    fn emit_defers_for_current_scope(&mut self) -> Result<(), String> {
        if let Some(defers) = self.defer_stack.last().cloned() {
            for stmt_str in defers.iter().rev() {
                self.write_indent();
                let _ = writeln!(self.out, "{stmt_str};");
            }
        }
        Ok(())
    }

    fn emit_all_defers_on_return(&mut self) -> Result<(), String> {
        let all: Vec<Vec<String>> = self.defer_stack.clone();
        for scope in all.iter().rev() {
            for stmt_str in scope.iter().rev() {
                self.write_indent();
                let _ = writeln!(self.out, "{stmt_str};");
            }
        }
        Ok(())
    }

    fn emit_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match stmt {
            Stmt::Binding {
                is_const,
                pattern,
                ty,
                value,
                ..
            } => {
                if let Pattern::Tuple(pats) = pattern {
                    if pats.len() == 2 {
                        let val = self.emit_expr_str(value)?;
                        self.flush_pre_stmts();
                        let pair_tmp = self.next_tmp("pair");
                        self.write_indent();
                        let _ = writeln!(self.out, "ZevSplitPair {pair_tmp} = {val};");
                        let slice_c = self
                            .slice_types
                            .get("uint8_t")
                            .map(|s| s.c_name.clone())
                            .unwrap_or_else(|| "ZevSlice_uint8_t_0".to_string());
                        if let Pattern::Ident(n0) = &pats[0] {
                            self.var_types.insert(
                                n0.clone(),
                                TypeExpr::Named {
                                    name: "Slice".to_string(),
                                    args: vec![TypeArg::Type(TypeExpr::Named {
                                        name: "u8".to_string(),
                                        args: Vec::new(),
                                    })],
                                },
                            );
                            self.write_indent();
                            let _ = writeln!(self.out, "{slice_c} {n0} = {pair_tmp}.left;");
                        }
                        if let Pattern::Ident(n1) = &pats[1] {
                            self.var_types.insert(
                                n1.clone(),
                                TypeExpr::Named {
                                    name: "Slice".to_string(),
                                    args: vec![TypeArg::Type(TypeExpr::Named {
                                        name: "u8".to_string(),
                                        args: Vec::new(),
                                    })],
                                },
                            );
                            self.write_indent();
                            let _ = writeln!(self.out, "{slice_c} {n1} = {pair_tmp}.right;");
                        }
                        return Ok(());
                    }
                }
                let name = match pattern {
                    Pattern::Ident(n) => n.clone(),
                    Pattern::Wildcard => self.next_tmp("discard"),
                    _ => return Err("Stage 1 codegen supports identifier bindings only".into()),
                };
                let inferred_ty = ty.clone().or_else(|| self.infer_type_expr(value));
                self.var_types.insert(
                    name.clone(),
                    inferred_ty.clone().unwrap_or(TypeExpr::Named {
                        name: "i64".to_string(),
                        args: Vec::new(),
                    }),
                );
                let c_ty = inferred_ty
                    .as_ref()
                    .map(|t| self.c_type(t))
                    .unwrap_or_else(|| self.infer_c_type(value));
                let val = self.emit_expr_str(value)?;
                self.flush_pre_stmts();
                self.write_indent();
                let qual = if *is_const { "const " } else { "" };
                let _ = writeln!(self.out, "{qual}{c_ty} {name} = {val};");
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                let lhs = self.emit_expr_str(target)?;
                let rhs = self.emit_expr_str(value)?;
                self.flush_pre_stmts();
                self.write_indent();
                let _ = writeln!(self.out, "{lhs} {op} {rhs};");
            }
            Stmt::Return(val, _) => {
                let rendered_ret = self.emit_return_value(val.as_ref())?;
                self.flush_pre_stmts();
                if !self.current_ensures.is_empty() {
                    match rendered_ret {
                        Some(v) => {
                            let ret_c = self
                                .current_fn_ret
                                .as_ref()
                                .map(|t| self.c_type(t))
                                .unwrap_or_else(|| "int64_t".to_string());
                            let res_var = self.next_tmp("ret");
                            self.write_indent();
                            let _ = writeln!(self.out, "{ret_c} {res_var} = {v};");
                            self.write_indent();
                            let _ = writeln!(self.out, "{ret_c} result = {res_var};");
                            self.emit_ensures_checks()?;
                            self.emit_all_defers_on_return()?;
                            self.write_indent();
                            let _ = writeln!(self.out, "return {res_var};");
                        }
                        None => {
                            self.emit_ensures_checks()?;
                            self.emit_all_defers_on_return()?;
                            self.write_indent();
                            self.out.push_str("return;\n");
                        }
                    }
                } else {
                    self.emit_all_defers_on_return()?;
                    self.write_indent();
                    match rendered_ret {
                        Some(v) => {
                            let _ = writeln!(self.out, "return {v};");
                        }
                        None => self.out.push_str("return;\n"),
                    }
                }
            }
            Stmt::Defer(expr, _) => {
                let s = self.emit_expr_str(expr)?;
                self.flush_pre_stmts();
                if let Some(top) = self.defer_stack.last_mut() {
                    top.push(s);
                }
            }
            Stmt::Break(_) => {
                self.emit_defers_for_current_scope()?;
                self.write_indent();
                self.out.push_str("break;\n");
            }
            Stmt::Continue(_) => {
                self.emit_defers_for_current_scope()?;
                self.write_indent();
                self.out.push_str("continue;\n");
            }
            Stmt::If {
                cond,
                then_block,
                else_branch,
                ..
            } => {
                let c = self.emit_expr_str(cond)?;
                self.flush_pre_stmts();
                self.write_indent();
                self.emit_if_with_cond(&c, then_block, else_branch.as_deref())?;
                self.out.push('\n');
            }
            Stmt::For {
                var_name,
                iter,
                body,
                ..
            } => {
                if let Expr::Range {
                    start,
                    end,
                    inclusive,
                } = iter
                {
                    let s = self.emit_expr_str(start)?;
                    let e = self.emit_expr_str(end)?;
                    self.flush_pre_stmts();
                    self.var_types.insert(
                        var_name.clone(),
                        TypeExpr::Named {
                            name: "i64".to_string(),
                            args: Vec::new(),
                        },
                    );
                    let cmp = if *inclusive { "<=" } else { "<" };
                    self.write_indent();
                    let _ = write!(
                        self.out,
                        "for (int64_t {var_name} = {s}; {var_name} {cmp} {e}; {var_name}++) "
                    );
                    self.emit_block(body)?;
                    self.out.push('\n');
                } else if let Some(elem_c) = self.slice_elem_c_of_expr(iter) {
                    let iter_s = self.emit_expr_str(iter)?;
                    self.flush_pre_stmts();
                    let s_var = self.next_tmp("slice");
                    let idx_var = self.next_tmp("i");
                    self.write_indent();
                    let slice_info = self.slice_types.get(&elem_c).cloned().unwrap();
                    let _ = writeln!(self.out, "{} {s_var} = {iter_s};", slice_info.c_name);
                    self.write_indent();
                    let _ = write!(
                        self.out,
                        "for (size_t {idx_var} = 0; {idx_var} < {s_var}.len; {idx_var}++) {{ {elem_c} {var_name} = {s_var}.ptr[{idx_var}]; "
                    );
                    self.indent += 1;
                    self.defer_stack.push(Vec::new());
                    for stmt in &body.stmts {
                        self.emit_stmt(stmt)?;
                    }
                    self.emit_defers_for_current_scope()?;
                    self.defer_stack.pop();
                    self.indent -= 1;
                    self.write_indent();
                    self.out.push_str("}\n");
                } else {
                    return Err("Stage 1 `for` codegen supports integer ranges `a..b` / `a..=b` and `Slice<T>`".into());
                }
            }
            Stmt::While { cond, body, .. } => {
                let c = self.emit_expr_str(cond)?;
                self.flush_pre_stmts();
                self.write_indent();
                let _ = write!(self.out, "while ({c}) ");
                self.emit_block(body)?;
                self.out.push('\n');
            }
            Stmt::Loop { body, .. } => {
                self.write_indent();
                self.out.push_str("while (1) ");
                self.emit_block(body)?;
                self.out.push('\n');
            }
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                self.emit_match_stmt(scrutinee, arms, None)?;
            }
            Stmt::Region {
                name, init, body, ..
            } => {
                let cap_expr = Self::extract_arena_cap(init);
                let cap_str = self.emit_expr_str(cap_expr)?;
                self.flush_pre_stmts();
                self.write_indent();
                self.out.push_str("{\n");
                self.indent += 1;
                self.write_indent();
                let _ = writeln!(self.out, "ZevArena {name} = zev_arena_new((size_t)({cap_str}));");
                self.active_regions.insert(name.clone());
                self.defer_stack.push(vec![format!("zev_arena_free(&{name})")]);
                for stmt in &body.stmts {
                    self.emit_stmt(stmt)?;
                }
                self.emit_defers_for_current_scope()?;
                self.defer_stack.pop();
                self.active_regions.remove(name);
                self.indent -= 1;
                self.write_indent();
                self.out.push_str("}\n");
            }
            Stmt::Unsafe { body, .. } => {
                self.write_indent();
                self.emit_block(body)?;
                self.out.push('\n');
            }
            Stmt::Expr(expr, _) => {
                if self.try_emit_task_scope_or_spawn(expr)? {
                    return Ok(());
                }
                let s = self.emit_expr_str(expr)?;
                self.flush_pre_stmts();
                self.write_indent();
                let _ = writeln!(self.out, "{s};");
            }
        }
        Ok(())
    }

    fn emit_return_value(&mut self, val: Option<&Expr>) -> Result<Option<String>, String> {
        let Some(TypeExpr::ErrorUnion { ok, err }) = self.current_fn_ret.clone() else {
            return match val {
                Some(e) => Ok(Some(self.emit_expr_str(e)?)),
                None => Ok(None),
            };
        };

        let res_c = self.c_type(&TypeExpr::ErrorUnion {
            ok: ok.clone(),
            err: err.clone(),
        });

        let Some(expr) = val else {
            return Ok(Some(format!("({res_c}){{ .is_ok = true }}")));
        };

        // Explicit `ok(v)` or `err(e)`
        if let Expr::Call { callee, args, .. } = expr {
            if let Expr::Ident(name) = callee.as_ref() {
                if name == "ok" {
                    if let Some(a) = args.first() {
                        let v = self.emit_expr_str(&a.value)?;
                        return Ok(Some(format!(
                            "({res_c}){{ .is_ok = true, .data.ok = {v} }}"
                        )));
                    }
                    return Ok(Some(format!("({res_c}){{ .is_ok = true }}")));
                }
                if name == "err" {
                    if let Some(a) = args.first() {
                        let v = self.emit_expr_str(&a.value)?;
                        return Ok(Some(format!(
                            "({res_c}){{ .is_ok = false, .data.err = {v} }}"
                        )));
                    }
                }
            }
        }

        // Heuristic: if expr produces the error type `err`, wrap as error; otherwise wrap as ok
        if self.expr_is_of_type(expr, &err) {
            let v = self.emit_expr_str(expr)?;
            Ok(Some(format!(
                "({res_c}){{ .is_ok = false, .data.err = {v} }}"
            )))
        } else if matches!(*ok, TypeExpr::Unit) {
            let _ = self.emit_expr_str(expr)?;
            Ok(Some(format!("({res_c}){{ .is_ok = true }}")))
        } else {
            let v = self.emit_expr_str(expr)?;
            Ok(Some(format!(
                "({res_c}){{ .is_ok = true, .data.ok = {v} }}"
            )))
        }
    }

    fn expr_is_of_type(&self, expr: &Expr, target: &TypeExpr) -> bool {
        if let TypeExpr::Named { name: target_name, .. } = target {
            match expr {
                Expr::Field { obj, .. } => {
                    if let Expr::Ident(enum_name) = obj.as_ref() {
                        return enum_name == target_name;
                    }
                }
                Expr::Call { callee, .. } => {
                    if let Expr::Field { obj, .. } = callee.as_ref() {
                        if let Expr::Ident(enum_name) = obj.as_ref() {
                            return enum_name == target_name;
                        }
                    }
                }
                Expr::Ident(vname) => {
                    if let Some(TypeExpr::Named { name, .. }) = self.var_types.get(vname) {
                        return name == target_name;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn emit_match_stmt(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        assign_to: Option<&str>,
    ) -> Result<(), String> {
        let scr_ty = self.infer_type_expr(scrutinee);
        let scr_c_ty = scr_ty
            .as_ref()
            .map(|t| self.c_type(t))
            .unwrap_or_else(|| self.infer_c_type(scrutinee));
        let scr_str = self.emit_expr_str(scrutinee)?;
        self.flush_pre_stmts();

        let scr_var = self.next_tmp("match");
        self.write_indent();
        let _ = writeln!(self.out, "{scr_c_ty} {scr_var} = {scr_str};");

        let mut first = true;
        for arm in arms {
            let mut cond = String::new();
            let mut bindings: Vec<String> = Vec::new();

            match &arm.pattern {
                Pattern::Wildcard => {
                    cond.push_str("1");
                }
                Pattern::Ident(name) => {
                    if let Some(TypeExpr::ErrorUnion { ok, .. }) = &scr_ty {
                        if !matches!(**ok, TypeExpr::Unit) {
                            let ok_c = self.c_type(ok);
                            bindings.push(format!("{ok_c} {name} = {scr_var}.data.ok;"));
                        }
                    } else {
                        bindings.push(format!("{scr_c_ty} {name} = {scr_var};"));
                    }
                    cond.push_str("1");
                }
                Pattern::Variant { path, args } => {
                    if path.len() == 1 && path[0] == "ok" {
                        cond.push_str(&format!("{scr_var}.is_ok"));
                        if let Some(Pattern::Ident(vname)) = args.first() {
                            if let Some(TypeExpr::ErrorUnion { ok, .. }) = &scr_ty {
                                let ok_c = self.c_type(ok);
                                bindings.push(format!("{ok_c} {vname} = {scr_var}.data.ok;"));
                                self.var_types.insert(vname.clone(), (**ok).clone());
                            } else {
                                bindings.push(format!("int64_t {vname} = (int64_t){scr_var}.data.ok;"));
                            }
                        }
                    } else if path.len() == 1 && path[0] == "err" {
                        cond.push_str(&format!("!{scr_var}.is_ok"));
                        if let Some(Pattern::Ident(ename)) = args.first() {
                            if let Some(TypeExpr::ErrorUnion { err, .. }) = &scr_ty {
                                let err_c = self.c_type(err);
                                bindings.push(format!("{err_c} {ename} = {scr_var}.data.err;"));
                                self.var_types.insert(ename.clone(), (**err).clone());
                            }
                        }
                    } else if path.len() == 2 {
                        let ename = &path[0];
                        let vname = &path[1];
                        if let Some(einfo) = self.enums.get(ename).cloned() {
                            if let Some(vinfo) = einfo.variants.get(vname) {
                                if !einfo.has_payload {
                                    cond.push_str(&format!("{scr_var} == {ename}_{vname}"));
                                } else {
                                    cond.push_str(&format!("{scr_var}.tag == {}", vinfo.tag));
                                    for (idx, pat) in args.iter().enumerate() {
                                        if let Pattern::Ident(bname) = pat {
                                            if let Some((Some(fname), f_c_ty)) = vinfo.payload.get(idx) {
                                                bindings.push(format!(
                                                    "{f_c_ty} {bname} = {scr_var}.data.{vname}.{fname};"
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Pattern::Tuple(_) => return Err("tuple patterns in `match` not yet supported in codegen".into()),
            }

            if cond.is_empty() {
                cond.push('0');
            }

            self.write_indent();
            if first {
                let _ = writeln!(self.out, "if ({cond}) {{");
                first = false;
            } else if cond == "1" {
                let _ = writeln!(self.out, "else {{");
            } else {
                let _ = writeln!(self.out, "else if ({cond}) {{");
            }

            self.indent += 1;
            for b in bindings {
                self.write_indent();
                self.out.push_str(&b);
                self.out.push('\n');
            }
            match &arm.body {
                MatchBody::Block(blk) => {
                    for s in &blk.stmts {
                        self.emit_stmt(s)?;
                    }
                }
                MatchBody::Expr(e) => {
                    let es = self.emit_expr_str(e)?;
                    self.flush_pre_stmts();
                    self.write_indent();
                    if let Some(dst) = assign_to {
                        let _ = writeln!(self.out, "{dst} = {es};");
                    } else {
                        let _ = writeln!(self.out, "{es};");
                    }
                }
            }
            self.indent -= 1;
            self.write_indent();
            self.out.push_str("}\n");
        }

        Ok(())
    }

    fn emit_if_with_cond(
        &mut self,
        cond_str: &str,
        then_block: &Block,
        else_branch: Option<&Stmt>,
    ) -> Result<(), String> {
        let _ = write!(self.out, "if ({cond_str}) ");
        self.emit_block(then_block)?;
        if let Some(Stmt::If {
            cond: e_cond,
            then_block: e_then,
            else_branch: e_else,
            ..
        }) = else_branch
        {
            if matches!(e_cond, Expr::Bool(true)) && e_else.is_none() {
                self.out.push_str(" else ");
                self.emit_block(e_then)?;
            } else {
                let ec = self.emit_expr_str(e_cond)?;
                self.out.push_str(" else ");
                self.emit_if_with_cond(&ec, e_then, e_else.as_deref())?;
            }
        }
        Ok(())
    }

    fn emit_expr_str(&mut self, expr: &Expr) -> Result<String, String> {
        Ok(match expr {
            Expr::Int(n) => n
                .split('_')
                .filter(|p| {
                    !matches!(
                        *p,
                        "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "usize" | "isize"
                    )
                })
                .collect::<Vec<_>>()
                .join(""),
            Expr::Float(f) => f
                .split('_')
                .filter(|p| !matches!(*p, "f16" | "bf16" | "f32" | "f64"))
                .collect::<Vec<_>>()
                .join(""),
            Expr::String(s) => {
                let mut out = String::from("\"");
                for ch in s.chars() {
                    match ch {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\t' => out.push_str("\\t"),
                        '\0' => out.push_str("\\0"),
                        c => out.push(c),
                    }
                }
                out.push('"');
                out
            }
            Expr::Char(c) => format!("'{}'", c.escape_default()),
            Expr::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Expr::SelfVal => {
                if self.mut_vars.contains("self") {
                    "(*self)".to_string()
                } else {
                    "self".to_string()
                }
            }
            Expr::Ident(name) => {
                if self.mut_vars.contains(name) {
                    format!("(*{name})")
                } else {
                    name.clone()
                }
            }
            Expr::Try(inner) => {
                let inner_ty = self.infer_type_expr(inner);
                let inner_c_ty = inner_ty
                    .as_ref()
                    .map(|t| self.c_type(t))
                    .unwrap_or_else(|| "int64_t".to_string());
                let inner_str = self.emit_expr_str(inner)?;
                let tmp = self.next_tmp("try");
                self.pre_stmts.push(format!("{inner_c_ty} {tmp} = {inner_str};"));

                let ret_c = self
                    .current_fn_ret
                    .as_ref()
                    .map(|t| self.c_type(t))
                    .unwrap_or_else(|| inner_c_ty.clone());
                let mut err_block = format!("if (!{tmp}.is_ok) {{ ");
                for scope in self.defer_stack.iter().rev() {
                    for d in scope.iter().rev() {
                        err_block.push_str(d);
                        err_block.push_str("; ");
                    }
                }
                err_block.push_str(&format!(
                    "return ({ret_c}){{ .is_ok = false, .data.err = {tmp}.data.err }}; }}"
                ));
                self.pre_stmts.push(err_block);

                if let Some(TypeExpr::ErrorUnion { ok, .. }) = inner_ty {
                    if matches!(*ok, TypeExpr::Unit) {
                        "0".to_string()
                    } else {
                        format!("{tmp}.data.ok")
                    }
                } else {
                    format!("{tmp}.data.ok")
                }
            }
            Expr::Match { scrutinee, arms } => {
                let out_ty = arms
                    .iter()
                    .find_map(|a| match &a.body {
                        MatchBody::Expr(e) => self.infer_type_expr(e),
                        MatchBody::Block(_) => None,
                    })
                    .map(|t| self.c_type(&t))
                    .unwrap_or_else(|| "int64_t".to_string());
                let out_var = self.next_tmp("mval");
                self.pre_stmts.push(format!("{out_ty} {out_var};"));

                // Emit match into a temporary string buffer, then append to pre_stmts
                let saved_out = std::mem::take(&mut self.out);
                let saved_indent = self.indent;
                self.indent = 0;
                self.emit_match_stmt(scrutinee, arms, Some(&out_var))?;
                let match_code = std::mem::replace(&mut self.out, saved_out);
                self.indent = saved_indent;
                for line in match_code.lines() {
                    self.pre_stmts.push(line.to_string());
                }
                out_var
            }
            Expr::Unary { op, expr } => {
                let inner = self.emit_expr_str(expr)?;
                match op.as_str() {
                    "not" => format!("(!({inner}))"),
                    "mut" => {
                        if let Expr::Ident(n) = expr.as_ref() {
                            if self.mut_vars.contains(n) {
                                n.clone()
                            } else {
                                format!("(&{n})")
                            }
                        } else {
                            format!("(&({inner}))")
                        }
                    }
                    "move" => inner,
                    other => format!("({other}{inner})"),
                }
            }
            Expr::Binary { left, op, right } => {
                let l = self.emit_expr_str(left)?;
                let r = self.emit_expr_str(right)?;
                if (op == "==" || op == "!=")
                    && self.slice_elem_c_of_expr(left).as_deref() == Some("uint8_t")
                    && matches!(right.as_ref(), Expr::String(_))
                {
                    let eq_call = format!("zev_u8slice_eq_str({l}, {r})");
                    return Ok(if op == "!=" {
                        format!("(!{eq_call})")
                    } else {
                        eq_call
                    });
                }
                let c_op = match op.as_str() {
                    "and" => "&&",
                    "or" => "||",
                    other => other,
                };
                format!("({l} {c_op} {r})")
            }
            Expr::Cast { expr, ty } => {
                let inner = self.emit_expr_str(expr)?;
                let c_ty = self.c_type(ty);
                format!("(({c_ty})({inner}))")
            }
            Expr::StructLit { name, fields, .. } => {
                let mut parts = Vec::new();
                for (fname, fval) in fields {
                    let v = self.emit_expr_str(fval)?;
                    parts.push(format!(".{fname} = {v}"));
                }
                format!("({name}){{ {} }}", parts.join(", "))
            }
            Expr::Field { obj, name } => {
                if let Expr::Ident(base) = obj.as_ref() {
                    if let Some(einfo) = self.enums.get(base) {
                        if !einfo.has_payload {
                            return Ok(format!("{base}_{name}"));
                        } else if let Some(vinfo) = einfo.variants.get(name) {
                            return Ok(format!("({base}){{ .tag = {} }}", vinfo.tag));
                        }
                    }
                    if self.mut_vars.contains(base) {
                        return Ok(format!("{base}->{name}"));
                    }
                }
                let o = self.emit_expr_str(obj)?;
                format!("{o}.{name}")
            }
            Expr::Index { obj, index } => {
                if let Some(elem_c) = self.slice_elem_c_of_expr(obj) {
                    if let Some(sinfo) = self.slice_types.get(&elem_c).cloned() {
                        let o = self.emit_expr_str(obj)?;
                        if let Expr::Range { start, end, .. } = index.as_ref() {
                            let st = self.emit_expr_str(start)?;
                            let en = self.emit_expr_str(end)?;
                            return Ok(format!("{}({o}, (size_t)({st}), (size_t)({en}))", sinfo.sub_fn));
                        }
                        let i = self.emit_expr_str(index)?;
                        return Ok(format!("(*{}({o}, (size_t)({i})))", sinfo.at_fn));
                    }
                }
                let o = self.emit_expr_str(obj)?;
                let i = self.emit_expr_str(index)?;
                format!("{o}[{i}]")
            }
            Expr::Call {
                callee,
                type_args,
                args,
            } => {
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if name == "len" && args.is_empty() && self.slice_elem_c_of_expr(obj).is_some() {
                        let o = self.emit_expr_str(obj)?;
                        return Ok(format!("((size_t)({o}.len))"));
                    }
                    if let Expr::Ident(mod_name) = obj.as_ref() {
                        if mod_name == "io" && (name == "println" || name == "print") {
                            return self.emit_io_print(name == "println", args);
                        }
                        if mod_name == "bytes" && name == "split_once" && args.len() >= 2 {
                            let s = self.emit_expr_str(&args[0].value)?;
                            let d = self.emit_expr_str(&args[1].value)?;
                            return Ok(format!("zev_bytes_split_once({s}, {d})"));
                        }
                        if mod_name == "TcpListener" && name == "bind" {
                            let port = args
                                .first()
                                .map(|a| self.emit_expr_str(&a.value))
                                .transpose()?
                                .unwrap_or_else(|| "8080".to_string());
                            return Ok(format!("zev_tcp_bind((uint16_t)({port}))"));
                        }
                        if mod_name == "TcpStream" && name == "connect" && args.len() >= 2 {
                            let host = self.emit_expr_str(&args[0].value)?;
                            let port = self.emit_expr_str(&args[1].value)?;
                            return Ok(format!("zev_tcp_connect({host}, (uint16_t)({port}))"));
                        }
                        if mod_name == "File" && (name == "create" || name == "open") {
                            let p = args
                                .first()
                                .map(|a| self.emit_expr_str(&a.value))
                                .transpose()?
                                .unwrap_or_else(|| "\"\"".to_string());
                            return Ok(format!("zev_file_{name}({p})"));
                        }
                        if name == "new" {
                            if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
                                if gname == "Channel" {
                                    let elem_c = gargs
                                        .first()
                                        .and_then(|a| match a {
                                            TypeArg::Type(t) => Some(self.c_type(t)),
                                            _ => None,
                                        })
                                        .unwrap_or_else(|| "int32_t".to_string());
                                    let cinfo = self.get_or_register_channel(&elem_c);
                                    let cap_s = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "16".to_string());
                                    return Ok(format!("{}( (size_t)({}) )", cinfo.new_fn, cap_s));
                                }
                            }
                        }
                        if name == "alloc" && self.active_regions.contains(mod_name) {
                            let elem_c = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.c_type(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "uint8_t".to_string());
                            let count_s = args
                                .first()
                                .map(|a| self.emit_expr_str(&a.value))
                                .transpose()?
                                .unwrap_or_else(|| "1".to_string());
                            let sinfo = self.get_or_register_slice(&elem_c);
                            return Ok(format!(
                                "({}){{ .ptr = ({elem_c}*)zev_arena_alloc(&{mod_name}, sizeof({elem_c}) * (size_t)({count_s}), _Alignof({elem_c})), .len = (size_t)({count_s}) }}",
                                sinfo.c_name
                            ));
                        }
                        // Associated function call: Struct.method(args...)
                        if self.structs.contains(mod_name) {
                            if let Some(minfo) = self.impl_methods.get(&(mod_name.clone(), name.clone())).cloned() {
                                let mut rendered_args = Vec::new();
                                for a in args {
                                    if a.intent == Intent::Mut {
                                        if let Expr::Ident(n) = &a.value {
                                            if self.mut_vars.contains(n) {
                                                rendered_args.push(n.clone());
                                            } else {
                                                rendered_args.push(format!("&{n}"));
                                            }
                                            continue;
                                        }
                                    }
                                    rendered_args.push(self.emit_expr_str(&a.value)?);
                                }
                                return Ok(format!("{}({})", minfo.c_name, rendered_args.join(", ")));
                            }
                        }
                        // Tagged enum variant construction: Enum.Variant(args...)
                        if let Some(einfo) = self.enums.get(mod_name).cloned() {
                            if let Some(vinfo) = einfo.variants.get(name) {
                                let mut inits = Vec::new();
                                for (idx, a) in args.iter().enumerate() {
                                    let val = self.emit_expr_str(&a.value)?;
                                    if let Some((Some(fname), _)) = vinfo.payload.get(idx) {
                                        inits.push(format!(".{fname} = {val}"));
                                    }
                                }
                                return Ok(format!(
                                    "({mod_name}){{ .tag = {}, .data.{name} = {{ {} }} }}",
                                    vinfo.tag,
                                    inits.join(", ")
                                ));
                            }
                        }
                    }
                }
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
                        if gname == "Simd" {
                            let (lanes, elem_c) = self.extract_simd_args(gargs);
                            let sv = self.get_or_register_simd(&elem_c, lanes);
                            if name == "splat" {
                                let v = args
                                    .first()
                                    .map(|a| self.emit_expr_str(&a.value))
                                    .transpose()?
                                    .unwrap_or_else(|| "0".to_string());
                                return Ok(format!("{}({v})", sv.splat_fn));
                            }
                            if name == "from" {
                                let mut vals = Vec::new();
                                for a in args {
                                    vals.push(self.emit_expr_str(&a.value)?);
                                }
                                return Ok(format!("({}){{ {} }}", sv.c_name, vals.join(", ")));
                            }
                        }
                        if gname == "Channel" && name == "new" {
                            let elem_c = gargs
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.c_type(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "int32_t".to_string());
                            let cinfo = self.get_or_register_channel(&elem_c);
                            let cap_s = args
                                .first()
                                .map(|a| self.emit_expr_str(&a.value))
                                .transpose()?
                                .unwrap_or_else(|| "16".to_string());
                            return Ok(format!("{}((size_t)({}))", cinfo.new_fn, cap_s));
                        }
                    }
                    if let Some(TypeExpr::Named { name: ch_name, args: ch_args }) = self.infer_type_expr(obj) {
                        if ch_name == "TcpListener" {
                            let o = self.emit_expr_str(obj)?;
                            match name.as_str() {
                                "local_port" => return Ok(format!("zev_tcp_local_port({o})")),
                                "accept" => return Ok(format!("zev_tcp_accept({o})")),
                                "close" => return Ok(format!("close({o}.fd)")),
                                _ => {}
                            }
                        }
                        if ch_name == "TcpStream" {
                            let o = self.emit_expr_str(obj)?;
                            match name.as_str() {
                                "read" => {
                                    let buf = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "0".to_string());
                                    return Ok(format!("read({o}.fd, {buf}.ptr, {buf}.len)"));
                                }
                                "write_all" => {
                                    let data = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "\"\"".to_string());
                                    return Ok(format!("write({o}.fd, {data}, strlen({data}))"));
                                }
                                "close" => return Ok(format!("close({o}.fd)")),
                                _ => {}
                            }
                        }
                        if ch_name == "File" {
                            let o = self.emit_expr_str(obj)?;
                            match name.as_str() {
                                "write_str" => {
                                    let s = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "\"\"".to_string());
                                    return Ok(format!("fwrite({s}, 1, strlen({s}), {o}.fp)"));
                                }
                                "read" => {
                                    let buf = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "0".to_string());
                                    return Ok(format!("fread({buf}.ptr, 1, {buf}.len, {o}.fp)"));
                                }
                                "close" => return Ok(format!("fclose({o}.fp)")),
                                _ => {}
                            }
                        }
                        if ch_name == "Simd" {
                            let (lanes, elem_c) = self.extract_simd_args(&ch_args);
                            let sv = self.get_or_register_simd(&elem_c, lanes);
                            let v_expr = self.emit_expr_str(obj)?;
                            match name.as_str() {
                                "reduce_add" => return Ok(format!("{}({v_expr})", sv.reduce_add_fn)),
                                "reduce_max" => return Ok(format!("{}({v_expr})", sv.reduce_max_fn)),
                                _ => {}
                            }
                        }
                        if ch_name == "Channel" {
                            let elem_c = ch_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.c_type(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "int32_t".to_string());
                            let cinfo = self.get_or_register_channel(&elem_c);
                            let ch_expr = self.emit_expr_str(obj)?;
                            match name.as_str() {
                                "send" => {
                                    let val = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "0".to_string());
                                    return Ok(format!("{}({ch_expr}, {val})", cinfo.send_fn));
                                }
                                "recv" => {
                                    return Ok(format!("{}({ch_expr})", cinfo.recv_fn));
                                }
                                "close" => {
                                    return Ok(format!("{}({ch_expr})", cinfo.close_fn));
                                }
                                _ => {}
                            }
                        }
                    }
                }
                // Instance method call: obj.method(args...)
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Some(TypeExpr::Named { name: struct_name, .. }) = self.infer_type_expr(obj) {
                        if let Some(minfo) = self.impl_methods.get(&(struct_name, name.clone())).cloned() {
                            if minfo.has_self {
                                let mut rendered_args = Vec::new();
                                let self_arg = if minfo.mut_self {
                                    if let Expr::Ident(n) = obj.as_ref() {
                                        if self.mut_vars.contains(n) {
                                            n.clone()
                                        } else {
                                            format!("&{n}")
                                        }
                                    } else {
                                        let o = self.emit_expr_str(obj)?;
                                        format!("&({o})")
                                    }
                                } else {
                                    self.emit_expr_str(obj)?
                                };
                                rendered_args.push(self_arg);
                                for a in args {
                                    if a.intent == Intent::Mut {
                                        if let Expr::Ident(n) = &a.value {
                                            if self.mut_vars.contains(n) {
                                                rendered_args.push(n.clone());
                                            } else {
                                                rendered_args.push(format!("&{n}"));
                                            }
                                            continue;
                                        }
                                    }
                                    rendered_args.push(self.emit_expr_str(&a.value)?);
                                }
                                return Ok(format!("{}({})", minfo.c_name, rendered_args.join(", ")));
                            }
                        }
                    }
                }
                let c = if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Expr::Ident(mod_name) = obj.as_ref() {
                        if self.imported_modules.contains(mod_name) && !self.var_types.contains_key(mod_name) {
                            name.clone()
                        } else {
                            self.emit_expr_str(callee)?
                        }
                    } else {
                        self.emit_expr_str(callee)?
                    }
                } else {
                    self.emit_expr_str(callee)?
                };
                let mut rendered_args = Vec::new();
                for a in args {
                    if a.intent == Intent::Mut {
                        if let Expr::Ident(n) = &a.value {
                            if self.mut_vars.contains(n) {
                                rendered_args.push(n.clone());
                            } else {
                                rendered_args.push(format!("&{n}"));
                            }
                            continue;
                        }
                    }
                    rendered_args.push(self.emit_expr_str(&a.value)?);
                }
                format!("{c}({})", rendered_args.join(", "))
            }
            _ => return Err("unsupported expression in Stage 1 codegen".into()),
        })
    }

    fn emit_io_print(&mut self, newline: bool, args: &[CallArg]) -> Result<String, String> {
        if args.is_empty() {
            return Ok(if newline {
                "printf(\"\\n\")".to_string()
            } else {
                "0".to_string()
            });
        }
        let arg = &args[0].value;
        let rendered = self.emit_expr_str(arg)?;
        let nl = if newline { "\\n" } else { "" };
        let fmt = match arg {
            Expr::String(_) => format!("\"%s{nl}\""),
            Expr::Float(_) => format!("\"%f{nl}\""),
            Expr::Bool(_) => format!("\"%d{nl}\""),
            _ => format!("\"%lld{nl}\""),
        };
        let cast = match arg {
            Expr::String(_) => rendered,
            Expr::Float(_) => format!("(double)({rendered})"),
            _ => format!("(long long)({rendered})"),
        };
        Ok(format!("printf({fmt}, {cast})"))
    }

    fn collect_slices_in_block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Binding { ty, value, .. } => {
                    if let Some(t) = ty {
                        self.register_slices_in_type(t);
                    }
                    self.collect_slices_in_expr(value);
                }
                Stmt::Region { name, body, .. } => {
                    self.active_regions.insert(name.clone());
                    self.collect_slices_in_block(body);
                    self.active_regions.remove(name);
                }
                Stmt::If {
                    then_block,
                    else_branch,
                    ..
                } => {
                    self.collect_slices_in_block(then_block);
                    if let Some(eb) = else_branch {
                        if let Stmt::If { then_block: b, .. } = eb.as_ref() {
                            self.collect_slices_in_block(b);
                        }
                    }
                }
                Stmt::For { body, .. }
                | Stmt::While { body, .. }
                | Stmt::Loop { body, .. }
                | Stmt::Unsafe { body, .. } => self.collect_slices_in_block(body),
                Stmt::Expr(e, _) => self.collect_slices_in_expr(e),
                _ => {}
            }
        }
    }

    fn collect_slices_in_expr(&mut self, expr: &Expr) {
        if let Expr::Call {
            callee, type_args, args, ..
        } = expr
        {
            if let Expr::Field { obj, name } = callee.as_ref() {
                if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
                    if gname == "Simd" {
                        let (lanes, elem_c) = self.extract_simd_args(gargs);
                        self.get_or_register_simd(&elem_c, lanes);
                    }
                    if gname == "Channel" && name == "new" {
                        let elem_c = gargs
                            .first()
                            .and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.c_type(t)),
                                _ => None,
                            })
                            .unwrap_or_else(|| "int32_t".to_string());
                        self.get_or_register_channel(&elem_c);
                    }
                }
                if let Expr::Ident(rname) = obj.as_ref() {
                    if name == "alloc" && self.active_regions.contains(rname) {
                        let elem_c = type_args
                            .first()
                            .and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.c_type(t)),
                                _ => None,
                            })
                            .unwrap_or_else(|| "uint8_t".to_string());
                        self.get_or_register_slice(&elem_c);
                    }
                }
            }
            for a in args {
                if let Expr::Closure { body, .. } = &a.value {
                    self.collect_slices_in_block(body);
                }
            }
        } else if let Expr::Try(inner) = expr {
            self.collect_slices_in_expr(inner);
        }
    }

    fn try_emit_task_scope_or_spawn(&mut self, expr: &Expr) -> Result<bool, String> {
        let inner = match expr {
            Expr::Try(e) => e.as_ref(),
            other => other,
        };
        let Expr::Call { callee, args, .. } = inner else {
            return Ok(false);
        };
        let Expr::Field { obj, name } = callee.as_ref() else {
            return Ok(false);
        };
        let Expr::Ident(obj_name) = obj.as_ref() else {
            return Ok(false);
        };

        // 1. task.scope(|s| { ... })
        if obj_name == "task" && name == "scope" {
            if let Some(arg0) = args.first() {
                if let Expr::Closure { params, body, .. } = &arg0.value {
                    let scope_param = params
                        .first()
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| "_s".to_string());
                    let scope_var = self.next_tmp("scope");
                    let prev_scope = self.task_scope_var.replace(scope_var.clone());

                    self.write_indent();
                    self.out.push_str("{\n");
                    self.indent += 1;
                    self.write_indent();
                    let _ = writeln!(self.out, "ZevTaskScope {scope_var} = {{ .count = 0 }};");
                    self.defer_stack.push(Vec::new());
                    self.var_types.insert(
                        scope_param,
                        TypeExpr::Named {
                            name: "TaskScope".to_string(),
                            args: Vec::new(),
                        },
                    );
                    for s in &body.stmts {
                        self.emit_stmt(s)?;
                    }
                    self.emit_defers_for_current_scope()?;
                    self.defer_stack.pop();
                    let join_idx = self.next_tmp("join");
                    self.write_indent();
                    let _ = writeln!(
                        self.out,
                        "for (size_t {join_idx} = 0; {join_idx} < {scope_var}.count; {join_idx}++) {{ pthread_join({scope_var}.threads[{join_idx}], NULL); }}"
                    );
                    self.indent -= 1;
                    self.write_indent();
                    self.out.push_str("}\n");

                    self.task_scope_var = prev_scope;
                    return Ok(true);
                }
            }
        }

        // 2. s.spawn(|| { ... })
        if name == "spawn" {
            if let Some(scope_var) = self.task_scope_var.clone() {
                if let Some(arg0) = args.first() {
                    if let Expr::Closure { body, .. } = &arg0.value {
                        let mut free_vars = Vec::new();
                        let mut seen = HashSet::new();
                        self.collect_idents_in_block(body, &mut seen, &mut free_vars);

                        let task_id = self.task_fns.len();
                        let env_struct = format!("__ZevTaskEnv_{task_id}");
                        let task_fn = format!("__zev_task_fn_{task_id}");

                        let mut tfn = String::new();
                        let _ = writeln!(tfn, "typedef struct {{");
                        for v in &free_vars {
                            let ty = self
                                .var_types
                                .get(v)
                                .map(|t| self.c_type(t))
                                .unwrap_or_else(|| "int64_t".to_string());
                            let _ = writeln!(tfn, "    {ty} {v};");
                        }
                        if free_vars.is_empty() {
                            let _ = writeln!(tfn, "    int _dummy;");
                        }
                        let _ = writeln!(tfn, "}} {env_struct};");
                        let _ = writeln!(tfn, "static void* {task_fn}(void* __arg) {{");
                        let _ = writeln!(tfn, "    {env_struct}* __env = ({env_struct}*)__arg;");
                        for v in &free_vars {
                            let ty = self
                                .var_types
                                .get(v)
                                .map(|t| self.c_type(t))
                                .unwrap_or_else(|| "int64_t".to_string());
                            let _ = writeln!(tfn, "    {ty} {v} = __env->{v};");
                        }
                        let _ = writeln!(tfn, "    free(__env);");

                        let saved_out = std::mem::take(&mut self.out);
                        let saved_indent = self.indent;
                        self.indent = 1;
                        self.defer_stack.push(Vec::new());
                        for s in &body.stmts {
                            self.emit_stmt(s)?;
                        }
                        self.emit_defers_for_current_scope()?;
                        self.defer_stack.pop();
                        let body_code = std::mem::replace(&mut self.out, saved_out);
                        self.indent = saved_indent;

                        tfn.push_str(&body_code);
                        let _ = writeln!(tfn, "    return NULL;");
                        let _ = writeln!(tfn, "}}");
                        self.task_fns.push(tfn);

                        let env_var = self.next_tmp("env");
                        self.write_indent();
                        let _ = writeln!(
                            self.out,
                            "{env_struct}* {env_var} = ({env_struct}*)malloc(sizeof({env_struct}));"
                        );
                        for v in &free_vars {
                            self.write_indent();
                            let _ = writeln!(self.out, "{env_var}->{v} = {v};");
                        }
                        self.write_indent();
                        let _ = writeln!(
                            self.out,
                            "pthread_create(&{scope_var}.threads[{scope_var}.count++], NULL, {task_fn}, {env_var});"
                        );
                        return Ok(true);
                    }
                }
            }
        }

        Ok(false)
    }

    fn collect_idents_in_block(
        &self,
        block: &Block,
        seen: &mut HashSet<String>,
        out: &mut Vec<String>,
    ) {
        for s in &block.stmts {
            match s {
                Stmt::Binding { value, .. } | Stmt::Defer(value, _) | Stmt::Expr(value, _) => {
                    self.collect_idents_in_expr(value, seen, out);
                }
                Stmt::Assign { target, value, .. } => {
                    self.collect_idents_in_expr(target, seen, out);
                    self.collect_idents_in_expr(value, seen, out);
                }
                Stmt::Return(Some(e), _) => self.collect_idents_in_expr(e, seen, out),
                Stmt::If {
                    cond,
                    then_block,
                    else_branch,
                    ..
                } => {
                    self.collect_idents_in_expr(cond, seen, out);
                    self.collect_idents_in_block(then_block, seen, out);
                    if let Some(eb) = else_branch {
                        if let Stmt::If { then_block: b, .. } = eb.as_ref() {
                            self.collect_idents_in_block(b, seen, out);
                        }
                    }
                }
                Stmt::For { iter, body, .. } => {
                    self.collect_idents_in_expr(iter, seen, out);
                    self.collect_idents_in_block(body, seen, out);
                }
                Stmt::While { cond, body, .. } => {
                    self.collect_idents_in_expr(cond, seen, out);
                    self.collect_idents_in_block(body, seen, out);
                }
                Stmt::Loop { body, .. } | Stmt::Unsafe { body, .. } => {
                    self.collect_idents_in_block(body, seen, out);
                }
                _ => {}
            }
        }
    }

    fn collect_idents_in_expr(
        &self,
        expr: &Expr,
        seen: &mut HashSet<String>,
        out: &mut Vec<String>,
    ) {
        match expr {
            Expr::Ident(n) => {
                if self.var_types.contains_key(n) && seen.insert(n.clone()) {
                    out.push(n.clone());
                }
            }
            Expr::Unary { expr, .. } | Expr::Try(expr) | Expr::Cast { expr, .. } => {
                self.collect_idents_in_expr(expr, seen, out);
            }
            Expr::Binary { left, right, .. } => {
                self.collect_idents_in_expr(left, seen, out);
                self.collect_idents_in_expr(right, seen, out);
            }
            Expr::Field { obj, .. } => self.collect_idents_in_expr(obj, seen, out),
            Expr::Index { obj, index } => {
                self.collect_idents_in_expr(obj, seen, out);
                self.collect_idents_in_expr(index, seen, out);
            }
            Expr::Call { callee, args, .. } => {
                self.collect_idents_in_expr(callee, seen, out);
                for a in args {
                    self.collect_idents_in_expr(&a.value, seen, out);
                }
            }
            _ => {}
        }
    }

    fn slice_elem_c_of_expr(&self, expr: &Expr) -> Option<String> {
        let ty = self.infer_type_expr(expr)?;
        self.slice_elem_c_of_type(&ty)
    }

    fn slice_elem_c_of_type(&self, ty: &TypeExpr) -> Option<String> {
        match ty {
            TypeExpr::Named { name, args } if name == "Slice" || name == "MutSlice" => {
                let elem_c = args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.c_type(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "uint8_t".to_string());
                Some(elem_c)
            }
            TypeExpr::View { inner, .. } => self.slice_elem_c_of_type(inner),
            _ => None,
        }
    }

    fn extract_simd_args(&self, args: &[TypeArg]) -> (usize, String) {
        let lanes = args
            .first()
            .and_then(|a| match a {
                TypeArg::Int(n) => n.parse::<usize>().ok(),
                _ => None,
            })
            .unwrap_or(4);
        let elem_c = args
            .get(1)
            .and_then(|a| match a {
                TypeArg::Type(t) => Some(self.c_type(t)),
                _ => None,
            })
            .unwrap_or_else(|| "float".to_string());
        (lanes, elem_c)
    }

    fn extract_arena_cap(expr: &Expr) -> &Expr {
        let inner = match expr {
            Expr::Try(e) => e.as_ref(),
            other => other,
        };
        if let Expr::Call { args, .. } = inner {
            if let Some(first) = args.first() {
                return &first.value;
            }
        }
        inner
    }

    fn infer_type_expr(&self, expr: &Expr) -> Option<TypeExpr> {
        match expr {
            Expr::Ident(n) => self.var_types.get(n).cloned(),
            Expr::Field { obj, .. } => {
                if let Expr::Ident(enum_name) = obj.as_ref() {
                    if self.enums.contains_key(enum_name) {
                        return Some(TypeExpr::Named {
                            name: enum_name.clone(),
                            args: Vec::new(),
                        });
                    }
                }
                None
            }
            Expr::Call {
                callee, type_args, ..
            } => {
                if let Expr::Ident(fname) = callee.as_ref() {
                    self.fn_ret_types.get(fname).cloned()
                } else if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
                        if gname == "Simd" && (name == "splat" || name == "from") {
                            return Some(TypeExpr::Named {
                                name: "Simd".to_string(),
                                args: gargs.clone(),
                            });
                        }
                        if gname == "Channel" && name == "new" {
                            return Some(TypeExpr::Named {
                                name: "Channel".to_string(),
                                args: gargs.clone(),
                            });
                        }
                    }
                    if let Some(TypeExpr::Named { name: ch_name, args: ch_args }) = self.infer_type_expr(obj) {
                        if ch_name == "TcpListener" && name == "accept" {
                            return Some(TypeExpr::Named {
                                name: "TcpStream".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if ch_name == "TcpListener" && name == "local_port" {
                            return Some(TypeExpr::Named {
                                name: "u16".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if ch_name == "Simd" && (name == "reduce_add" || name == "reduce_max") {
                            return ch_args.get(1).and_then(|a| match a {
                                TypeArg::Type(t) => Some(t.clone()),
                                _ => None,
                            });
                        }
                        if ch_name == "Channel" && name == "recv" {
                            return ch_args.first().and_then(|a| match a {
                                TypeArg::Type(t) => Some(t.clone()),
                                _ => None,
                            });
                        }
                    }
                    if let Expr::Ident(obj_name) = obj.as_ref() {
                        if obj_name == "TcpListener" && name == "bind" {
                            return Some(TypeExpr::Named {
                                name: "TcpListener".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if obj_name == "TcpStream" && name == "connect" {
                            return Some(TypeExpr::Named {
                                name: "TcpStream".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if obj_name == "File" && (name == "create" || name == "open") {
                            return Some(TypeExpr::Named {
                                name: "File".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if name == "alloc" && self.active_regions.contains(obj_name) {
                            let inner = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(t.clone()),
                                    _ => None,
                                })
                                .unwrap_or(TypeExpr::Named {
                                    name: "u8".to_string(),
                                    args: Vec::new(),
                                });
                            return Some(TypeExpr::Named {
                                name: "Slice".to_string(),
                                args: vec![TypeArg::Type(inner)],
                            });
                        }
                        if self.structs.contains(obj_name) {
                            if let Some(minfo) = self.impl_methods.get(&(obj_name.clone(), name.clone())) {
                                return minfo.ret_type.clone().map(|t| match t {
                                    TypeExpr::SelfType => TypeExpr::Named {
                                        name: obj_name.clone(),
                                        args: Vec::new(),
                                    },
                                    other => other,
                                });
                            }
                        }
                        if self.enums.contains_key(obj_name) {
                            return Some(TypeExpr::Named {
                                name: obj_name.clone(),
                                args: Vec::new(),
                            });
                        }
                        if self.imported_modules.contains(obj_name) {
                            return self.fn_ret_types.get(name).cloned();
                        }
                    }
                    None
                } else {
                    None
                }
            }
            Expr::Index { obj, index } => {
                if matches!(index.as_ref(), Expr::Range { .. }) {
                    self.infer_type_expr(obj)
                } else {
                    None
                }
            }
            Expr::Binary { left, op, .. } => {
                if !matches!(op.as_str(), "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or") {
                    if let Some(t) = self.infer_type_expr(left) {
                        if matches!(&t, TypeExpr::Named { name, .. } if name == "Simd") {
                            return Some(t);
                        }
                    }
                }
                None
            }
            Expr::Try(inner) => {
                if let Some(TypeExpr::ErrorUnion { ok, .. }) = self.infer_type_expr(inner) {
                    Some(*ok)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn infer_c_type(&self, expr: &Expr) -> String {
        if let Some(t) = self.infer_type_expr(expr) {
            return self.c_type(&t);
        }
        match expr {
            Expr::Int(_) => "int32_t".to_string(),
            Expr::Float(_) => "double".to_string(),
            Expr::String(_) => "const char*".to_string(),
            Expr::Char(_) => "char".to_string(),
            Expr::Bool(_) => "bool".to_string(),
            Expr::StructLit { name, .. } => name.clone(),
            Expr::Call {
                callee, type_args, ..
            } => {
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Expr::Ident(rname) = obj.as_ref() {
                        if name == "alloc" && self.active_regions.contains(rname) {
                            let elem_c = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.c_type(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "uint8_t".to_string());
                            if let Some(sinfo) = self.slice_types.get(&elem_c) {
                                return sinfo.c_name.clone();
                            }
                        }
                    }
                }
                "int64_t".to_string()
            }
            _ => "int64_t".to_string(),
        }
    }

    fn c_type(&self, ty: &TypeExpr) -> String {
        match ty {
            TypeExpr::Unit => "void".to_string(),
            TypeExpr::SelfType => self
                .current_impl_type
                .clone()
                .unwrap_or_else(|| "int64_t".to_string()),
            TypeExpr::View { inner, .. } => self.c_type(inner),
            TypeExpr::ErrorUnion { ok, err } => {
                let key = (self.c_type(ok), self.c_type(err));
                self.result_types
                    .get(&key)
                    .map(|r| r.c_name.clone())
                    .unwrap_or_else(|| "int64_t".to_string())
            }
            TypeExpr::Named { name, args } => match name.as_str() {
                "Simd" => {
                    let (lanes, elem_c) = self.extract_simd_args(args);
                    self.simd_types
                        .get(&(elem_c, lanes))
                        .map(|s| s.c_name.clone())
                        .unwrap_or_else(|| "int64_t".to_string())
                }
                "Channel" => {
                    let elem_c = args
                        .first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.c_type(t)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "int32_t".to_string());
                    self.channel_types
                        .get(&elem_c)
                        .map(|c| format!("{}*", c.c_name))
                        .unwrap_or_else(|| "void*".to_string())
                }
                "Slice" | "MutSlice" => {
                    let elem_c = args
                        .first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.c_type(t)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "uint8_t".to_string());
                    self.slice_types
                        .get(&elem_c)
                        .map(|s| s.c_name.clone())
                        .unwrap_or_else(|| "int64_t".to_string())
                }
                "i8" => "int8_t".to_string(),
                "i16" => "int16_t".to_string(),
                "i32" => "int32_t".to_string(),
                "i64" => "int64_t".to_string(),
                "isize" => "intptr_t".to_string(),
                "u8" => "uint8_t".to_string(),
                "u16" => "uint16_t".to_string(),
                "u32" => "uint32_t".to_string(),
                "u64" => "uint64_t".to_string(),
                "usize" => "size_t".to_string(),
                "f32" => "float".to_string(),
                "f64" => "double".to_string(),
                "bool" => "bool".to_string(),
                "char" => "char".to_string(),
                "str" => "const char*".to_string(),
                "TcpListener" => "ZevTcpListener".to_string(),
                "TcpStream" => "ZevTcpStream".to_string(),
                "File" => "ZevFile".to_string(),
                other => other.to_string(),
            },
            TypeExpr::RawPtr { is_mut, inner } => {
                let c = self.c_type(inner);
                if *is_mut {
                    format!("{c}*")
                } else {
                    format!("const {c}*")
                }
            }
            _ => "int64_t".to_string(),
        }
    }
}
