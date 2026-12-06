mod builtins_emit;
mod closure;
mod expr;
mod gpu_emit;
mod stmt;
mod types;

const LIBC_PREDECLARED: &[&str] = &[
    "abs", "puts", "strlen", "strcmp", "strncmp", "strstr", "malloc", "calloc", "realloc",
    "free", "exit", "fopen", "fclose", "fread", "fwrite", "access", "remove", "getenv", "time",
    "sleep",
];

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use zev_syntax::ast::*;

pub fn emit_c(prog: &Program) -> Result<String, String> {
    let mono = crate::monomorph::monomorphize(prog);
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
        struct_fields: HashMap::new(),
        impl_methods: HashMap::new(),
        enums: HashMap::new(),
        slice_types: HashMap::new(),
        slice_defs: Vec::new(),
        channel_types: HashMap::new(),
        channel_defs: Vec::new(),
        simd_types: HashMap::new(),
        simd_defs: Vec::new(),
        tensor_types: HashMap::new(),
        tensor_defs: Vec::new(),
        result_types: HashMap::new(),
        result_defs: Vec::new(),
        tuple_types: HashMap::new(),
        tuple_defs: Vec::new(),
        fn_types: HashMap::new(),
        fn_defs: Vec::new(),
        task_fns: Vec::new(),
        vk_kernels: HashMap::new(),
        gpu_fn_params: HashMap::new(),
        closure_vars: HashMap::new(),
        last_closure_info: None,
        task_scope_var: None,
        defer_stack: Vec::new(),
        pre_stmts: Vec::new(),
        tmp_counter: 0,
        current_fn_ret: None,
        current_fn_name: String::new(),
        current_ensures: Vec::new(),
        current_impl_type: None,
    };
    e.emit_program(&mono)?;
    Ok(e.out)
}

pub fn emit_c_header(prog: &Program) -> String {
    let mono = crate::monomorph::monomorphize(prog);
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
        struct_fields: HashMap::new(),
        impl_methods: HashMap::new(),
        enums: HashMap::new(),
        slice_types: HashMap::new(),
        slice_defs: Vec::new(),
        channel_types: HashMap::new(),
        channel_defs: Vec::new(),
        simd_types: HashMap::new(),
        simd_defs: Vec::new(),
        tensor_types: HashMap::new(),
        tensor_defs: Vec::new(),
        result_types: HashMap::new(),
        result_defs: Vec::new(),
        tuple_types: HashMap::new(),
        tuple_defs: Vec::new(),
        fn_types: HashMap::new(),
        fn_defs: Vec::new(),
        task_fns: Vec::new(),
        vk_kernels: HashMap::new(),
        gpu_fn_params: HashMap::new(),
        closure_vars: HashMap::new(),
        last_closure_info: None,
        task_scope_var: None,
        defer_stack: Vec::new(),
        pre_stmts: Vec::new(),
        tmp_counter: 0,
        current_fn_ret: None,
        current_fn_name: String::new(),
        current_ensures: Vec::new(),
        current_impl_type: None,
    };

    let mut hdr = String::new();
    hdr.push_str("#ifndef ZEV_GENERATED_H\n#define ZEV_GENERATED_H\n\n");
    hdr.push_str("#include <stdint.h>\n#include <stdbool.h>\n#include <stddef.h>\n\n");
    hdr.push_str("#ifdef __cplusplus\nextern \"C\" {\n#endif\n\n");

    for item in &mono.items {
        if let Item::Struct(s) = item {
            if s.is_pub || s.attrs.iter().any(|a| a.name == "repr") {
                hdr.push_str(&format!("typedef struct {} {};\n", s.name, s.name));
                hdr.push_str(&e.emit_struct_str(s));
            }
        }
    }

    for item in &mono.items {
        if let Item::Fn(f) = item {
            let is_test = f.attrs.iter().any(|a| a.name == "test");
            if f.is_pub && f.name != "main" && !is_test {
                e.emit_fn_sig(f, None);
                e.out.push_str(";\n");
            }
        }
    }
    hdr.push_str(&e.out);
    hdr.push_str("\n#ifdef __cplusplus\n}\n#endif\n\n#endif /* ZEV_GENERATED_H */\n");
    hdr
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
struct TensorTypeInfo {
    c_name: String,
    elem_c: String,
    new_fn: String,
    from_slice_fn: String,
    matmul_fn: String,
    relu_fn: String,
}

