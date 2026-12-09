#![allow(dead_code)]

pub mod gpu_vk;
mod llvm_emit;
mod monomorph;
mod zev_rt;

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use zev_syntax::ast::{Block, Item, Program, TypeExpr};

pub use llvm_emit::{emit_llvm_ir, emit_llvm_ir_for_target, emit_llvm_ir_with_debug};

pub fn emit_c_header(prog: &Program) -> String {
    fn c_hdr_ty(ty: &TypeExpr) -> String {
        match ty {
            TypeExpr::Unit | TypeExpr::Never => "void".to_string(),
            TypeExpr::Named { name, .. } => match name.as_str() {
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
                other => other.to_string(),
            },
            TypeExpr::RawPtr { .. } => "void*".to_string(),
            _ => "int64_t".to_string(),
        }
    }
    let mut h = String::from("#pragma once\n#include <stdint.h>\n#include <stdbool.h>\n#include <stddef.h>\n\n");
    for item in &prog.items {
        if let Item::Struct(s) = item {
            if s.is_pub && s.generics.is_empty() {
                let _ = writeln!(h, "typedef struct {{");
                for f in &s.fields {
                    let _ = writeln!(h, "    {} {};", c_hdr_ty(&f.ty), f.name);
                }
                let _ = writeln!(h, "}} {};\n", s.name);
            }
        }
    }
    for item in &prog.items {
        if let Item::Fn(f) = item {
            if f.is_pub && f.generics.is_empty() && f.name != "main" {
                let ret = f.ret_type.as_ref().map(c_hdr_ty).unwrap_or_else(|| "void".to_string());
                let params: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| {
                        let ty = p.ty.as_ref().map(c_hdr_ty).unwrap_or_else(|| "int64_t".to_string());
                        format!("{ty} {}", p.name)
                    })
                    .collect();
                let sig = if params.is_empty() { "void".to_string() } else { params.join(", ") };
                let _ = writeln!(h, "{ret} {}({sig});", f.name);
            }
        }
    }
    h
}

pub fn emit_llvm_ir_typed(typed: &zev_sema::TypedProgram) -> Result<String, String> {
    llvm_emit::emit_llvm_ir_typed(typed)
}

pub fn compile_typed_with_options(
    typed: &zev_sema::TypedProgram,
    output_bin: &Path,
    opts: &BuildOptions,
) -> Result<(), String> {
    let overflow_checks = !opts.release && !opts.no_overflow_checks;
    let ll = llvm_emit::emit_llvm_ir_typed_with_pkg(
        typed,
        "main.zev",
        opts.debug,
        overflow_checks,
        opts.target.as_deref(),
        (
            opts.pkg_name.as_deref().unwrap_or("app"),
            opts.pkg_version.as_deref().unwrap_or("0.0.0"),
            opts.pkg_module.as_deref().unwrap_or("app"),
        ),
    )?;
    if opts.emit_llvm_only {
        fs::write(output_bin, ll)
            .map_err(|e| format!("failed to write LLVM IR `{}`: {e}", output_bin.display()))?;
        return Ok(());
    }
    compile_llvm_ir_str(&ll, output_bin, opts)
}

pub(crate) fn fnv1a_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    h
}

pub fn cache_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("ZEV_CACHE_DIR") {
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("zev").join("cache");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".cache").join("zev").join("cache");
        }
    }
    std::env::temp_dir().join("zev_cache")
}

fn build_cache_key(backend: &str, payload: &str, opts: &BuildOptions) -> u64 {
    let mut h = fnv1a_hash(backend.as_bytes()) ^ 0x40;
    h ^= fnv1a_hash(payload.as_bytes());
    h ^= if opts.release { 1 } else { 0 };
    h ^= if opts.debug { 2 } else { 0 };
    for lib in &opts.link_libs {
        h ^= fnv1a_hash(lib.as_bytes());
    }
    if opts.no_overflow_checks {
        h ^= 0x10;
    }
    if opts.opt_size {
        h ^= 0x20;
    }
    if let Some(t) = &opts.target {
        h ^= fnv1a_hash(t.as_bytes());
    }
    if let Some(m) = &opts.march {
        h ^= fnv1a_hash(m.as_bytes());
    }
    if let Some(n) = &opts.pkg_name {
        h ^= fnv1a_hash(n.as_bytes());
    }
    if let Some(v) = &opts.pkg_version {
        h ^= fnv1a_hash(v.as_bytes());
    }
    if let Some(m) = &opts.pkg_module {
        h ^= fnv1a_hash(m.as_bytes());
    }
    h
}

