mod calls;
mod closure;
mod constants;
mod expr;
mod match_emit;
mod stmt;

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use zev_syntax::ast::*;

fn host_target_triple() -> &'static str {
    if cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        "x86_64-pc-linux-gnu"
    } else if cfg!(all(target_arch = "aarch64", target_os = "linux")) {
        "aarch64-unknown-linux-gnu"
    } else if cfg!(all(target_arch = "x86_64", target_os = "macos")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
        "arm64-apple-darwin"
    } else {
        "x86_64-pc-linux-gnu"
    }
}

pub fn emit_llvm_ir(prog: &Program) -> Result<String, String> {
    emit_llvm_ir_opts(prog, false, None, "main.zev", false, true, None, ("app", "0.0.0", "app"), None)
}

pub fn emit_llvm_ir_with_debug(
    prog: &Program,
    source_file: &str,
    debug_info: bool,
) -> Result<String, String> {
    emit_llvm_ir_opts(prog, false, None, source_file, debug_info, true, None, ("app", "0.0.0", "app"), None)
}

pub fn emit_llvm_ir_typed(typed: &zev_sema::TypedProgram) -> Result<String, String> {
    emit_llvm_ir_opts(&typed.program, false, Some(typed), "main.zev", false, true, None, ("app", "0.0.0", "app"), None)
}

pub fn emit_llvm_ir_typed_opts(
    typed: &zev_sema::TypedProgram,
    source_file: &str,
    debug_info: bool,
    target_triple: Option<&str>,
) -> Result<String, String> {
    emit_llvm_ir_opts(
        &typed.program,
        false,
        Some(typed),
        source_file,
        debug_info,
        true,
        target_triple,
        ("app", "0.0.0", "app"),
        None,
    )
}

pub fn emit_llvm_ir_typed_with_pkg(
    typed: &zev_sema::TypedProgram,
    source_file: &str,
    debug_info: bool,
    overflow_checks: bool,
    target_triple: Option<&str>,
    pkg: (&str, &str, &str),
) -> Result<String, String> {
    emit_llvm_ir_opts(
        &typed.program,
        false,
        Some(typed),
        source_file,
        debug_info,
        overflow_checks,
        target_triple,
        pkg,
        None,
    )
}

pub fn emit_llvm_ir_lib(prog: &Program) -> Result<String, String> {
    emit_llvm_ir_opts(prog, true, None, "main.zev", false, true, None, ("app", "0.0.0", "app"), None)
}

pub fn emit_llvm_ir_lib_with_options(
    prog: &Program,
    debug: bool,
    overflow_checks: bool,
    target: Option<&str>,
    pkg: (&str, &str, &str),
) -> Result<String, String> {
    emit_llvm_ir_opts(prog, true, None, "main.zev", debug, overflow_checks, target, pkg, None)
}

pub fn emit_llvm_ir_for_target(
    prog: &Program,
    source_file: &str,
    debug_info: bool,
    target_triple: Option<&str>,
) -> Result<String, String> {
    emit_llvm_ir_opts(
        prog,
        false,
        None,
        source_file,
        debug_info,
        true,
        target_triple,
        ("app", "0.0.0", "app"),
        None,
    )
}

pub fn emit_llvm_ir_for_target_opts(
    prog: &Program,
    source_file: &str,
    debug_info: bool,
    overflow_checks: bool,
    target_triple: Option<&str>,
    pkg: (&str, &str, &str),
) -> Result<String, String> {
    emit_llvm_ir_opts(
        prog,
        false,
        None,
        source_file,
        debug_info,
        overflow_checks,
        target_triple,
        pkg,
        None,
    )
}

pub fn emit_module_llvm_ir_for_target_opts(
    prog: &Program,
    source_file: &str,
    debug_info: bool,
    overflow_checks: bool,
    target_triple: Option<&str>,
    pkg: (&str, &str, &str),
    module_filter: Option<Option<&str>>,
) -> Result<String, String> {
    emit_llvm_ir_opts(
        prog,
        false,
        None,
        source_file,
        debug_info,
        overflow_checks,
        target_triple,
        pkg,
        module_filter,
    )
}