#[derive(Debug, Clone)]
struct ClosureInfo {
    c_name: String,
    ret_ty: Option<TypeExpr>,
}

#[derive(Debug, Clone)]
struct FnTypeInfo {
    c_name: String,
    param_cs: Vec<String>,
    ret_c: String,
}

#[derive(Debug, Clone)]
struct TupleTypeInfo {
    c_name: String,
    field_cs: Vec<String>,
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
    struct_fields: HashMap<(String, String), TypeExpr>,
    impl_methods: HashMap<(String, String), ImplMethodInfo>,
    enums: HashMap<String, EnumInfo>,
    slice_types: HashMap<String, SliceTypeInfo>,
    slice_defs: Vec<SliceTypeInfo>,
    channel_types: HashMap<String, ChannelTypeInfo>,
    channel_defs: Vec<ChannelTypeInfo>,
    simd_types: HashMap<(String, usize), SimdTypeInfo>,
    simd_defs: Vec<SimdTypeInfo>,
    tensor_types: HashMap<String, TensorTypeInfo>,
    tensor_defs: Vec<TensorTypeInfo>,
    result_types: HashMap<(String, String), ResultTypeInfo>,
    result_defs: Vec<ResultTypeInfo>,
    tuple_types: HashMap<Vec<String>, TupleTypeInfo>,
    tuple_defs: Vec<TupleTypeInfo>,
    fn_types: HashMap<(Vec<String>, String), FnTypeInfo>,
    fn_defs: Vec<FnTypeInfo>,
    task_fns: Vec<String>,
    vk_kernels: HashMap<String, crate::gpu_vk::VkKernelArtifact>,
    gpu_fn_params: HashMap<String, Vec<(String, String)>>,
    closure_vars: HashMap<String, ClosureInfo>,
    last_closure_info: Option<ClosureInfo>,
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