fn next_cache_tmp_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn try_restore_cached_bin(key: u64, output_bin: &Path) -> bool {
    let cached = cache_dir().join(format!("bin_{key:016x}"));
    if cached.exists() {
        if let Some(parent) = output_bin.parent() {
            let _ = fs::create_dir_all(parent);
        }
        #[cfg(unix)]
        {
            return Command::new("cp")
                .arg("-f")
                .arg(&cached)
                .arg(output_bin)
                .status()
                .is_ok_and(|s| s.success());
        }
        #[cfg(not(unix))]
        {
            return fs::copy(&cached, output_bin).is_ok();
        }
    }
    false
}

fn store_cached_bin(key: u64, output_bin: &Path) {
    let dir = cache_dir();
    if fs::create_dir_all(&dir).is_ok() {
        let cached = dir.join(format!("bin_{key:016x}"));
        let tmp = dir.join(format!("bin_{key:016x}.tmp.{}", next_cache_tmp_id()));
        if fs::copy(output_bin, &tmp).is_ok() {
            let _ = fs::rename(&tmp, &cached);
        } else {
            let _ = fs::remove_file(&tmp);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    pub release: bool,
    pub debug: bool,
    pub opt_size: bool,
    pub no_overflow_checks: bool,
    pub emit_llvm_only: bool,
    pub use_llvm: bool,
    pub link_libs: Vec<String>,
    pub target: Option<String>,
    pub march: Option<String>,
    pub pkg_name: Option<String>,
    pub pkg_version: Option<String>,
    pub pkg_module: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LibArtifacts {
    pub shared_lib: PathBuf,
    pub static_lib: PathBuf,
    pub header: PathBuf,
}

pub fn collect_test_names(program: &Program) -> Vec<String> {
    program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(f) if f.attrs.iter().any(|a| a.name == "test") => Some(f.name.clone()),
            _ => None,
        })
        .collect()
}

pub fn compile_tests_to_native(
    program: &Program,
    output_bin: &Path,
) -> Result<Vec<String>, String> {
    compile_tests_with_options(
        program,
        output_bin,
        &BuildOptions {
            use_llvm: true,
            ..Default::default()
        },
    )
}

pub fn compile_tests_with_options(
    program: &Program,
    output_bin: &Path,
    opts: &BuildOptions,
) -> Result<Vec<String>, String> {
    let tests = collect_test_names(program);
    let mut test_prog = program.clone();
    test_prog
        .items
        .retain(|item| !matches!(item, Item::Fn(f) if f.name == "main"));

    let mut stmts = Vec::new();
    let span = zev_diag::Span::new(1, 1, 0, 0);
    let mut test_has_err = std::collections::HashSet::new();
    for item in &test_prog.items {
        if let Item::Fn(f) = item {
            if f.attrs.iter().any(|a| a.name == "test")
                && matches!(f.ret_type, Some(zev_syntax::ast::TypeExpr::ErrorUnion { .. }))
            {
                test_has_err.insert(f.name.clone());
            }
        }
    }
    for t in &tests {
        let call_expr = zev_syntax::ast::Expr::Call {
            callee: Box::new(zev_syntax::ast::Expr::Ident(t.clone())),
            type_args: Vec::new(),
            args: Vec::new(),
        };
        if test_has_err.contains(t) {
            stmts.push(zev_syntax::ast::Stmt::Match {
                scrutinee: call_expr,
                arms: vec![
                    zev_syntax::ast::MatchArm {
                        pattern: zev_syntax::ast::Pattern::Variant {
                            path: vec!["ok".to_string()],
                            args: vec![zev_syntax::ast::Pattern::Wildcard],
                        },
                        body: zev_syntax::ast::MatchBody::Expr(zev_syntax::ast::Expr::Tuple(Vec::new())),
                        span,
                    },
                    zev_syntax::ast::MatchArm {
                        pattern: zev_syntax::ast::Pattern::Variant {
                            path: vec!["err".to_string()],
                            args: vec![zev_syntax::ast::Pattern::Wildcard],
                        },
                        body: zev_syntax::ast::MatchBody::Expr(zev_syntax::ast::Expr::Call {
                            callee: Box::new(zev_syntax::ast::Expr::Ident("assert".to_string())),
                            type_args: Vec::new(),
                            args: vec![zev_syntax::ast::CallArg {
                                intent: zev_syntax::ast::Intent::Borrow,
                                label: None,
                                value: zev_syntax::ast::Expr::Bool(false),
                            }],
                        }),
                        span,
                    },
                ],
                span,
            });
        } else {
            stmts.push(zev_syntax::ast::Stmt::Expr(call_expr, span));
        }
    }
    test_prog.items.push(Item::Fn(zev_syntax::ast::FnDecl {
        attrs: Vec::new(),
        is_pub: true,
        is_const: false,
        module_name: None,
        name: "main".to_string(),
        generics: Vec::new(),
        params: Vec::new(),
        ret_type: None,
        contracts: Vec::new(),
        body: Some(Block { stmts, span }),
        span,
    }));

    compile_with_options(&test_prog, output_bin, opts)?;
    Ok(tests)
}

pub fn collect_bench_names(program: &Program) -> Vec<String> {
    program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(f) if f.attrs.iter().any(|a| a.name == "bench") => Some(f.name.clone()),
            _ => None,
        })
        .collect()
}