fn emit_llvm_ir_opts(
    prog: &Program,
    c_abi_exports: bool,
    typed: Option<&zev_sema::TypedProgram>,
    source_file: &str,
    debug_info: bool,
    overflow_checks: bool,
    target_triple: Option<&str>,
    pkg: (&str, &str, &str),
    module_filter: Option<Option<&str>>,
) -> Result<String, String> {
    let mono = crate::monomorph::monomorphize(prog);
    let mut e = LlvmEmitter {
        c_abi_exports,
        debug_info,
        overflow_checks,
        debug_meta: String::new(),
        debug_next_id: 5,
        overflow_intrinsics: HashSet::new(),
        out: String::new(),
        globals: String::new(),
        extra_fns: String::new(),
        tmp_id: 0,
        str_id: 0,
        closure_id: 0,
        vars: HashMap::new(),
        var_type_exprs: HashMap::new(),
        var_slice_elems: HashMap::new(),
        var_ptr_elems: HashMap::new(),
        fn_var_sigs: HashMap::new(),
        unsigned_vars: HashSet::new(),
        unsigned_fns: HashSet::new(),
        mut_vars: HashSet::new(),
        mut_var_types: HashMap::new(),
        fn_sigs: HashMap::new(),
        bare_fn_targets: HashMap::new(),
        pub_fns: HashSet::new(),
        fn_mut_params: HashMap::new(),
        fn_param_types: HashMap::new(),
        fn_ret_type_exprs: HashMap::new(),
        declared_externs: HashSet::new(),
        imported_modules: HashSet::new(),
        constants: HashMap::new(),
        ctfe_consts: HashMap::new(),
        ctfe_fns: HashMap::new(),
        structs: HashMap::new(),
        struct_field_type_exprs: HashMap::new(),
        enums: HashMap::new(),
        type_aliases: HashMap::new(),
        impl_methods: HashMap::new(),
        task_scope_vars: HashSet::new(),
        gpu_fn_params: HashMap::new(),
        vk_kernels: HashMap::new(),
        regions: HashMap::new(),
        region_frees: Vec::new(),
        drop_vars: Vec::new(),
        drop_flags: HashMap::new(),
        moved_vars: HashSet::new(),
        current_impl_type: None,
        current_module: None,
        module_filter: module_filter.map(|o| o.map(|s| s.to_string())),
        in_unchecked: false,
        current_ret_type_expr: None,
        current_ensures: Vec::new(),
        current_lbl: "entry".to_string(),
        loop_stack: Vec::new(),
        defer_stack: Vec::new(),
        uses_rt: false,
        uses_vk: false,
        pkg_name: pkg.0.to_string(),
        pkg_version: pkg.1.to_string(),
        pkg_module: pkg.2.to_string(),
        pkg_target: target_triple.unwrap_or("native").to_string(),
    };
    if let Some(tp) = typed {
        for (fname, sig) in &tp.fn_sigs {
            let ret_inner = match &sig.ret {
                zev_sema::types::Type::ErrorUnion { ok, .. } => ok.as_ref(),
                other => other,
            };
            let is_unsigned = matches!(
                ret_inner,
                zev_sema::types::Type::Int(
                    zev_sema::types::IntKind::U8
                        | zev_sema::types::IntKind::U16
                        | zev_sema::types::IntKind::U32
                        | zev_sema::types::IntKind::U64
                        | zev_sema::types::IntKind::Usize
                )
            );
            if is_unsigned {
                e.unsigned_fns.insert(fname.clone());
            }
            if let Some(ret_llvm) = sema_ty_to_llvm(&sig.ret) {
                e.fn_sigs.entry(fname.clone()).or_insert(ret_llvm);
                let muts: Vec<bool> = sig.params.iter().map(|p| p.intent == Intent::Mut).collect();
                e.fn_mut_params.entry(fname.clone()).or_insert(muts);
            }
        }
    }
    e.emit_program(&mono)?;
    let mut rt_decls = match module_filter {
        Some(Some(_)) => String::from("@__zev_argc = external global i32\n@__zev_argv = external global ptr\n"),
        Some(None) => String::from("@__zev_argc = global i32 0\n@__zev_argv = global ptr null\n"),
        None => String::from("@__zev_argc = internal global i32 0\n@__zev_argv = internal global ptr null\n"),
    };
    let is_wasm = target_triple.is_some_and(|t| t.starts_with("wasm32"));
    if is_wasm {
        rt_decls.push_str(concat!(
            "@__zev_wasm_heap = internal global i32 65536\n",
            "define internal ptr @malloc(i64 %sz) {\nentry:\n",
            "  %sz32 = trunc i64 %sz to i32\n",
            "  %aligned0 = add i32 %sz32, 15\n",
            "  %aligned = and i32 %aligned0, -16\n",
            "  %cur = load i32, ptr @__zev_wasm_heap\n",
            "  %nxt = add i32 %cur, %aligned\n",
            "  store i32 %nxt, ptr @__zev_wasm_heap\n",
            "  %p = inttoptr i32 %cur to ptr\n",
            "  ret ptr %p\n}\n",
            "define internal void @free(ptr %p) {\nentry:\n  ret void\n}\n",
            "define internal void @abort() {\nentry:\n  unreachable\n}\n",
            "define internal i32 @printf(ptr %fmt, ...) {\nentry:\n  ret i32 0\n}\n",
            "define internal ptr @memset(ptr %dst, i32 %val, i64 %n) {\nentry:\n",
            "  %b = trunc i32 %val to i8\n",
            "  %i = alloca i64\n  store i64 0, ptr %i\n  br label %loop\nloop:\n",
            "  %idx = load i64, ptr %i\n  %c = icmp slt i64 %idx, %n\n  br i1 %c, label %body, label %done\nbody:\n",
            "  %p = getelementptr inbounds i8, ptr %dst, i64 %idx\n  store i8 %b, ptr %p\n",
            "  %ni = add i64 %idx, 1\n  store i64 %ni, ptr %i\n  br label %loop\ndone:\n  ret ptr %dst\n}\n",
            "define internal ptr @memcpy(ptr %dst, ptr %src, i64 %n) {\nentry:\n",
            "  %i = alloca i64\n  store i64 0, ptr %i\n  br label %loop\nloop:\n",
            "  %idx = load i64, ptr %i\n  %c = icmp slt i64 %idx, %n\n  br i1 %c, label %body, label %done\nbody:\n",
            "  %sp = getelementptr inbounds i8, ptr %src, i64 %idx\n  %v = load i8, ptr %sp\n",
            "  %dp = getelementptr inbounds i8, ptr %dst, i64 %idx\n  store i8 %v, ptr %dp\n",
            "  %ni = add i64 %idx, 1\n  store i64 %ni, ptr %i\n  br label %loop\ndone:\n  ret ptr %dst\n}\n",
            "define internal i32 @memcmp(ptr %a, ptr %b, i64 %n) {\nentry:\n",
            "  %i = alloca i64\n  store i64 0, ptr %i\n  br label %loop\nloop:\n",
            "  %idx = load i64, ptr %i\n  %c = icmp slt i64 %idx, %n\n  br i1 %c, label %body, label %done\nbody:\n",
            "  %ap = getelementptr inbounds i8, ptr %a, i64 %idx\n  %av = load i8, ptr %ap\n",
            "  %bp = getelementptr inbounds i8, ptr %b, i64 %idx\n  %bv = load i8, ptr %bp\n",
            "  %eq = icmp eq i8 %av, %bv\n  br i1 %eq, label %step, label %diff\ndiff:\n",
            "  %a32 = zext i8 %av to i32\n  %b32 = zext i8 %bv to i32\n  %d = sub i32 %a32, %b32\n  ret i32 %d\nstep:\n",
            "  %ni = add i64 %idx, 1\n  store i64 %ni, ptr %i\n  br label %loop\ndone:\n  ret i32 0\n}\n",
            "define internal i64 @strlen(ptr %s) {\nentry:\n",
            "  %i = alloca i64\n  store i64 0, ptr %i\n  br label %loop\nloop:\n",
            "  %idx = load i64, ptr %i\n  %p = getelementptr inbounds i8, ptr %s, i64 %idx\n  %ch = load i8, ptr %p\n",
            "  %z = icmp eq i8 %ch, 0\n  br i1 %z, label %done, label %step\nstep:\n",
            "  %ni = add i64 %idx, 1\n  store i64 %ni, ptr %i\n  br label %loop\ndone:\n  ret i64 %idx\n}\n",
            "define internal ptr @calloc(i64 %cnt, i64 %sz) {\nentry:\n",
            "  %tot = mul i64 %cnt, %sz\n  %p = call ptr @malloc(i64 %tot)\n",
            "  %r = call ptr @memset(ptr %p, i32 0, i64 %tot)\n  ret ptr %r\n}\n",
            "define internal ptr @realloc(ptr %p, i64 %sz) {\nentry:\n",
            "  %np = call ptr @malloc(i64 %sz)\n  %r = call ptr @memcpy(ptr %np, ptr %p, i64 %sz)\n  ret ptr %r\n}\n",
        ));
    } else {
        for (name, sig) in [
            ("printf", "declare i32 @printf(ptr, ...)"),
            ("malloc", "declare ptr @malloc(i64)"),
            ("free", "declare void @free(ptr)"),
            ("abort", "declare void @abort()"),
            ("strlen", "declare i64 @strlen(ptr)"),
            ("memcmp", "declare i32 @memcmp(ptr, ptr, i64)"),
            ("memcpy", "declare ptr @memcpy(ptr, ptr, i64)"),
            ("memset", "declare ptr @memset(ptr, i32, i64)"),
            ("calloc", "declare ptr @calloc(i64, i64)"),
            ("realloc", "declare ptr @realloc(ptr, i64)"),
            ("fopen", "declare ptr @fopen(ptr, ptr)"),
            ("fclose", "declare i32 @fclose(ptr)"),
            ("fread", "declare i64 @fread(ptr, i64, i64, ptr)"),
            ("fwrite", "declare i64 @fwrite(ptr, i64, i64, ptr)"),
            ("read", "declare i64 @read(i32, ptr, i64)"),
            ("write", "declare i64 @write(i32, ptr, i64)"),
            ("close", "declare i32 @close(i32)"),
        ] {
            if !e.declared_externs.contains(name) {
                rt_decls.push_str(sig);
                rt_decls.push('\n');
            }
        }
    }
    for (op_name, ty) in &e.overflow_intrinsics {
        let _ = writeln!(
            rt_decls,
            "declare {{ {ty}, i1 }} @llvm.{op_name}.with.overflow.{ty}({ty}, {ty})"
        );
    }
    if e.uses_rt {
        rt_decls.push_str(concat!(
            "declare i32 @zev_tcp_bind(i16)\n",
            "declare i16 @zev_tcp_local_port(i32)\n",
            "declare i32 @zev_tcp_accept(i32)\n",
            "declare i32 @zev_tcp_connect(ptr, i16)\n",
            "declare void @zev_contract_fail(ptr)\n",
            "declare void @zev_panic(ptr)\n",
            "declare ptr @zev_chan_new(i64, i64)\n",
            "declare void @zev_chan_free(ptr)\n",
            "declare zeroext i1 @zev_chan_send(ptr, ptr)\n",
            "declare void @zev_chan_recv(ptr, ptr)\n",
            "declare zeroext i1 @zev_chan_recv_opt(ptr, ptr)\n",
            "declare zeroext i1 @zev_chan_try_recv(ptr, ptr)\n",
            "declare void @zev_chan_close(ptr)\n",
            "declare zeroext i1 @zev_chan_try_send(ptr, ptr)\n",
            "declare ptr @zev_scope_new()\n",
            "declare void @zev_scope_spawn(ptr, ptr, ptr)\n",
            "declare void @zev_scope_join(ptr)\n",
            "declare void @zev_gpu_parallel_for(i64, ptr, ptr)\n",
        ));
        for (name, decl) in [
            ("zev_fmt_i64", "declare ptr @zev_fmt_i64(i64)\n"),
            ("zev_fmt_u64", "declare ptr @zev_fmt_u64(i64)\n"),
            ("zev_fmt_f64", "declare ptr @zev_fmt_f64(double)\n"),
            ("zev_fmt_bool", "declare ptr @zev_fmt_bool(i1)\n"),
            ("zev_fmt_join", "declare ptr @zev_fmt_join(i32, ptr, ptr)\n"),
        ] {
            if !e.declared_externs.contains(name) {
                rt_decls.push_str(decl);
            }
        }
    }
    if e.uses_vk {
        rt_decls.push_str("declare zeroext i1 @zev_vk_dispatch(ptr, i64, i32, ptr, i32, ptr, i32)\n");
    }
    rt_decls.push_str(
        "define internal { { ptr, i64 }, { ptr, i64 } } @__zev_bytes_split_once({ ptr, i64 } %s, ptr %delim) {\nentry:\n  %sptr = extractvalue { ptr, i64 } %s, 0\n  %slen = extractvalue { ptr, i64 } %s, 1\n  %dlen = call i64 @strlen(ptr %delim)\n  %i_ptr = alloca i64\n  store i64 0, ptr %i_ptr\n  br label %loop\nloop:\n  %i = load i64, ptr %i_ptr\n  %end = add i64 %i, %dlen\n  %ok = icmp ule i64 %end, %slen\n  br i1 %ok, label %body, label %not_found\nbody:\n  %p = getelementptr inbounds i8, ptr %sptr, i64 %i\n  %c = call i32 @memcmp(ptr %p, ptr %delim, i64 %dlen)\n  %eq = icmp eq i32 %c, 0\n  br i1 %eq, label %found, label %step\nstep:\n  %ni = add i64 %i, 1\n  store i64 %ni, ptr %i_ptr\n  br label %loop\nfound:\n  %l0 = insertvalue { ptr, i64 } undef, ptr %sptr, 0\n  %l1 = insertvalue { ptr, i64 } %l0, i64 %i, 1\n  %rp = getelementptr inbounds i8, ptr %sptr, i64 %end\n  %rl = sub i64 %slen, %end\n  %r0 = insertvalue { ptr, i64 } undef, ptr %rp, 0\n  %r1 = insertvalue { ptr, i64 } %r0, i64 %rl, 1\n  %p0 = insertvalue { { ptr, i64 }, { ptr, i64 } } undef, { ptr, i64 } %l1, 0\n  %p1 = insertvalue { { ptr, i64 }, { ptr, i64 } } %p0, { ptr, i64 } %r1, 1\n  ret { { ptr, i64 }, { ptr, i64 } } %p1\nnot_found:\n  %ep = getelementptr inbounds i8, ptr %sptr, i64 %slen\n  %e0 = insertvalue { ptr, i64 } undef, ptr %ep, 0\n  %e1 = insertvalue { ptr, i64 } %e0, i64 0, 1\n  %np0 = insertvalue { { ptr, i64 }, { ptr, i64 } } undef, { ptr, i64 } %s, 0\n  %np1 = insertvalue { { ptr, i64 }, { ptr, i64 } } %np0, { ptr, i64 } %e1, 1\n  ret { { ptr, i64 }, { ptr, i64 } } %np1\n}\n\n",
    );
    let triple = target_triple.unwrap_or_else(|| host_target_triple());
    let dbg_section = if e.debug_info {
        let p = std::path::Path::new(source_file);
        let fname = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("main.zev")
            .replace('"', "\\\"");
        let dir = p
            .parent()
            .and_then(|d| d.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(".")
            .replace('"', "\\\"");
        format!(
            "\n!llvm.dbg.cu = !{{!0}}\n!llvm.module.flags = !{{!3, !4}}\n!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, producer: \"zev\", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)\n!1 = !DIFile(filename: \"{fname}\", directory: \"{dir}\")\n!2 = !DISubroutineType(types: !{{}})\n!3 = !{{i32 7, !\"Dwarf Version\", i32 4}}\n!4 = !{{i32 2, !\"Debug Info Version\", i32 3}}\n{}",
            e.debug_meta
        )
    } else {
        String::new()
    };
    Ok(format!(
        "; Zev Stage 2 Direct LLVM IR\ntarget triple = \"{triple}\"\n\n{rt_decls}\n{}\n{}\n{}{dbg_section}",
        e.globals, e.out, e.extra_fns
    ))
}

fn split_llvm_tuple_types(ty: &str) -> Vec<String> {
    let inner = ty.trim().trim_start_matches('{').trim_end_matches('}');
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut cur = String::new();
    for ch in inner.chars() {
        match ch {
            '{' | '<' => {
                depth += 1;
                cur.push(ch);
            }
            '}' | '>' => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if depth == 0 => {
                let s = cur.trim().to_string();
                if !s.is_empty() {
                    out.push(s);
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let s = cur.trim().to_string();
    if !s.is_empty() {
        out.push(s);
    }
    out
}

fn ty_int_arg(args: &[TypeArg], idx: usize) -> Option<usize> {
    args.get(idx).and_then(|a| match a {
        TypeArg::Int(n) => n.parse::<usize>().ok(),
        _ => None,
    })
}

fn sema_ty_to_llvm(ty: &zev_sema::types::Type) -> Option<String> {
    use zev_sema::types::{FloatKind, IntKind, Type};
    match ty {
        Type::Unit | Type::Never => Some("void".to_string()),
        Type::Bool => Some("i1".to_string()),
        Type::Int(IntKind::I8 | IntKind::U8) => Some("i8".to_string()),
        Type::Int(IntKind::I16 | IntKind::U16) => Some("i16".to_string()),
        Type::Int(IntKind::I32 | IntKind::U32) | Type::Char => Some("i32".to_string()),
        Type::Int(IntKind::I64 | IntKind::U64 | IntKind::Isize | IntKind::Usize) => {
            Some("i64".to_string())
        }
        Type::Float(FloatKind::F32) => Some("float".to_string()),
        Type::Float(FloatKind::F64) => Some("double".to_string()),
        Type::Str | Type::String | Type::View { .. } => Some("ptr".to_string()),
        Type::Slice(_) | Type::DeviceSlice(_) | Type::Array(_) => {
            Some("{ ptr, i64 }".to_string())
        }
        Type::Tuple(ts) => {
            let parts: Option<Vec<String>> = ts.iter().map(sema_ty_to_llvm).collect();
            parts.map(|ps| format!("{{ {} }}", ps.join(", ")))
        }
        _ => None,
    }
}

#[derive(Clone)]
struct LlvmImplInfo {
    ir_name: String,
    has_self: bool,
    mut_self: bool,
    ret_ty: String,
    ret_type_expr: Option<TypeExpr>,
}

#[derive(Clone)]
struct LlvmVariantInfo {
    name: String,
    tag: usize,
    payload_tys: Vec<String>,
}

struct LlvmEmitter {
    c_abi_exports: bool,
    debug_info: bool,
    overflow_checks: bool,
    debug_meta: String,
    debug_next_id: usize,
    pub(super) overflow_intrinsics: HashSet<(String, String)>,
    out: String,
    globals: String,
    extra_fns: String,
    tmp_id: usize,
    str_id: usize,
    closure_id: usize,
    vars: HashMap<String, (String, String)>, // zev_name -> (alloca_reg, llvm_ty)
    var_type_exprs: HashMap<String, TypeExpr>,
    var_slice_elems: HashMap<String, String>,
    var_ptr_elems: HashMap<String, String>,
    fn_var_sigs: HashMap<String, (Vec<String>, String)>,
    unsigned_vars: HashSet<String>,
    unsigned_fns: HashSet<String>,
    mut_vars: HashSet<String>,
    mut_var_types: HashMap<String, String>,
    fn_sigs: HashMap<String, String>,          // fn_name -> llvm_ret_ty
    bare_fn_targets: HashMap<String, String>,  // bare_name -> ir_name
    pub_fns: HashSet<String>,
    fn_mut_params: HashMap<String, Vec<bool>>,
    fn_param_types: HashMap<String, Vec<String>>,
    fn_ret_type_exprs: HashMap<String, TypeExpr>,
    declared_externs: HashSet<String>,
    imported_modules: HashSet<String>,
    constants: HashMap<String, (String, String)>,
    ctfe_consts: HashMap<String, zev_syntax::ctfe::CtfeVal>,
    ctfe_fns: HashMap<String, FnDecl>,
    structs: HashMap<String, Vec<(String, String)>>, // struct_name -> [(field_name, llvm_ty)]
    struct_field_type_exprs: HashMap<(String, String), TypeExpr>,
    enums: HashMap<String, Vec<LlvmVariantInfo>>,
    type_aliases: HashMap<String, TypeExpr>,
    impl_methods: HashMap<(String, String), LlvmImplInfo>,
    task_scope_vars: HashSet<String>,
    gpu_fn_params: HashMap<String, Vec<(String, String)>>,
    vk_kernels: HashMap<String, crate::gpu_vk::VkKernelArtifact>,
    regions: HashMap<String, (String, String, String)>, // region_name -> (buf_ptr_reg, off_alloca, cap_reg)
    region_frees: Vec<Vec<String>>,
    drop_vars: Vec<Vec<(String, String, String, String)>>, // (var_name, alloca_ptr, drop_fn_ir, drop_flag_ptr)
    drop_flags: HashMap<String, String>,                  // var_name -> drop_flag_ptr (alloca i1)
    moved_vars: HashSet<String>,
    current_impl_type: Option<String>,
    current_module: Option<String>,
    module_filter: Option<Option<String>>,
    in_unchecked: bool,
    current_ret_type_expr: Option<TypeExpr>,
    current_ensures: Vec<Expr>,
    current_lbl: String,
    loop_stack: Vec<(String, String, usize)>,  // (cond_lbl, end_lbl, defer_depth)
    defer_stack: Vec<Vec<Stmt>>,
    uses_rt: bool,
    uses_vk: bool,
    pub(super) pkg_name: String,
    pub(super) pkg_version: String,
    pub(super) pkg_module: String,
    pub(super) pkg_target: String,
}

impl LlvmEmitter {
    pub(super) fn hoist_entry_allocas(fn_ir: &str) -> String {
        let Some(entry_pos) = fn_ir.find("entry:\n") else {
            return fn_ir.to_string();
        };
        let insert_at = entry_pos + "entry:\n".len();
        let (head, tail) = fn_ir.split_at(insert_at);
        let mut allocas = String::new();
        let mut rest = String::with_capacity(tail.len());
        for line in tail.split_inclusive('\n') {
            let trimmed = line.trim_start();
            let is_static_alloca = trimmed.starts_with('%')
                && trimmed.contains(" = alloca ")
                && !trimmed.contains(", i64 %")
                && !trimmed.contains(", i32 %");
            if is_static_alloca {
                allocas.push_str(line);
            } else {
                rest.push_str(line);
            }
        }
        if allocas.is_empty() {
            return fn_ir.to_string();
        }
        let mut out = String::with_capacity(fn_ir.len());
        out.push_str(head);
        out.push_str(&allocas);
        out.push_str(&rest);
        out
    }

    fn next_tmp(&mut self) -> String {
        let id = self.tmp_id;
        self.tmp_id += 1;
        format!("%t{id}")
    }

    fn next_lbl(&mut self, prefix: &str) -> String {
        let id = self.tmp_id;
        self.tmp_id += 1;
        format!("{prefix}_{id}")
    }

    fn self_llvm_ty(&self, name: &str) -> String {
        if self.enums.contains_key(name) {
            format!("%enum.{name}")
        } else if self.structs.contains_key(name) {
            format!("%struct.{name}")
        } else {
            self.llvm_ty(&TypeExpr::Named {
                name: name.to_string(),
                args: Vec::new(),
            })
        }
    }

    fn emit_lbl(&mut self, lbl: &str) {
        self.current_lbl = lbl.to_string();
        let _ = writeln!(self.out, "{lbl}:");
    }

    pub(super) fn emit_trap_if(&mut self, cond_reg: &str, trap_if_true: bool, prefix: &str) {
        if self.in_unchecked && prefix.ends_with("oob") {
            return;
        }
        let ok_lbl = self.next_lbl(&format!("{prefix}_ok"));
        let trap_lbl = self.next_lbl(&format!("{prefix}_trap"));
        if trap_if_true {
            let _ = writeln!(self.out, "  br i1 {cond_reg}, label %{trap_lbl}, label %{ok_lbl}");
        } else {
            let _ = writeln!(self.out, "  br i1 {cond_reg}, label %{ok_lbl}, label %{trap_lbl}");
        }
        self.emit_lbl(&trap_lbl);
        self.out.push_str("  call void @abort()\n  unreachable\n");
        self.emit_lbl(&ok_lbl);
    }

    pub(super) fn emit_pack_slice(&mut self, ptr_reg: &str, len_reg: &str) -> String {
        let s0 = self.next_tmp();
        let s1 = self.next_tmp();
        let _ = writeln!(
            self.out,
            "  {s0} = insertvalue {} undef, ptr {ptr_reg}, 0",
            constants::LLVM_SLICE
        );
        let _ = writeln!(
            self.out,
            "  {s1} = insertvalue {} {s0}, i64 {len_reg}, 1",
            constants::LLVM_SLICE
        );
        s1
    }

    pub(super) fn emit_slice_bounds_check(&mut self, slice_reg: &str, idx_i64: &str) {
        let slen = self.next_tmp();
        let _ = writeln!(
            self.out,
            "  {slen} = extractvalue {} {slice_reg}, 1",
            constants::LLVM_SLICE
        );
        let ok = self.next_tmp();
        let _ = writeln!(self.out, "  {ok} = icmp ult i64 {idx_i64}, {slen}");
        self.emit_trap_if(&ok, false, "sb");
    }

    pub(super) fn emit_slice_range_check(&mut self, slice_reg: &str, start_i64: &str, end_i64: &str) {
        let slen = self.next_tmp();
        let _ = writeln!(
            self.out,
            "  {slen} = extractvalue {} {slice_reg}, 1",
            constants::LLVM_SLICE
        );
        let c1 = self.next_tmp();
        let _ = writeln!(self.out, "  {c1} = icmp ule i64 {start_i64}, {end_i64}");
        let c2 = self.next_tmp();
        let _ = writeln!(self.out, "  {c2} = icmp ule i64 {end_i64}, {slen}");
        let ok = self.next_tmp();
        let _ = writeln!(self.out, "  {ok} = and i1 {c1}, {c2}");
        self.emit_trap_if(&ok, false, "sr");
    }

    fn add_global_str(&mut self, text: &str) -> (String, usize) {
        let id = self.str_id;
        self.str_id += 1;
        let mut esc = String::new();
        let mut byte_len = 1usize; // NUL
        for b in text.bytes() {
            byte_len += 1;
            if b.is_ascii_graphic() && b != b'"' && b != b'\\' {
                esc.push(b as char);
            } else {
                let _ = write!(esc, "\\{b:02X}");
            }
        }
        let name = format!("@.str.{id}");
        let _ = writeln!(
            self.globals,
            "{name} = private unnamed_addr constant [{byte_len} x i8] c\"{esc}\\00\", align 1"
        );
        (name, byte_len)
    }

    fn infer_slice_elem_expr(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Ident(n) => self.var_slice_elems.get(n).cloned(),
            Expr::Field { obj, name } => {
                let owner = match obj.as_ref() {
                    Expr::SelfVal => self.current_impl_type.clone(),
                    Expr::Ident(vn) => self.vars.get(vn).and_then(|(_, t)| t.strip_prefix("%struct.").map(|s| s.to_string())),
                    _ => None,
                }?;
                if let Some(te) = self.struct_field_type_exprs.get(&(owner, name.clone())) {
                    return self.slice_elem_llvm(te);
                }
                None
            }
            Expr::Index { obj, index } if matches!(index.as_ref(), Expr::Range { .. }) => {
                self.infer_slice_elem_expr(obj)
            }
            Expr::Try(inner) => self.infer_slice_elem_expr(inner),
            Expr::Call {
                callee,
                type_args,
                args,
            } => {
                if let Expr::Ident(fname) = callee.as_ref() {
                    if let Some(te) = self.fn_ret_type_exprs.get(fname) {
                        return self.slice_elem_llvm(te);
                    }
                } else if let Expr::Field { obj, name } = callee.as_ref() {
                    if name == "as_bytes" {
                        return Some("i8".to_string());
                    }
                    if name == "upload" {
                        if let Some(a) = args.first() {
                            return self.infer_slice_elem_expr(&a.value);
                        }
                    }
                    if name == "download" {
                        return self.infer_slice_elem_expr(obj);
                    }
                    if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
                        if matches!(gname.as_str(), "Slice" | "MutSlice" | "DeviceSlice") && name == "from_raw" {
                            let elem = gargs
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "i8".to_string());
                            return Some(elem);
                        }
                    }
                    if let Expr::Ident(rname) = obj.as_ref() {
                        if name == "alloc" && self.regions.contains_key(rname) {
                            let elem_ty = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "i8".to_string());
                            return Some(elem_ty);
                        }
                    }
                    let owner = match obj.as_ref() {
                        Expr::SelfVal => self.current_impl_type.clone(),
                        Expr::Ident(vn) => self.vars.get(vn).and_then(|(_, t)| {
                            t.strip_prefix("%struct.").map(|s| s.to_string())
                        }),
                        _ => None,
                    };
                    if let Some(owner) = owner {
                        if let Some(info) = self.impl_methods.get(&(owner, name.clone())) {
                            if let Some(te) = &info.ret_type_expr {
                                return self.slice_elem_llvm(te);
                            }
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn slice_elem_llvm(&self, ty: &TypeExpr) -> Option<String> {
        if let TypeExpr::Named { name, args } = ty {
            if matches!(name.as_str(), "Slice" | "MutSlice" | "DeviceSlice") {
                let elem = args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.llvm_ty(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "i8".to_string());
                return Some(elem);
            }
        }
        None
    }

    fn llvm_alignof(&self, ty: &str) -> i64 {
        let t = ty.trim();
        match t {
            "i1" | "i8" => 1,
            "i16" | "half" | "bfloat" => 2,
            "i32" | "float" => 4,
            "i64" | "double" | "ptr" => 8,
            "i128" => 16,
            _ if t.starts_with('<') && t.ends_with('>') => {
                if let Some((_, elem)) = t[1..t.len() - 1].split_once(" x ") {
                    let lanes: i64 = t[1..t.len() - 1]
                        .split_once(" x ")
                        .and_then(|(n, _)| n.trim().parse().ok())
                        .unwrap_or(4);
                    (lanes * self.llvm_sizeof(elem.trim())).min(64).max(4)
                } else {
                    16
                }
            }
            _ if t.starts_with('[') && t.ends_with(']') => {
                if let Some((_, elem)) = t[1..t.len() - 1].split_once(" x ") {
                    self.llvm_alignof(elem.trim())
                } else {
                    8
                }
            }
            _ if t.starts_with('{') && t.ends_with('}') => {
                split_llvm_tuple_types(t)
                    .iter()
                    .map(|f| self.llvm_alignof(f))
                    .max()
                    .unwrap_or(1)
            }
            _ if t.starts_with("%struct.") => {
                let sname = &t["%struct.".len()..];
                self.structs
                    .get(sname)
                    .map(|fs| {
                        fs.iter()
                            .map(|(_, ft)| self.llvm_alignof(ft))
                            .max()
                            .unwrap_or(1)
                    })
                    .unwrap_or(8)
            }
            _ if t.starts_with("%enum.") => 8,
            _ => 8,
        }
    }

    fn llvm_sizeof(&self, ty: &str) -> i64 {
        let t = ty.trim();
        match t {
            "void" => 0,
            "i8" | "i1" => 1,
            "i16" | "half" | "bfloat" => 2,
            "i32" | "float" => 4,
            "i64" | "double" | "ptr" => 8,
            "i128" => 16,
            _ if t.starts_with('<') && t.ends_with('>') => {
                if let Some((n_str, elem)) = t[1..t.len() - 1].split_once(" x ") {
                    let lanes: i64 = n_str.trim().parse().unwrap_or(4);
                    lanes * self.llvm_sizeof(elem.trim())
                } else {
                    16
                }
            }
            _ if t.starts_with('[') && t.ends_with(']') => {
                if let Some((n_str, elem)) = t[1..t.len() - 1].split_once(" x ") {
                    let count: i64 = n_str.trim().parse().unwrap_or(1);
                    let esz = self.llvm_sizeof(elem.trim());
                    let ealign = self.llvm_alignof(elem.trim()).max(1);
                    let stride = (esz + ealign - 1) & !(ealign - 1);
                    count * stride
                } else {
                    8
                }
            }
            _ if t.starts_with('{') && t.ends_with('}') => {
                let fields = split_llvm_tuple_types(t);
                let mut off = 0i64;
                let mut max_align = 1i64;
                for f in &fields {
                    let a = self.llvm_alignof(f).max(1);
                    let s = self.llvm_sizeof(f);
                    max_align = max_align.max(a);
                    off = (off + a - 1) & !(a - 1);
                    off += s;
                }
                (off + max_align - 1) & !(max_align - 1)
            }
            _ if t.starts_with("%struct.") => {
                let sname = &t["%struct.".len()..];
                if let Some(fs) = self.structs.get(sname) {
                    let mut off = 0i64;
                    let mut max_align = 1i64;
                    for (_, ft) in fs {
                        let a = self.llvm_alignof(ft).max(1);
                        let s = self.llvm_sizeof(ft);
                        max_align = max_align.max(a);
                        off = (off + a - 1) & !(a - 1);
                        off += s;
                    }
                    ((off + max_align - 1) & !(max_align - 1)).max(1)
                } else {
                    8
                }
            }
            _ if t.starts_with("%enum.") => {
                let ename = &t["%enum.".len()..];
                if let Some(vs) = self.enums.get(ename) {
                    let mut max_pay = 0i64;
                    let mut max_align = 8i64;
                    for v in vs {
                        let mut off = 0i64;
                        for pt in &v.payload_tys {
                            let a = self.llvm_alignof(pt).max(1);
                            max_align = max_align.max(a);
                            off = (off + a - 1) & !(a - 1);
                            off += self.llvm_sizeof(pt);
                        }
                        if off > max_pay {
                            max_pay = off;
                        }
                    }
                    if max_pay == 0 {
                        4
                    } else {
                        let storage = Self::payload_storage_ty(max_pay as usize, max_align);
                        self.llvm_sizeof(&format!("{{ i32, {storage} }}"))
                    }
                } else {
                    16
                }
            }
            _ => 8,
        }
    }

    fn zero_val_for(ty: &str) -> &'static str {
        let t = ty.trim();
        if t == "ptr" {
            "null"
        } else if t == "float" || t == "double" || t == "half" {
            "0.0"
        } else if t.starts_with('{')
            || t.starts_with('<')
            || t.starts_with('[')
            || t.starts_with("%struct.")
            || t.starts_with("%enum.")
        {
            "zeroinitializer"
        } else {
            "0"
        }
    }

    fn is_unsigned_ty(ty: &TypeExpr) -> bool {
        matches!(
            ty,
            TypeExpr::Named { name, .. }
                if matches!(name.as_str(), "u8" | "u16" | "u32" | "u64" | "usize")
        )
    }

    fn infer_ptr_elem(&self, obj: &Expr) -> String {
        match obj {
            Expr::Ident(n) => self.var_ptr_elems.get(n).cloned().unwrap_or_else(|| "i8".to_string()),
            Expr::Field { obj: fobj, name: fname } => {
                let owner = match fobj.as_ref() {
                    Expr::SelfVal => self.current_impl_type.clone(),
                    Expr::Ident(vn) => self.vars.get(vn).and_then(|(_, t)| t.strip_prefix("%struct.").map(|s| s.to_string())),
                    _ => None,
                };
                owner
                    .and_then(|o| self.struct_field_type_exprs.get(&(o, fname.clone())))
                    .and_then(|te| match te {
                        TypeExpr::RawPtr { inner, .. } => Some(self.llvm_ty(inner)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "i8".to_string())
            }
            _ => "i8".to_string(),
        }
    }

    fn expr_is_unsigned(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Int(raw) => {
                raw.ends_with("_u8")
                    || raw.ends_with("_u16")
                    || raw.ends_with("_u32")
                    || raw.ends_with("_u64")
                    || raw.ends_with("_usize")
            }
            Expr::Try(inner) => self.expr_is_unsigned(inner),
            Expr::Ident(n) => self.unsigned_vars.contains(n),
            Expr::Field { obj, name } => {
                let owner = match obj.as_ref() {
                    Expr::SelfVal => self.current_impl_type.clone(),
                    Expr::Ident(vn) => self.vars.get(vn).and_then(|(_, t)| t.strip_prefix("%struct.").map(|s| s.to_string())),
                    _ => None,
                };
                owner
                    .and_then(|o| self.struct_field_type_exprs.get(&(o, name.clone())))
                    .is_some_and(Self::is_unsigned_ty)
            }
            Expr::Cast { ty, .. } => Self::is_unsigned_ty(ty),
            Expr::Call { callee, type_args, .. } => match callee.as_ref() {
                Expr::Ident(fn_n) if fn_n == "try_cast" => {
                    matches!(type_args.first(), Some(TypeArg::Type(ty)) if Self::is_unsigned_ty(ty))
                }
                Expr::Ident(fn_n) => self.unsigned_fns.contains(fn_n),
                Expr::Field { obj, name }
                    if matches!(
                        name.as_str(),
                        "saturating_add"
                            | "saturating_sub"
                            | "saturating_mul"
                            | "wrapping_add"
                            | "wrapping_sub"
                            | "wrapping_mul"
                    ) =>
                {
                    self.expr_is_unsigned(obj)
                }
                _ => false,
            },
            Expr::Binary { op, left, right } => {
                if matches!(op.as_str(), "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or") {
                    false
                } else {
                    self.expr_is_unsigned(left) || self.expr_is_unsigned(right)
                }
            }
            _ => false,
        }
    }

    fn payload_storage_ty(max_bytes: usize, max_align: i64) -> String {
        if max_align >= 32 {
            let units = max_bytes.div_ceil(32).max(1);
            format!("[{units} x <4 x i64>]")
        } else if max_align >= 16 {
            let units = max_bytes.div_ceil(16).max(1);
            format!("[{units} x i128]")
        } else {
            let words = max_bytes.div_ceil(8).max(1);
            format!("[{words} x i64]")
        }
    }

    fn llvm_ty(&self, ty: &TypeExpr) -> String {
        self.llvm_ty_depth(ty, 0)
    }

    fn llvm_ty_depth(&self, ty: &TypeExpr, depth: usize) -> String {
        if depth > 32 {
            return "i64".to_string();
        }
        match ty {
            TypeExpr::Unit | TypeExpr::Never => "void".to_string(),
            TypeExpr::SelfType => self
                .current_impl_type
                .as_ref()
                .map(|n| self.self_llvm_ty(n))
                .unwrap_or_else(|| "i64".to_string()),
            TypeExpr::Named { name, args } => match name.as_str() {
                "i8" | "u8" => "i8".to_string(),
                "i16" | "u16" => "i16".to_string(),
                "i32" | "u32" | "char" => "i32".to_string(),
                "i64" | "u64" | "isize" | "usize" => "i64".to_string(),
                "i128" | "u128" => "i128".to_string(),
                "bool" => "i1".to_string(),
                "f16" => "half".to_string(),
                "bf16" => "bfloat".to_string(),
                "f32" => "float".to_string(),
                "f64" => "double".to_string(),
                "str" => "ptr".to_string(),
                "Slice" | "MutSlice" | "DeviceSlice" => "{ ptr, i64 }".to_string(),
                "Simd" => {
                    let lanes = ty_int_arg(args, 0).unwrap_or(4);
                    let elem = args
                        .get(1)
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.llvm_ty_depth(t, depth + 1)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "float".to_string());
                    format!("<{lanes} x {elem}>")
                }
                "TcpListener" | "TcpStream" => "i32".to_string(),
                "File" | "Channel" => "ptr".to_string(),
                "GpuDevice" => "i64".to_string(),
                "Option" => {
                    let inner_lt = args
                        .first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.llvm_ty_depth(t, depth + 1)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "i64".to_string());
                    let inner_sz = self.llvm_sizeof(&inner_lt);
                    let inner_align = self.llvm_alignof(&inner_lt);
                    if inner_sz <= 8 && inner_align <= 8 {
                        "%enum.Option".to_string()
                    } else {
                        let storage = Self::payload_storage_ty(inner_sz as usize, inner_align);
                        format!("{{ i32, {storage} }}")
                    }
                }
                other if self.type_aliases.contains_key(other) => {
                    let aliased = self.type_aliases.get(other).unwrap().clone();
                    self.llvm_ty_depth(&aliased, depth + 1)
                }
                other if self.structs.contains_key(other) => format!("%struct.{other}"),
                other if self.enums.contains_key(other) => format!("%enum.{other}"),
                _ => "i64".to_string(),
            },
            TypeExpr::ErrorUnion { ok, err } => {
                let ok_lt = self.llvm_ty_depth(ok, depth + 1);
                let err_lt = self.llvm_ty_depth(err, depth + 1);
                let ok_sz = self.llvm_sizeof(&ok_lt) as usize;
                let err_sz = self.llvm_sizeof(&err_lt) as usize;
                let max_align = self.llvm_alignof(&ok_lt).max(self.llvm_alignof(&err_lt)).max(8);
                let storage = Self::payload_storage_ty(ok_sz.max(err_sz), max_align);
                format!("{{ i1, {storage} }}")
            }
            TypeExpr::Tuple(ts) => {
                let parts: Vec<String> = ts.iter().map(|t| self.llvm_ty_depth(t, depth + 1)).collect();
                format!("{{ {} }}", parts.join(", "))
            }
            TypeExpr::RawPtr { .. } | TypeExpr::View { .. } => "ptr".to_string(),
            TypeExpr::Fn { .. } => "{ ptr, ptr }".to_string(),
            TypeExpr::Array { elem, len } => {
                let n = self.eval_ctfe_int(len).unwrap_or(1).max(0);
                let et = self.llvm_ty_depth(elem, depth + 1);
                format!("[{n} x {et}]")
            }
        }
    }

    fn eval_ctfe_int(&self, expr: &Expr) -> Option<i64> {
        let env = zev_syntax::ctfe::CtfeEnv {
            const_fns: self.ctfe_fns.iter().map(|(k, v)| (k.clone(), v)).collect(),
            consts: self.ctfe_consts.clone(),
        };
        env.eval_int(expr)
    }

    fn emit_program(&mut self, prog: &Program) -> Result<(), String> {
        let ctfe = zev_syntax::ctfe::CtfeEnv::from_program(prog);
        self.ctfe_consts = ctfe.consts.clone();
        self.ctfe_fns = ctfe
            .const_fns
            .iter()
            .map(|(k, v)| (k.clone(), (*v).clone()))
            .collect();
        for item in &prog.items {
            if let Item::Const { name, ty, value, .. } = item {
                if let Some(val) = ctfe.eval(value) {
                    let pair = match val {
                        zev_syntax::ctfe::CtfeVal::Int(n) => {
                            let lt = ty
                                .as_ref()
                                .map(|t| self.llvm_ty(t))
                                .unwrap_or_else(|| "i64".to_string());
                            (n.to_string(), lt)
                        }
                        zev_syntax::ctfe::CtfeVal::Bool(b) => (
                            if b { "1" } else { "0" }.to_string(),
                            "i1".to_string(),
                        ),
                        zev_syntax::ctfe::CtfeVal::Str(s) => {
                            let (g, _) = self.add_global_str(&s);
                            (g, "ptr".to_string())
                        }
                    };
                    self.constants.insert(name.clone(), pair);
                }
            }
        }
        for u in &prog.uses {
            if let Some(last) = u.path.last() {
                self.imported_modules.insert(last.clone());
            }
        }
        for item in &prog.items {
            match item {
                Item::TypeAlias { name, ty, .. } => {
                    self.type_aliases.insert(name.clone(), ty.clone());
                }
                Item::Struct(s) => {
                    self.structs.entry(s.name.clone()).or_default();
                }
                Item::Enum(e) => {
                    self.enums.entry(e.name.clone()).or_default();
                }
                _ => {}
            }
        }
        for item in &prog.items {
            if let Item::Struct(s) = item {
                let mut fields = Vec::with_capacity(s.fields.len());
                let mut field_tys = Vec::with_capacity(s.fields.len());
                for f in &s.fields {
                    let ft = self.llvm_ty(&f.ty);
                    field_tys.push(ft.clone());
                    fields.push((f.name.clone(), ft));
                    self.struct_field_type_exprs
                        .insert((s.name.clone(), f.name.clone()), f.ty.clone());
                }
                let _ = writeln!(
                    self.globals,
                    "%struct.{} = type {{ {} }}",
                    s.name,
                    field_tys.join(", ")
                );
                self.structs.insert(s.name.clone(), fields);
            } else if let Item::Enum(e) = item {
                let mut variants = Vec::with_capacity(e.variants.len());
                let mut max_bytes = 0usize;
                let mut max_align = 8i64;
                for (tag, v) in e.variants.iter().enumerate() {
                    let payload_tys: Vec<String> =
                        v.payload.iter().map(|(_, t)| self.llvm_ty(t)).collect();
                    let mut off = 0i64;
                    for pt in &payload_tys {
                        let a = self.llvm_alignof(pt).max(1);
                        max_align = max_align.max(a);
                        off = (off + a - 1) & !(a - 1);
                        off += self.llvm_sizeof(pt);
                    }
                    let bytes = off as usize;
                    if bytes > max_bytes {
                        max_bytes = bytes;
                    }
                    variants.push(LlvmVariantInfo {
                        name: v.name.clone(),
                        tag,
                        payload_tys,
                    });
                }
                if max_bytes == 0 {
                    let _ = writeln!(self.globals, "%enum.{} = type {{ i32 }}", e.name);
                } else {
                    let storage = Self::payload_storage_ty(max_bytes, max_align);
                    let _ = writeln!(
                        self.globals,
                        "%enum.{} = type {{ i32, {storage} }}",
                        e.name
                    );
                }
                self.enums.insert(e.name.clone(), variants);
            }
        }
        self.ensure_option_enum();
        for item in &prog.items {
            if let Item::Fn(f) = item {
                let ir_name = Self::ir_fn_name(f);
                let ret = if f.name == "main" && f.ret_type.is_none() {
                    "i32".to_string()
                } else {
                    f.ret_type
                        .as_ref()
                        .map(|t| self.llvm_ty(t))
                        .unwrap_or_else(|| "void".to_string())
                };
                if let Some(rt) = &f.ret_type {
                    self.fn_ret_type_exprs.insert(ir_name.clone(), rt.clone());
                    self.fn_ret_type_exprs
                        .entry(f.name.clone())
                        .or_insert_with(|| rt.clone());
                }
                let mflags: Vec<bool> = f.params.iter().map(|p| p.intent == Intent::Mut).collect();
                let ptys: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| {
                        if p.intent == Intent::Mut {
                            "ptr".to_string()
                        } else {
                            p.ty.as_ref()
                                .map(|t| self.llvm_ty(t))
                                .unwrap_or_else(|| "i64".to_string())
                        }
                    })
                    .collect();
                self.fn_mut_params.insert(ir_name.clone(), mflags.clone());
                self.fn_mut_params
                    .entry(f.name.clone())
                    .or_insert(mflags);
                self.fn_param_types.insert(ir_name.clone(), ptys.clone());
                self.fn_param_types
                    .entry(f.name.clone())
                    .or_insert(ptys);
                self.fn_sigs.insert(ir_name.clone(), ret.clone());
                self.fn_sigs.entry(f.name.clone()).or_insert(ret);
                if f.module_name.is_none() {
                    self.bare_fn_targets.insert(f.name.clone(), ir_name.clone());
                } else {
                    self.bare_fn_targets
                        .entry(f.name.clone())
                        .or_insert_with(|| ir_name.clone());
                }
                if f.is_pub && f.name != "main" {
                    self.pub_fns.insert(ir_name);
                }
                if f.attrs.iter().any(|a| a.name == "gpu") {
                    if let Some(vk) = crate::gpu_vk::compile_gpu_kernel_to_spirv(f) {
                        let words: Vec<String> =
                            vk.spirv_words.iter().map(|w| format!("i32 {}", *w as i32)).collect();
                        let _ = writeln!(
                            self.globals,
                            "@__zev_spv_{} = internal constant [{} x i32] [ {} ]",
                            f.name,
                            vk.spirv_words.len(),
                            words.join(", ")
                        );
                        self.vk_kernels.insert(f.name.clone(), vk);
                    }
                }
            } else if let Item::ExternBlock { fns, .. } = item {
                for f in fns {
                    let ret = f
                        .ret_type
                        .as_ref()
                        .map(|t| self.llvm_ty(t))
                        .unwrap_or_else(|| "void".to_string());
                    self.fn_sigs.insert(f.name.clone(), ret.clone());
                    let params: Vec<String> = f
                        .params
                        .iter()
                        .map(|p| p.ty.as_ref().map(|t| self.llvm_ty(t)).unwrap_or_else(|| "i64".to_string()))
                        .collect();
                    self.fn_param_types.insert(f.name.clone(), params.clone());
                    if self.declared_externs.insert(f.name.clone()) {
                        let _ = writeln!(self.out, "declare {ret} @{}({})", f.name, params.join(", "));
                    }
                }
            } else if let Item::Impl(im) = item {
                if let TypeExpr::Named { name: target_name, .. } = &im.target {
                    for m in &im.methods {
                        let ir_name = format!("{target_name}_{}", m.name);
                        let has_self = m.params.first().is_some_and(|p| p.name == "self");
                        let mut_self = m
                            .params
                            .first()
                            .is_some_and(|p| p.name == "self" && p.intent == Intent::Mut);
                        let ret_ty = m
                            .ret_type
                            .as_ref()
                            .map(|t| match t {
                                TypeExpr::SelfType => self.self_llvm_ty(target_name),
                                other => self.llvm_ty(other),
                            })
                            .unwrap_or_else(|| "void".to_string());
                        let non_self_params = if has_self { &m.params[1..] } else { &m.params[..] };
                        let mflags: Vec<bool> = non_self_params
                            .iter()
                            .map(|p| p.intent == Intent::Mut)
                            .collect();
                        let ptys: Vec<String> = non_self_params
                            .iter()
                            .map(|p| {
                                if p.intent == Intent::Mut {
                                    "ptr".to_string()
                                } else {
                                    p.ty.as_ref()
                                        .map(|t| match t {
                                            TypeExpr::SelfType => self.self_llvm_ty(target_name),
                                            other => self.llvm_ty(other),
                                        })
                                        .unwrap_or_else(|| "i64".to_string())
                                }
                            })
                            .collect();
                        self.fn_mut_params.insert(ir_name.clone(), mflags);
                        self.fn_param_types.insert(ir_name.clone(), ptys);
                        self.impl_methods.insert(
                            (target_name.clone(), m.name.clone()),
                            LlvmImplInfo {
                                ir_name,
                                has_self,
                                mut_self,
                                ret_ty,
                                ret_type_expr: m.ret_type.clone(),
                            },
                        );
                    }
                }
            }
        }

        let filter_owned = self.module_filter.clone();
        for item in &prog.items {
            if let Item::Fn(f) = item {
                let ir_name = Self::ir_fn_name(f);
                let should_emit = match &filter_owned {
                    None => true,
                    Some(target_mod) => f.module_name.as_deref() == target_mod.as_deref(),
                };
                if should_emit {
                    self.current_module = f.module_name.clone();
                    self.emit_fn(f, Some(&ir_name))?;
                    self.current_module = None;
                } else if f.body.is_some() {
                    self.emit_fn_declare(f, &ir_name, None);
                }
            } else if let Item::Impl(im) = item {
                if let TypeExpr::Named { name: target_name, .. } = &im.target {
                    let should_emit = match &filter_owned {
                        None => true,
                        Some(target_mod) => target_mod.is_none(),
                    };
                    if should_emit {
                        self.current_impl_type = Some(target_name.clone());
                        for m in &im.methods {
                            let ir_name = format!("{target_name}_{}", m.name);
                            self.emit_fn(m, Some(&ir_name))?;
                        }
                        self.current_impl_type = None;
                    } else {
                        for m in &im.methods {
                            if m.body.is_some() {
                                let ir_name = format!("{target_name}_{}", m.name);
                                self.emit_fn_declare(m, &ir_name, Some(target_name));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn emit_fn_declare(&mut self, f: &FnDecl, ir_name: &str, impl_target: Option<&str>) {
        if !self.declared_externs.insert(ir_name.to_string()) {
            return;
        }
        let ret = if f.name == "main" && f.ret_type.is_none() {
            "i32".to_string()
        } else {
            f.ret_type
                .as_ref()
                .map(|t| match t {
                    TypeExpr::SelfType => impl_target
                        .map(|tn| self.self_llvm_ty(tn))
                        .unwrap_or_else(|| "i64".to_string()),
                    other => self.llvm_ty(other),
                })
                .unwrap_or_else(|| "void".to_string())
        };
        let mut pts = Vec::new();
        for p in &f.params {
            let pty = if p.intent == Intent::Mut {
                "ptr".to_string()
            } else if p.name == "self" {
                impl_target
                    .map(|tn| self.self_llvm_ty(tn))
                    .unwrap_or_else(|| "i64".to_string())
            } else {
                p.ty
                    .as_ref()
                    .map(|t| self.llvm_ty(t))
                    .unwrap_or_else(|| "i64".to_string())
            };
            pts.push(pty);
        }
        let _ = writeln!(self.out, "declare {ret} @{ir_name}({})", pts.join(", "));
    }

    fn ir_fn_name(f: &FnDecl) -> String {
        if f.attrs.iter().any(|a| a.name == "c_export") {
            f.name.clone()
        } else if let Some(m) = &f.module_name {
            format!("__zev_mod_{m}__{}", f.name)
        } else {
            f.name.clone()
        }
    }

    fn emit_fn(&mut self, f: &FnDecl, override_name: Option<&str>) -> Result<(), String> {
        let Some(body) = &f.body else { return Ok(()) };
        let prev_unchecked = self.in_unchecked;
        self.in_unchecked = f.attrs.iter().any(|a| a.name == "unchecked");
        self.vars.clear();
        self.var_type_exprs.clear();
        self.var_slice_elems.clear();
        self.var_ptr_elems.clear();
        self.fn_var_sigs.clear();
        self.defer_stack.clear();
        self.region_frees.clear();
        self.drop_vars.clear();
        self.drop_flags.clear();
        self.moved_vars.clear();
        self.unsigned_vars.clear();
        self.mut_vars.clear();
        self.mut_var_types.clear();
        self.tmp_id = 0;
        self.current_lbl = "entry".to_string();
        self.current_ret_type_expr = f.ret_type.clone();
        self.current_ensures = f
            .contracts
            .iter()
            .filter(|c| c.is_ensures)
            .map(|c| c.expr.clone())
            .collect();

        let raw_name = override_name.unwrap_or(&f.name);
        let is_err_main = raw_name == "main"
            && matches!(f.ret_type, Some(TypeExpr::ErrorUnion { .. }));
        let ir_name = if is_err_main {
            "__zev_user_main"
        } else {
            raw_name
        };
        let is_main = ir_name == "main" && f.ret_type.is_none();
        let ret_ty = if is_main {
            "i32".to_string()
        } else {
            f.ret_type
                .as_ref()
                .map(|t| match t {
                    TypeExpr::SelfType => self
                        .current_impl_type
                        .as_ref()
                        .map(|n| self.self_llvm_ty(n))
                        .unwrap_or_else(|| "i64".to_string()),
                    other => self.llvm_ty(other),
                })
                .unwrap_or_else(|| "void".to_string())
        };

        let is_gpu = f.attrs.iter().any(|a| a.name == "gpu");
        let is_device_kernel = is_gpu;
        let mut sig_params = Vec::new();
        if is_device_kernel {
            sig_params.push("i64 %arg___zev_gid".to_string());
        }
        let mut gpu_ptys = Vec::new();
        for p in &f.params {
            let ty = if p.name == "self" {
                if p.intent == Intent::Mut {
                    "ptr".to_string()
                } else {
                    self.current_impl_type
                        .as_ref()
                        .map(|n| self.self_llvm_ty(n))
                        .unwrap_or_else(|| "i64".to_string())
                }
            } else if p.intent == Intent::Mut {
                "ptr".to_string()
            } else {
                p.ty.as_ref()
                    .map(|t| self.llvm_ty(t))
                    .unwrap_or_else(|| "i64".to_string())
            };
            gpu_ptys.push((ty.clone(), p.name.clone()));
            let sig_ty = if self.c_abi_exports && f.is_pub && !is_main && ty.starts_with("%struct.") {
                if let Some(sname) = ty.strip_prefix("%struct.") {
                    if self.structs.get(sname).is_some_and(|fs| fs.len() == 2 && fs.iter().all(|(_, ft)| ft == "i32")) {
                        "i64".to_string()
                    } else {
                        ty.clone()
                    }
                } else {
                    ty.clone()
                }
            } else {
                ty.clone()
            };
            sig_params.push(format!("{sig_ty} %arg_{}", p.name));
        }
        if is_device_kernel {
            self.gpu_fn_params.insert(ir_name.to_string(), gpu_ptys);
        }

        let fn_body_start = self.out.len();
        let (dbg_attr, dbg_loc) = if self.debug_info {
            let sp_id = self.debug_next_id;
            let loc_id = sp_id + 1;
            self.debug_next_id += 2;
            let line = f.span.line.max(1);
            let _ = writeln!(
                self.debug_meta,
                "!{sp_id} = distinct !DISubprogram(name: \"{ir_name}\", scope: !1, file: !1, line: {line}, type: !2, scopeLine: {line}, spFlags: DISPFlagDefinition, unit: !0)"
            );
            let _ = writeln!(
                self.debug_meta,
                "!{loc_id} = !DILocation(line: {line}, column: 1, scope: !{sp_id})"
            );
            (format!(" !dbg !{sp_id}"), Some(loc_id))
        } else {
            (String::new(), None)
        };

        if is_main && f.params.is_empty() {
            let _ = writeln!(
                self.out,
                "define i32 @main(i32 %__argc, ptr %__argv){dbg_attr} {{\nentry:\n  store i32 %__argc, ptr @__zev_argc\n  store ptr %__argv, ptr @__zev_argv"
            );
        } else {
            let inline_attr = if !self.debug_info && !is_main {
                if body.stmts.len() <= 2 {
                    " alwaysinline"
                } else if body.stmts.len() <= 5 {
                    " inlinehint"
                } else {
                    ""
                }
            } else {
                ""
            };
            let _ = writeln!(
                self.out,
                "define {ret_ty} @{ir_name}({}){inline_attr}{dbg_attr} {{\nentry:",
                sig_params.join(", ")
            );
        }

        for p in &f.params {
            if p.intent == Intent::Mut {
                self.mut_vars.insert(p.name.clone());
            }
            let ty = if p.name == "self" {
                if p.intent == Intent::Mut {
                    "ptr".to_string()
                } else {
                    self.current_impl_type
                        .as_ref()
                        .map(|n| self.self_llvm_ty(n))
                        .unwrap_or_else(|| "i64".to_string())
                }
            } else if p.intent == Intent::Mut {
                "ptr".to_string()
            } else {
                p.ty.as_ref()
                    .map(|t| self.llvm_ty(t))
                    .unwrap_or_else(|| "i64".to_string())
            };
            let ptr = self.next_tmp();
            let _ = writeln!(self.out, "  {ptr} = alloca {ty}");
            if self.c_abi_exports && f.is_pub && !is_main && ty.starts_with("%struct.") && self.structs.get(ty.strip_prefix("%struct.").unwrap_or("")).is_some_and(|fs| fs.len() == 2 && fs.iter().all(|(_, ft)| ft == "i32")) {
                let x = self.next_tmp();
                let _ = writeln!(self.out, "  {x} = trunc i64 %arg_{} to i32", p.name);
                let sh = self.next_tmp();
                let _ = writeln!(self.out, "  {sh} = lshr i64 %arg_{}, 32", p.name);
                let y = self.next_tmp();
                let _ = writeln!(self.out, "  {y} = trunc i64 {sh} to i32");
                let s0 = self.next_tmp();
                let _ = writeln!(self.out, "  {s0} = insertvalue {ty} undef, i32 {x}, 0");
                let s1 = self.next_tmp();
                let _ = writeln!(self.out, "  {s1} = insertvalue {ty} {s0}, i32 {y}, 1");
                let _ = writeln!(self.out, "  store {ty} {s1}, ptr {ptr}");
            } else {
                let _ = writeln!(self.out, "  store {ty} %arg_{}, ptr {ptr}", p.name);
            }
            self.vars.insert(p.name.clone(), (ptr, ty));
            if let Some(pty) = &p.ty {
                self.var_type_exprs.insert(p.name.clone(), pty.clone());
                if p.intent == Intent::Mut {
                    self.mut_var_types.insert(p.name.clone(), self.llvm_ty(pty));
                }
                if Self::is_unsigned_ty(pty) {
                    self.unsigned_vars.insert(p.name.clone());
                }
                if let Some(elem) = self.slice_elem_llvm(pty) {
                    self.var_slice_elems.insert(p.name.clone(), elem);
                }
                if let TypeExpr::Fn { params: fp, ret: fr } = pty {
                    let ptys: Vec<String> = fp.iter().map(|t| self.llvm_ty(t)).collect();
                    let rty = self.llvm_ty(fr);
                    self.fn_var_sigs.insert(p.name.clone(), (ptys, rty));
                }
            }
        }

        for c in &f.contracts {
            if !c.is_ensures {
                self.uses_rt = true;
                let (cr, ct) = self.emit_expr(&c.expr)?;
                let cbool = self.coerce(&cr, &ct, "i1");
                let ok_lbl = self.next_lbl("req_ok");
                let fail_lbl = self.next_lbl("req_fail");
                let _ = writeln!(self.out, "  br i1 {cbool}, label %{ok_lbl}, label %{fail_lbl}");
                self.emit_lbl(&fail_lbl);
                let (gmsg, _) = self.add_global_str("requires");
                let _ = writeln!(self.out, "  call void @zev_contract_fail(ptr {gmsg})");
                self.out.push_str("  unreachable\n");
                self.emit_lbl(&ok_lbl);
            }
        }

        let terminated = self.emit_block(body, &ret_ty)?;
        if !terminated {
            if is_main {
                self.out.push_str("  ret i32 0\n");
            } else if ret_ty == "void" {
                self.out.push_str("  ret void\n");
            } else {
                let z = Self::zero_val_for(&ret_ty);
                let _ = writeln!(self.out, "  ret {ret_ty} {z}");
            }
        }
        self.out.push_str("}\n\n");
        let mut fn_ir = Self::hoist_entry_allocas(&self.out.split_off(fn_body_start));
        if let Some(loc_id) = dbg_loc {
            let mut with_dbg = String::with_capacity(fn_ir.len());
            for line in fn_ir.split_inclusive('\n') {
                let trimmed = line.trim_end_matches('\n');
                if (trimmed.starts_with("  call ") || trimmed.contains(" = call "))
                    && !trimmed.contains("!dbg !")
                {
                    let _ = writeln!(with_dbg, "{trimmed}, !dbg !{loc_id}");
                } else {
                    with_dbg.push_str(line);
                }
            }
            fn_ir = with_dbg;
        }
        self.out.push_str(&fn_ir);
        if is_err_main {
            let (main_dbg_attr, call_dbg) = if self.debug_info {
                let msp = self.debug_next_id;
                let mloc = msp + 1;
                self.debug_next_id += 2;
                let line = f.span.line.max(1);
                let _ = writeln!(
                    self.debug_meta,
                    "!{msp} = distinct !DISubprogram(name: \"main\", scope: !1, file: !1, line: {line}, type: !2, scopeLine: {line}, spFlags: DISPFlagDefinition, unit: !0)"
                );
                let _ = writeln!(
                    self.debug_meta,
                    "!{mloc} = !DILocation(line: {line}, column: 1, scope: !{msp})"
                );
                (format!(" !dbg !{msp}"), format!(", !dbg !{mloc}"))
            } else {
                (String::new(), String::new())
            };
            let _ = writeln!(
                self.out,
                "define i32 @main(i32 %__argc, ptr %__argv){main_dbg_attr} {{\nentry:\n  store i32 %__argc, ptr @__zev_argc\n  store ptr %__argv, ptr @__zev_argv\n  %res = call {ret_ty} @__zev_user_main(){call_dbg}\n  %tag = extractvalue {ret_ty} %res, 0\n  %code = zext i1 %tag to i32\n  ret i32 %code\n}}\n"
            );
        }
        self.in_unchecked = prev_unchecked;
        Ok(())
    }


    fn coerce(&mut self, reg: &str, from: &str, to: &str) -> String {
        self.coerce_signedness(reg, from, to, false)
    }

    fn coerce_signedness(&mut self, reg: &str, from: &str, to: &str, is_unsigned: bool) -> String {
        if from == to || to == "void" {
            return reg.to_string();
        }
        if from.starts_with('[') && from.ends_with(']') && to.starts_with('[') && to.ends_with(']') {
            if let (Some((fn_s, fe)), Some((tn_s, te))) = (
                from[1..from.len() - 1].split_once(" x "),
                to[1..to.len() - 1].split_once(" x "),
            ) {
                if fn_s.trim() == tn_s.trim() {
                    let count: usize = fn_s.trim().parse().unwrap_or(0);
                    let mut cur = "undef".to_string();
                    for idx in 0..count {
                        let ex = self.next_tmp();
                        let _ = writeln!(self.out, "  {ex} = extractvalue {from} {reg}, {idx}");
                        let ce = self.coerce_signedness(&ex, fe.trim(), te.trim(), is_unsigned);
                        let ins = self.next_tmp();
                        let _ = writeln!(self.out, "  {ins} = insertvalue {to} {cur}, {} {ce}, {idx}", te.trim());
                        cur = ins;
                    }
                    return cur;
                }
            }
        }
        if (from.starts_with("%enum.Option") || from.starts_with("{ i32, ["))
            && (to.starts_with("%enum.Option") || to.starts_with("{ i32, ["))
        {
            let tmp_f = self.next_tmp();
            let tmp_t = self.next_tmp();
            let _ = writeln!(self.out, "  {tmp_f} = alloca {from}");
            let _ = writeln!(self.out, "  store {from} {reg}, ptr {tmp_f}");
            let _ = writeln!(self.out, "  {tmp_t} = alloca {to}");
            let _ = writeln!(self.out, "  store {to} zeroinitializer, ptr {tmp_t}");
            let copy_sz = self.llvm_sizeof(from).min(self.llvm_sizeof(to));
            let _ = writeln!(
                self.out,
                "  call void @llvm.memcpy.p0.p0.i64(ptr {tmp_t}, ptr {tmp_f}, i64 {copy_sz}, i1 false)"
            );
            let loaded = self.next_tmp();
            let _ = writeln!(self.out, "  {loaded} = load {to}, ptr {tmp_t}");
            return loaded;
        }
        let res = self.next_tmp();
        match (from, to) {
            ("i32", "i64")
            | ("i16", "i64")
            | ("i8", "i64")
            | ("i16", "i32")
            | ("i8", "i32")
            | ("i8", "i16") => {
                let op = if is_unsigned { "zext" } else { "sext" };
                let _ = writeln!(self.out, "  {res} = {op} {from} {reg} to {to}");
            }
            ("i1", "i32") | ("i1", "i64") | ("i1", "i16") | ("i1", "i8") => {
                let _ = writeln!(self.out, "  {res} = zext i1 {reg} to {to}");
            }
            ("i64", "i32")
            | ("i64", "i16")
            | ("i64", "i8")
            | ("i32", "i16")
            | ("i32", "i8")
            | ("i16", "i8") => {
                let _ = writeln!(self.out, "  {res} = trunc {from} {reg} to {to}");
            }
            ("i64", "i1") | ("i32", "i1") | ("i16", "i1") | ("i8", "i1") => {
                let _ = writeln!(self.out, "  {res} = icmp ne {from} {reg}, 0");
            }
            ("ptr", "i64") | ("ptr", "i32") => {
                let _ = writeln!(self.out, "  {res} = ptrtoint ptr {reg} to {to}");
            }
            ("i64", "ptr") | ("i32", "ptr") => {
                let _ = writeln!(self.out, "  {res} = inttoptr {from} {reg} to ptr");
            }
            ("float", "double") => {
                let _ = writeln!(self.out, "  {res} = fpext float {reg} to double");
            }
            ("double", "float") => {
                let _ = writeln!(self.out, "  {res} = fptrunc double {reg} to float");
            }
            ("i8", "float")
            | ("i16", "float")
            | ("i32", "float")
            | ("i64", "float")
            | ("i8", "double")
            | ("i16", "double")
            | ("i32", "double")
            | ("i64", "double") => {
                let op = if is_unsigned { "uitofp" } else { "sitofp" };
                let _ = writeln!(self.out, "  {res} = {op} {from} {reg} to {to}");
            }
            ("float", "i8")
            | ("float", "i16")
            | ("float", "i32")
            | ("float", "i64")
            | ("double", "i8")
            | ("double", "i16")
            | ("double", "i32")
            | ("double", "i64") => {
                let op = if is_unsigned { "fptoui" } else { "fptosi" };
                let _ = writeln!(self.out, "  {res} = {op} {from} {reg} to {to}");
            }
            _ => return reg.to_string(),
        }
        res
    }

}