    fn emit_program(&mut self, prog: &Program) -> Result<(), String> {
        let mut header = String::new();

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
                    if f.attrs.iter().any(|a| a.name == "gpu") {
                        let gparams: Vec<(String, String)> = f
                            .params
                            .iter()
                            .map(|p| {
                                let mut cty = p
                                    .ty
                                    .as_ref()
                                    .map(|t| self.c_type(t))
                                    .unwrap_or_else(|| "int64_t".to_string());
                                if p.intent == Intent::Mut {
                                    cty.push('*');
                                }
                                (cty, p.name.clone())
                            })
                            .collect();
                        self.gpu_fn_params.insert(f.name.clone(), gparams);
                        if let Some(vk) = crate::gpu_vk::compile_gpu_kernel_to_spirv(f) {
                            self.vk_kernels.insert(f.name.clone(), vk);
                        }
                    }
                }
                Item::Struct(s) => {
                    self.structs.insert(s.name.clone());
                    for field in &s.fields {
                        self.register_slices_in_type(&field.ty);
                        self.struct_fields
                            .insert((s.name.clone(), field.name.clone()), field.ty.clone());
                    }
                }
                Item::ExternBlock { fns, .. } => {
                    for f in fns {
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
                        }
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

        let npu_matmul_spv = if self.tensor_types.contains_key("float") {
            crate::gpu_vk::compile_npu_matmul_to_spirv("float")
        } else {
            None
        };
        let npu_relu_spv = if self.tensor_types.contains_key("float") {
            crate::gpu_vk::compile_npu_relu_to_spirv("float")
        } else {
            None
        };
        let has_npu_vk = npu_matmul_spv.is_some() || npu_relu_spv.is_some();

        if !self.vk_kernels.is_empty() || has_npu_vk {
            header.push_str(crate::gpu_vk::emit_vulkan_runtime_c());
            header.push('\n');
        }
        if let Some(spv) = &npu_matmul_spv {
            let words: Vec<String> = spv.iter().map(|w| format!("0x{w:08x}u")).collect();
            let _ = writeln!(header, "static const uint32_t zev_spv_npu_matmul[] = {{ {} }};", words.join(", "));
        }
        if let Some(spv) = &npu_relu_spv {
            let words: Vec<String> = spv.iter().map(|w| format!("0x{w:08x}u")).collect();
            let _ = writeln!(header, "static const uint32_t zev_spv_npu_relu[] = {{ {} }};", words.join(", "));
        }

        // Emit Tensor<T, ...> typedefs & @npu CPU-fallback helpers
        for tv in &self.tensor_defs {
            let sinfo = self.slice_types.get(&tv.elem_c);
            let slice_c = sinfo.map(|s| s.c_name.as_str()).unwrap_or("void*");
            let _ = writeln!(
                header,
                "typedef struct {{ {}* data; size_t rows; size_t cols; size_t len; }} {};",
                tv.elem_c, tv.c_name
            );
            let _ = writeln!(
                header,
                "static inline {} {}(size_t rows, size_t cols) {{ size_t n = rows * cols; return ({}){{ .data = ({}*)calloc(n > 0 ? n : 1, sizeof({})), .rows = rows, .cols = cols, .len = n }}; }}",
                tv.c_name, tv.new_fn, tv.c_name, tv.elem_c, tv.elem_c
            );
            if sinfo.is_some() {
                let _ = writeln!(
                    header,
                    "static inline {} {}(size_t rows, size_t cols, {} s) {{ {} t = {}(rows, cols); size_t cp = t.len < s.len ? t.len : s.len; if (cp > 0) memcpy(t.data, s.ptr, cp * sizeof({})); return t; }}",
                    tv.c_name, tv.from_slice_fn, slice_c, tv.c_name, tv.new_fn, tv.elem_c
                );
            }
            let vk_matmul_try = if tv.elem_c == "float" && npu_matmul_spv.is_some() {
                "ZevVkBuf bufs[] = { { .ptr = (void*)a.data, .byte_len = a.len * sizeof(float), .writeback = false }, { .ptr = (void*)b.data, .byte_len = b.len * sizeof(float), .writeback = false }, { .ptr = (void*)c.data, .byte_len = c.len * sizeof(float), .writeback = true } }; struct { uint32_t m; uint32_t k; uint32_t n; } pc = { (uint32_t)a.rows, (uint32_t)a.cols, (uint32_t)b.cols }; if (zev_vk_dispatch(zev_spv_npu_matmul, sizeof(zev_spv_npu_matmul), (uint32_t)c.len, bufs, 3, &pc, (uint32_t)sizeof(pc))) { return c; } "
            } else {
                ""
            };
            let _ = writeln!(
                header,
                "static inline {} {}({} a, {} b) {{ if (a.cols != b.rows) {{ fprintf(stderr, \"zev: tensor matmul shape mismatch (%zu vs %zu)\\n\", a.cols, b.rows); abort(); }} {} c = {}(a.rows, b.cols); {vk_matmul_try}for (size_t i = 0; i < a.rows; i++) {{ for (size_t j = 0; j < b.cols; j++) {{ {} acc = ({})0; for (size_t k = 0; k < a.cols; k++) {{ acc += a.data[i * a.cols + k] * b.data[k * b.cols + j]; }} c.data[i * b.cols + j] = acc; }} }} return c; }}",
                tv.c_name, tv.matmul_fn, tv.c_name, tv.c_name, tv.c_name, tv.new_fn, tv.elem_c, tv.elem_c
            );
            let vk_relu_try = if tv.elem_c == "float" && npu_relu_spv.is_some() {
                "ZevVkBuf bufs[] = { { .ptr = (void*)a.data, .byte_len = a.len * sizeof(float), .writeback = false }, { .ptr = (void*)c.data, .byte_len = c.len * sizeof(float), .writeback = true } }; struct { uint32_t len; } pc = { (uint32_t)a.len }; if (zev_vk_dispatch(zev_spv_npu_relu, sizeof(zev_spv_npu_relu), (uint32_t)a.len, bufs, 2, &pc, (uint32_t)sizeof(pc))) { return c; } "
            } else {
                ""
            };
            let _ = writeln!(
                header,
                "static inline {} {}({} a) {{ {} c = {}(a.rows, a.cols); {vk_relu_try}for (size_t i = 0; i < a.len; i++) {{ {} v = a.data[i]; c.data[i] = v > ({})0 ? v : ({})0; }} return c; }}\n",
                tv.c_name, tv.relu_fn, tv.c_name, tv.c_name, tv.new_fn, tv.elem_c, tv.elem_c, tv.elem_c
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

        if !self.vk_kernels.is_empty() {
            for (kname, vk) in &self.vk_kernels {
                let words: Vec<String> = vk.spirv_words.iter().map(|w| format!("0x{w:08x}u")).collect();
                let _ = writeln!(
                    header,
                    "static const uint32_t zev_spv_{kname}[] = {{ {} }};",
                    words.join(", ")
                );
            }
            header.push('\n');
        }

        // Emit FnType typedefs known from signatures and structs before struct definitions
        let early_fn_defs = self.fn_defs.len();
        for fty in &self.fn_defs {
            let sig = if fty.param_cs.is_empty() {
                "void*".to_string()
            } else {
                format!("void*, {}", fty.param_cs.join(", "))
            };
            let _ = writeln!(
                header,
                "typedef struct {{ void* env; {} (*fn)({sig}); }} {};",
                fty.ret_c, fty.c_name
            );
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

        let saved_out = std::mem::take(&mut self.out);
        // Forward-declare functions and impl methods
        for item in &prog.items {
            match item {
                Item::Fn(f) => {
                    self.emit_fn_sig(f, None);
                    self.out.push_str(";\n");
                }
                Item::ExternBlock { fns, .. } => {
                    for f in fns {
                        if !LIBC_PREDECLARED.contains(&f.name.as_str()) {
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

        // Emit function and impl method bodies into the same temporary buffer so tuple_defs and task_fns can be placed above them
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
        for tup in &self.tuple_defs {
            let fields: Vec<String> = tup
                .field_cs
                .iter()
                .enumerate()
                .map(|(i, c)| format!("{c} f{i};"))
                .collect();
            let _ = writeln!(
                self.out,
                "typedef struct {{ {} }} {};",
                fields.join(" "),
                tup.c_name
            );
        }
        if !self.tuple_defs.is_empty() {
            self.out.push('\n');
        }
        for fty in self.fn_defs.iter().skip(early_fn_defs) {
            let sig = if fty.param_cs.is_empty() {
                "void*".to_string()
            } else {
                format!("void*, {}", fty.param_cs.join(", "))
            };
            let _ = writeln!(
                self.out,
                "typedef struct {{ void* env; {} (*fn)({sig}); }} {};",
                fty.ret_c, fty.c_name
            );
        }
        if self.fn_defs.len() > early_fn_defs {
            self.out.push('\n');
        }
        for tfn in &self.task_fns {
            self.out.push_str(tfn);
            self.out.push('\n');
        }
        self.out.push_str(&fn_bodies);

        let need_pthread = self.out.contains("ZevTaskScope") || self.out.contains("pthread_");
        let need_tcp = self.out.contains("ZevTcp") || self.out.contains("zev_tcp_");
        let need_file = self.out.contains("ZevFile") || self.out.contains("zev_file_");
        let need_arena = self.out.contains("ZevArena") || self.out.contains("zev_arena_");
        let need_argv = self.out.contains("__zev_argc") || self.out.contains("__zev_argv");
        let need_unistd = need_tcp || self.out.contains("sysconf(") || self.out.contains("sleep(") || self.out.contains("close(") || self.out.contains("read(") || self.out.contains("write(") || self.out.contains("usleep(");
        let need_time = self.out.contains("time(");

        let mut preamble = String::from(
            "#include <stdint.h>\n#include <stdbool.h>\n#include <stddef.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n",
        );
        if need_pthread {
            preamble.push_str("#include <pthread.h>\n");
        }
        if need_unistd {
            preamble.push_str("#include <unistd.h>\n");
        }
        if need_time {
            preamble.push_str("#include <time.h>\n");
        }
        if need_tcp {
            preamble.push_str("#include <sys/socket.h>\n#include <netinet/in.h>\n#include <arpa/inet.h>\n");
        }
        preamble.push('\n');
        if need_argv {
            preamble.push_str("static int __zev_argc = 0;\nstatic char** __zev_argv = NULL;\n");
        }
        if need_pthread {
            preamble.push_str("typedef struct { pthread_t threads[1024]; size_t count; } ZevTaskScope;\n");
        }
        if need_tcp {
            preamble.push_str(concat!(
                "typedef struct { int fd; } ZevTcpListener;\n",
                "typedef struct { int fd; } ZevTcpStream;\n",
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
            ));
        }
        if need_file {
            preamble.push_str(concat!(
                "typedef struct { FILE* fp; } ZevFile;\n",
                "static inline ZevFile zev_file_create(const char* path) {\n",
                "    FILE* fp = fopen(path, \"wb\"); if (!fp) { perror(\"zev_file_create\"); abort(); }\n",
                "    return (ZevFile){ .fp = fp };\n",
                "}\n",
                "static inline ZevFile zev_file_open(const char* path) {\n",
                "    FILE* fp = fopen(path, \"rb\"); if (!fp) { perror(\"zev_file_open\"); abort(); }\n",
                "    return (ZevFile){ .fp = fp };\n",
                "}\n",
            ));
        }
        if need_arena {
            preamble.push_str(concat!(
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
                "}\n",
            ));
        }
        preamble.push('\n');
        self.out = format!("{preamble}{}", self.out);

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
        let is_gpu = f.attrs.iter().any(|a| a.name == "gpu");
        let _ = write!(self.out, "{ret} {fn_name}(");
        if fn_name == "main" && f.params.is_empty() && !is_gpu {
            self.out.push_str("int __argc, char** __argv");
        } else if f.params.is_empty() && !is_gpu {
            self.out.push_str("void");
        } else {
            if is_gpu {
                self.out.push_str("size_t __zev_gid");
            }
            for (i, p) in f.params.iter().enumerate() {
                if i > 0 || is_gpu {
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
        self.closure_vars.clear();
        self.last_closure_info = None;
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
                if let TypeExpr::Fn { params: fp, ret: fr } = ty {
                    let pcs: Vec<String> = fp.iter().map(|t| self.c_type(t)).collect();
                    let rc = self.c_type(fr);
                    let finfo = self.get_or_register_fn_type(&pcs, &rc);
                    self.closure_vars.insert(
                        p.name.clone(),
                        ClosureInfo {
                            c_name: finfo.c_name,
                            ret_ty: Some((**fr).clone()),
                        },
                    );
                }
            }
        }

        self.emit_fn_sig(f, override_name);
        self.out.push_str(" {\n");
        if self.current_fn_name == "main" && f.params.is_empty() {
            self.out.push_str("    __zev_argc = __argc;\n    __zev_argv = __argv;\n");
        }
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

}