pub fn compile_benches_to_native(
    program: &Program,
    output_bin: &Path,
) -> Result<Vec<String>, String> {
    let benches = collect_bench_names(program);
    let mut bench_prog = program.clone();
    bench_prog
        .items
        .retain(|item| !matches!(item, Item::Fn(f) if f.name == "main"));

    let mut ll = emit_llvm_ir(&bench_prog)?;
    ll.push_str("\n@__zev_bench_fmt = private unnamed_addr constant [22 x i8] c\"bench %s ... %.2f us\\0A\\00\"\ndeclare i64 @clock()\n\ndefine i32 @main() {\nentry:\n");
    for (idx, b) in benches.iter().enumerate() {
        let blen = b.len() + 1;
        let mut esc = String::new();
        for ch in b.bytes() {
            esc.push(ch as char);
        }
        let _ = writeln!(
            ll,
            "  %t0_{idx} = call i64 @clock()\n  br label %loop_{idx}\nloop_{idx}:\n  %i_{idx} = phi i32 [ 0, %entry ], [ %ni_{idx}, %body_{idx} ]\n  %cond_{idx} = icmp slt i32 %i_{idx}, 1000\n  br i1 %cond_{idx}, label %body_{idx}, label %done_{idx}\nbody_{idx}:\n  call void @{b}()\n  %ni_{idx} = add i32 %i_{idx}, 1\n  br label %loop_{idx}\ndone_{idx}:\n  %t1_{idx} = call i64 @clock()\n  %dt_{idx} = sub i64 %t1_{idx}, %t0_{idx}\n  %us_{idx} = sitofp i64 %dt_{idx} to double\n  %bn_{idx} = alloca [{blen} x i8]\n  store [{blen} x i8] c\"{esc}\\00\", ptr %bn_{idx}\n  call i32 (ptr, ...) @printf(ptr @__zev_bench_fmt, ptr %bn_{idx}, double %us_{idx})"
        );
    }
    ll.push_str("  ret i32 0\n}\n");

    let ll_path = output_bin.with_extension("bench.ll");
    fs::write(&ll_path, &ll).map_err(|e| format!("failed to write LLVM IR file: {e}"))?;
    let cc = pick_cc();
    let mut cmd = Command::new(cc);
    cmd.arg("-O3")
        .arg("-x")
        .arg("ir")
        .arg(&ll_path)
        .arg("-o")
        .arg(output_bin)
        .arg("-pthread");
    let status = cmd
        .status()
        .map_err(|e| format!("failed to invoke {cc}: {e}"))?;
    let _ = fs::remove_file(&ll_path);
    if !status.success() {
        return Err(format!("`clang` exited with status {status}"));
    }
    Ok(benches)
}

pub fn compile_to_native(
    program: &Program,
    output_bin: &Path,
    _emit_c_only: bool,
) -> Result<(), String> {
    compile_with_options(
        program,
        output_bin,
        &BuildOptions::default(),
    )
}

fn pick_cc() -> &'static str {
    if Command::new("clang").arg("--version").output().is_ok() {
        "clang"
    } else {
        "cc"
    }
}

fn apply_opt_flags(cmd: &mut Command, opts: &BuildOptions) {
    if opts.opt_size {
        cmd.arg("-Oz")
            .arg("-ffunction-sections")
            .arg("-fdata-sections");
        #[cfg(target_os = "linux")]
        cmd.arg("-Wl,-s");
    } else if opts.release {
        cmd.arg("-O3")
            .arg("-funroll-loops")
            .arg("-ffunction-sections")
            .arg("-fdata-sections");
        if opts.target.is_none() {
            if let Some(march) = &opts.march {
                cmd.arg(format!("-march={march}"));
            }
        }
    } else if opts.debug {
        cmd.arg("-O0").arg("-g");
    } else {
        cmd.arg("-O2");
    }
}

fn apply_link_gc_flags(cmd: &mut Command, opts: &BuildOptions) {
    if !(opts.release || opts.opt_size) {
        return;
    }
    if opts.target.as_deref().is_some_and(|t| t.starts_with("wasm32")) {
        return;
    }
    #[cfg(target_os = "macos")]
    cmd.arg("-Wl,-dead_strip");
    #[cfg(not(target_os = "macos"))]
    cmd.arg("-Wl,--gc-sections");
}

pub fn compile_with_options(
    program: &Program,
    output_bin: &Path,
    opts: &BuildOptions,
) -> Result<(), String> {
    let overflow_checks = !opts.release && !opts.no_overflow_checks;
    let pkg = (
        opts.pkg_name.as_deref().unwrap_or("app"),
        opts.pkg_version.as_deref().unwrap_or("0.0.0"),
        opts.pkg_module.as_deref().unwrap_or("app"),
    );

    if !opts.emit_llvm_only && opts.target.is_none() {
        let mut mods: Vec<Option<String>> = Vec::new();
        for item in &program.items {
            if let zev_syntax::ast::Item::Fn(f) = item {
                if f.body.is_some() && !mods.contains(&f.module_name) {
                    mods.push(f.module_name.clone());
                }
            }
        }
        if mods.len() > 1 && mods.iter().any(|m| m.is_none()) {
            let cc = pick_cc();
            let use_thin_lto = opts.release && cc == "clang" && has_lld();
            let mut obj_paths = Vec::with_capacity(mods.len());
            let mut needs_rt = false;
            let mut needs_vk = false;
            for m in &mods {
                let ll = llvm_emit::emit_module_llvm_ir_for_target_opts(
                    program,
                    "main.zev",
                    opts.debug,
                    overflow_checks,
                    None,
                    pkg,
                    Some(m.as_deref()),
                )?;
                if ll.contains("@zev_") {
                    needs_rt = true;
                }
                if ll.contains("@zev_vk_dispatch") {
                    needs_vk = true;
                }
                obj_paths.push(compile_ir_to_object_impl(&ll, cc, opts, false, use_thin_lto)?);
            }
            if let Some(parent) = output_bin.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let mut cmd = Command::new(cc);
            if cc == "clang" && has_lld() {
                cmd.arg("-fuse-ld=lld");
                if use_thin_lto {
                    cmd.arg("-flto=thin");
                }
            }
            apply_link_gc_flags(&mut cmd, opts);
            for obj in &obj_paths {
                cmd.arg(obj);
            }
            if needs_rt {
                let rt_obj = zev_rt::ensure_rt_object(cc)?;
                cmd.arg(rt_obj).arg("-pthread");
            }
            if needs_vk {
                let vk_obj = zev_rt::ensure_vk_rt_object(cc)?;
                cmd.arg(vk_obj);
                if !opts.link_libs.iter().any(|l| l == "vulkan") {
                    cmd.arg("-lvulkan");
                }
            }
            cmd.arg("-o").arg(output_bin);
            for lib in &opts.link_libs {
                cmd.arg(format!("-l{lib}"));
            }
            let status = cmd
                .status()
                .map_err(|e| format!("failed to invoke `{cc}`: {e}"))?;
            if !status.success() {
                return Err(format!("`{cc}` exited with status {status}"));
            }
            return Ok(());
        }
    }

    let ll = llvm_emit::emit_llvm_ir_for_target_opts(
        program,
        "main.zev",
        opts.debug,
        overflow_checks,
        opts.target.as_deref(),
        pkg,
    )?;
    if opts.emit_llvm_only {
        fs::write(output_bin, ll)
            .map_err(|e| format!("failed to write LLVM IR `{}`: {e}", output_bin.display()))?;
        return Ok(());
    }

    compile_llvm_ir_str(&ll, output_bin, opts)
}

fn has_lld() -> bool {
    static HAS_LLD: OnceLock<bool> = OnceLock::new();
    *HAS_LLD.get_or_init(|| {
        Command::new("ld.lld")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

fn compile_ir_to_object(ll: &str, cc: &str, opts: &BuildOptions) -> Result<PathBuf, String> {
    compile_ir_to_object_impl(ll, cc, opts, false, false)
}

fn compile_ir_to_object_impl(
    ll: &str,
    cc: &str,
    opts: &BuildOptions,
    pic: bool,
    thin_lto: bool,
) -> Result<PathBuf, String> {
    let tag = match (pic, thin_lto) {
        (true, _) => "obj_pic",
        (false, true) => "obj_thinlto",
        (false, false) => "obj",
    };
    let key = build_cache_key(tag, ll, opts);
    let dir = cache_dir();
    let _ = fs::create_dir_all(&dir);
    let obj_path = dir.join(format!("{tag}_{key:016x}.o"));
    if obj_path.exists() {
        return Ok(obj_path);
    }
    let tmp_obj = dir.join(format!("{tag}_{key:016x}.tmp.{}.o", next_cache_tmp_id()));
    let mut cmd = Command::new(cc);
    if let Some(target) = &opts.target {
        cmd.arg("-target").arg(target);
    }
    if pic {
        cmd.arg("-fPIC");
    }
    apply_opt_flags(&mut cmd, opts);
    if thin_lto {
        cmd.arg("-flto=thin");
    }
    cmd.arg("-c").arg("-x").arg("ir").arg("-").arg("-o").arg(&tmp_obj);
    cmd.stdin(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to invoke `{cc}`: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(ll.as_bytes())
            .map_err(|e| format!("failed to pipe LLVM IR to `{cc}`: {e}"))?;
    }
    let status = child
        .wait()
        .map_err(|e| format!("failed to wait on `{cc}`: {e}"))?;
    if !status.success() {
        let _ = fs::remove_file(&tmp_obj);
        return Err(format!("`{cc}` exited with status {status}"));
    }
    let _ = fs::rename(&tmp_obj, &obj_path);
    Ok(obj_path)
}

fn compile_llvm_ir_str(ll: &str, output_bin: &Path, opts: &BuildOptions) -> Result<(), String> {
    let key = build_cache_key("llvm", ll, opts);
    if try_restore_cached_bin(key, output_bin) {
        return Ok(());
    }
    let cc = pick_cc();
    let use_thin_lto = opts.release && cc == "clang" && has_lld() && opts.target.is_none();
    let obj_path = compile_ir_to_object_impl(ll, cc, opts, false, use_thin_lto)?;
    if opts.target.as_deref().is_some_and(|t| t.starts_with("wasm32")) {
        let has_wasm_ld = Command::new("wasm-ld")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !has_wasm_ld {
            if let Some(parent) = output_bin.parent() {
                let _ = fs::create_dir_all(parent);
            }
            fs::copy(&obj_path, output_bin).map_err(|e| {
                format!(
                    "failed to copy wasm32 object `{}` -> `{}`: {e}",
                    obj_path.display(),
                    output_bin.display()
                )
            })?;
            store_cached_bin(key, output_bin);
            return Ok(());
        }
    }
    let mut cmd = Command::new(cc);
    if let Some(target) = &opts.target {
        cmd.arg("-target").arg(target);
        if target.starts_with("wasm32") {
            cmd.arg("-nostdlib").arg("-Wl,--no-entry").arg("-Wl,--export-all");
        }
    } else if cc == "clang" && has_lld() {
        cmd.arg("-fuse-ld=lld");
        if use_thin_lto {
            cmd.arg("-flto=thin");
        }
    }
    apply_link_gc_flags(&mut cmd, opts);
    cmd.arg(&obj_path);
    if ll.contains("@zev_") {
        let rt_obj = zev_rt::ensure_rt_object(cc)?;
        cmd.arg(rt_obj).arg("-pthread");
    }
    if ll.contains("@zev_vk_dispatch") {
        let vk_obj = zev_rt::ensure_vk_rt_object(cc)?;
        cmd.arg(vk_obj);
        if !opts.link_libs.iter().any(|l| l == "vulkan") {
            cmd.arg("-lvulkan");
        }
    }
    cmd.arg("-o").arg(output_bin);
    for lib in &opts.link_libs {
        cmd.arg(format!("-l{lib}"));
    }
    let status = cmd
        .status()
        .map_err(|e| format!("failed to invoke `{cc}`: {e}"))?;
    if !status.success() {
        return Err(format!("`{cc}` exited with status {status}"));
    }
    store_cached_bin(key, output_bin);
    Ok(())
}

pub fn compile_lib_with_options(
    program: &Program,
    out_dir: &Path,
    lib_name: &str,
    opts: &BuildOptions,
) -> Result<LibArtifacts, String> {
    let mut lib_prog = program.clone();
    lib_prog
        .items
        .retain(|item| !matches!(item, Item::Fn(f) if f.name == "main"));

    let overflow_checks = !opts.release && !opts.no_overflow_checks;
    let ll_source = llvm_emit::emit_llvm_ir_lib_with_options(
        &lib_prog,
        opts.debug,
        overflow_checks,
        opts.target.as_deref(),
        (
            opts.pkg_name.as_deref().unwrap_or("app"),
            opts.pkg_version.as_deref().unwrap_or("0.0.0"),
            opts.pkg_module.as_deref().unwrap_or("app"),
        ),
    )?;
    let header_source = emit_c_header(&lib_prog);

    fs::create_dir_all(out_dir)
        .map_err(|e| format!("failed to create output dir `{}`: {e}", out_dir.display()))?;

    let header_path = out_dir.join(format!("{lib_name}.h"));
    fs::write(&header_path, &header_source)
        .map_err(|e| format!("failed to write header `{}`: {e}", header_path.display()))?;

    let shared_ext = if cfg!(target_os = "macos") { "dylib" } else { "so" };
    let shared_path = out_dir.join(format!("lib{lib_name}.{shared_ext}"));
    let static_path = out_dir.join(format!("lib{lib_name}.a"));

    let cc = pick_cc();
    let obj_path = compile_ir_to_object_impl(&ll_source, cc, opts, true, false)?;

    // 1. Shared library (.so / .dylib)
    let mut shared_cmd = Command::new(cc);
    if let Some(target) = &opts.target {
        shared_cmd.arg("-target").arg(target);
    } else if cc == "clang" && has_lld() {
        shared_cmd.arg("-fuse-ld=lld");
    }
    shared_cmd.arg("-shared").arg(&obj_path).arg("-o").arg(&shared_path);
    for lib in &opts.link_libs {
        shared_cmd.arg(format!("-l{lib}"));
    }
    let shared_status = shared_cmd
        .status()
        .map_err(|e| format!("failed to invoke `{cc}`: {e}"))?;
    if !shared_status.success() {
        return Err(format!("`{cc}` shared build exited with status {shared_status}"));
    }

    // 2. Static archive (.a)
    let ar_status = Command::new("ar")
        .arg("rcs")
        .arg(&static_path)
        .arg(&obj_path)
        .status()
        .map_err(|e| format!("failed to invoke `ar`: {e}"))?;
    if !ar_status.success() {
        return Err(format!("`ar` exited with status {ar_status}"));
    }

    Ok(LibArtifacts {
        shared_lib: shared_path,
        static_lib: static_path,
        header: header_path,
    })
}
