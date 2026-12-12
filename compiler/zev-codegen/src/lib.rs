#![allow(dead_code)]

pub mod c_header;
pub mod cache;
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

use zev_syntax::ast::{Block, Item, Program};

pub use c_header::emit_c_header;
pub use cache::{cache_dir, cache_subdir, fnv1a_hash, fnv1a_step};
use cache::{build_cache_key, next_cache_tmp_id, store_cached_bin, try_restore_cached_bin};
pub use llvm_emit::{emit_llvm_ir, emit_llvm_ir_for_target, emit_llvm_ir_with_debug};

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
        if let Item::Fn(f) = item
            && f.attrs.iter().any(|a| a.name == "test")
                && matches!(f.ret_type, Some(zev_syntax::ast::TypeExpr::ErrorUnion { .. }))
            {
                test_has_err.insert(f.name.clone());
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
    if cc == "clang" {
        cmd.arg("-Wno-override-module");
    }
    cmd.arg("-O3")
        .arg("-x")
        .arg("ir")
        .arg(&ll_path)
        .arg("-o")
        .arg(output_bin);
    #[cfg(not(target_os = "windows"))]
    cmd.arg("-pthread").arg("-lm");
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
        if opts.target.is_none()
            && let Some(march) = &opts.march {
                cmd.arg(format!("-march={march}"));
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
    #[cfg(target_os = "windows")]
    cmd.arg("-Wl,/OPT:REF");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    cmd.arg("-Wl,--gc-sections");
}

fn check_sema_for_codegen(program: &Program) -> Result<zev_sema::TypedProgram, String> {
    let typed = zev_sema::check_program_typed("main.zev", program);
    let errors: Vec<String> = typed
        .diagnostics
        .iter()
        .filter(|d| d.severity == zev_diag::Severity::Error)
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    Ok(typed)
}

pub fn compile_with_options(
    program: &Program,
    output_bin: &Path,
    opts: &BuildOptions,
) -> Result<(), String> {
    let _typed = check_sema_for_codegen(program)?;
    let overflow_checks = !opts.release && !opts.no_overflow_checks;
    let pkg = (
        opts.pkg_name.as_deref().unwrap_or("app"),
        opts.pkg_version.as_deref().unwrap_or("0.0.0"),
        opts.pkg_module.as_deref().unwrap_or("app"),
    );

    if !opts.emit_llvm_only && opts.target.is_none() {
        let mut mods: Vec<Option<String>> = Vec::new();
        for item in &program.items {
            if let zev_syntax::ast::Item::Fn(f) = item
                && f.body.is_some() && !mods.contains(&f.module_name) {
                    mods.push(f.module_name.clone());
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
                cmd.arg(rt_obj);
                #[cfg(not(target_os = "windows"))]
                cmd.arg("-pthread");
                #[cfg(target_os = "windows")]
                cmd.arg("-lws2_32");
            }
            if needs_vk {
                let vk_obj = zev_rt::ensure_vk_rt_object(cc)?;
                cmd.arg(vk_obj);
                if !opts.link_libs.iter().any(|l| l == "vulkan") {
                    cmd.arg("-lvulkan");
                }
            }
            cmd.arg("-o").arg(output_bin);
            #[cfg(target_os = "linux")]
            if !opts.link_libs.iter().any(|l| l == "m") {
                cmd.arg("-lm");
            }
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
    if cc == "clang" {
        cmd.arg("-Wno-override-module");
    }
    if let Some(target) = &opts.target {
        cmd.arg("-target").arg(target);
    }
    #[cfg(not(target_os = "windows"))]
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
        cmd.arg(rt_obj);
        #[cfg(not(target_os = "windows"))]
        cmd.arg("-pthread");
        #[cfg(target_os = "windows")]
        if opts.target.as_deref().is_none_or(|t| !t.starts_with("wasm32")) {
            cmd.arg("-lws2_32");
        }
    }
    if ll.contains("@zev_vk_dispatch") {
        let vk_obj = zev_rt::ensure_vk_rt_object(cc)?;
        cmd.arg(vk_obj);
        if !opts.link_libs.iter().any(|l| l == "vulkan") {
            cmd.arg("-lvulkan");
        }
    }
    cmd.arg("-o").arg(output_bin);
    #[cfg(target_os = "linux")]
    if opts.target.as_deref().is_none_or(|t| !t.starts_with("wasm32"))
        && !opts.link_libs.iter().any(|l| l == "m")
    {
        cmd.arg("-lm");
    }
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
    let _typed = check_sema_for_codegen(program)?;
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

    let shared_ext = if cfg!(target_os = "macos") {
        "dylib"
    } else if cfg!(target_os = "windows") {
        "dll"
    } else {
        "so"
    };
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
    let ar_bin = if cfg!(target_os = "windows")
        && Command::new("ar").arg("--version").output().is_err()
    {
        "llvm-ar"
    } else {
        "ar"
    };
    let ar_status = Command::new(ar_bin)
        .arg("rcs")
        .arg(&static_path)
        .arg(&obj_path)
        .status()
        .map_err(|e| format!("failed to invoke `{ar_bin}`: {e}"))?;
    if !ar_status.success() {
        return Err(format!("`{ar_bin}` exited with status {ar_status}"));
    }

    Ok(LibArtifacts {
        shared_lib: shared_path,
        static_lib: static_path,
        header: header_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_test_program(src: &str) -> Program {
        let (tokens, lex_diags) = zev_syntax::Lexer::new("test.zev", src).tokenize();
        assert!(lex_diags.is_empty(), "lex errors: {lex_diags:?}");
        let (prog, parse_diags) = zev_syntax::Parser::new("test.zev", &tokens).parse_program();
        assert!(parse_diags.is_empty(), "parse errors: {parse_diags:?}");
        prog
    }

    #[test]
    fn typed_program_gates_sema_errors_before_codegen() {
        let bad_src = r#"
fn main() {
    let x: i32 = "not an int"
}
"#;
        let prog = parse_test_program(bad_src);
        let out = std::env::temp_dir().join("zev_cg_gate_test");
        let res = compile_with_options(&prog, &out, &BuildOptions::default());
        assert!(res.is_err(), "expected sema error to block codegen");
    }

    #[test]
    fn from_trait_try_conversion_emits_and_runs() {
        let src = r#"
enum DbError {
    Down
}
enum IoError {
    Missing
}
enum AppError {
    Db(DbError),
    Io(IoError),
}

impl From<DbError> for AppError {
    fn from(val: DbError) -> AppError {
        return AppError.Db(val)
    }
}

impl From<IoError> for AppError {
    fn from(val: IoError) -> AppError {
        return AppError.Io(val)
    }
}

fn fail_db() -> i32 ! DbError {
    return err(DbError.Down)
}

fn ok_io() -> i32 ! IoError {
    return ok(10)
}

fn run_app() -> i32 ! AppError {
    let x = ok_io()?
    let y = fail_db()?
    return ok(x + y)
}

fn main() -> i32 {
    match run_app() {
        ok(_) => return 1,
        err(e) => {
            match e {
                AppError.Db(_) => return 0,
                AppError.Io(_) => return 2,
            }
        },
    }
    return 3
}
"#;
        let prog = parse_test_program(src);
        let typed = zev_sema::check_program_typed("test.zev", &prog);
        assert!(typed.diagnostics.is_empty(), "sema diags: {:?}", typed.diagnostics);
        let ir = emit_llvm_ir_typed(&typed).expect("IR emit");
        assert!(
            ir.contains("@AppError_from_DbError("),
            "expected mangled From<DbError> call in IR:\n{ir}"
        );
        let bin = std::env::temp_dir().join(format!("zev_cg_from_{}", std::process::id()));
        compile_with_options(&prog, &bin, &BuildOptions::default()).expect("compile");
        let status = std::process::Command::new(&bin).status().expect("run");
        let _ = std::fs::remove_file(&bin);
        assert_eq!(status.code(), Some(0));
    }

    #[test]
    fn option_try_operator_propagates_some_and_none() {
        let src = r#"
fn get_opt(flag: bool) -> Option<i32> {
    if flag {
        return Some(21)
    }
    return None
}

fn double_opt(flag: bool) -> Option<i32> {
    let v = get_opt(flag)?
    return Some(v * 2)
}

fn main() -> i32 {
    match double_opt(true) {
        Some(x) => {
            if x != 42 { return 1 }
        },
        None => return 2,
    }
    match double_opt(false) {
        Some(_) => return 3,
        None => return 0,
    }
    return 4
}
"#;
        let prog = parse_test_program(src);
        let bin = std::env::temp_dir().join(format!("zev_cg_opt_try_{}", std::process::id()));
        compile_with_options(&prog, &bin, &BuildOptions::default()).expect("compile");
        let status = std::process::Command::new(&bin).status().expect("run");
        let _ = std::fs::remove_file(&bin);
        assert_eq!(status.code(), Some(0));
    }

    #[test]
    fn bitwise_not_and_f16_bf16_ops_compile_and_run() {
        let src = r#"
fn main() -> i32 {
    if ~1_i32 != -2_i32 {
        return 1
    }
    if ~0_u8 != 255_u8 {
        return 2
    }
    let a: f16 = 1.5_f16 + 2.5_f16
    if (a as f32) != 4.0_f32 {
        return 3
    }
    let b: bf16 = 1.5_bf16 + 2.5_bf16
    if (b as f32) != 4.0_f32 {
        return 4
    }
    return 0
}
"#;
        let prog = parse_test_program(src);
        let bin = std::env::temp_dir().join(format!("zev_cg_not_f16_{}", std::process::id()));
        compile_with_options(&prog, &bin, &BuildOptions::default()).expect("compile");
        let status = std::process::Command::new(&bin).status().expect("run");
        let _ = std::fs::remove_file(&bin);
        assert_eq!(status.code(), Some(0));
    }

    #[test]
    fn monomorph_generic_methods_self_and_fn_unification() {
        let src = r#"
struct Box<T> {
    val: T,
}

impl Box<T> {
    fn identity_self(move self) -> Self {
        return self
    }

    fn map_to<U>(self, f: fn(T) -> U) -> U {
        return f(self.val)
    }
}

fn to_i64(x: i32) -> i64 {
    return (x as i64) + 10
}

fn apply_fn<A, B>(x: A, f: fn(A) -> B) -> B {
    return f(x)
}

fn main() -> i32 {
    {
        let b: i64 = 999
        if b != 999 { return 1 }
    }
    let b = Box<i32> { val: 32 }
    let b2 = b.identity_self()
    let f: fn(i32) -> i64 = |x: i32| to_i64(x)
    let mapped = b2.map_to<i64>(f)
    if mapped != 42 {
        return 2
    }
    let via_apply = apply_fn(5_i32, f)
    if via_apply != 15 {
        return 3
    }
    return 0
}
"#;
        let prog = parse_test_program(src);
        let bin = std::env::temp_dir().join(format!("zev_cg_mono_{}", std::process::id()));
        compile_with_options(&prog, &bin, &BuildOptions::default()).expect("compile");
        let status = std::process::Command::new(&bin).status().expect("run");
        let _ = std::fs::remove_file(&bin);
        assert_eq!(status.code(), Some(0));
    }

    #[test]
    fn arena_try_capacity_zero_init_and_drop_field_overwrite() {
        let src = r#"
struct AllocError {
    code: i32,
}

struct Tag {
    id: i32,
    dropped: *mut i32,
}

impl Drop for Tag {
    fn drop(mut self) {
        unsafe {
            self.dropped[0] = self.dropped[0] + 1
        }
    }
}

struct Boxed {
    tag: Tag,
}

fn check_arena() -> i32 ! AllocError {
    region r = Arena.new(65536)? {
        let buf = r.alloc<i32>(16)
        if buf[0] != 0 or buf[15] != 0 {
            return err(AllocError { code: 1 })
        }
    }
    return ok(0)
}

fn main() -> i32 {
    match check_arena() {
        ok(v) => {
            if v != 0 { return 1 }
        },
        err(_) => return 2,
    }
    region r = Arena.new(256) {
        var cnt = r.alloc<i32>(1)
        unsafe {
            let dp = cnt.ptr
            var b = Boxed { tag: Tag { id: 1, dropped: dp } }
            b.tag = Tag { id: 2, dropped: dp }
            if cnt[0] != 1 {
                return 3
            }
        }
    }
    return 0
}
"#;
        let prog = parse_test_program(src);
        let typed = zev_sema::check_program_typed("test.zev", &prog);
        let ir = emit_llvm_ir_typed(&typed).expect("IR");
        assert!(
            ir.contains("sext i32 65536 to i64"),
            "expected Arena.new(65536)? to pass 65536 to malloc:\n{ir}"
        );
        assert!(
            ir.contains("call ptr @memset("),
            "expected r.alloc to zero-init via @memset:\n{ir}"
        );
        let bin = std::env::temp_dir().join(format!("zev_cg_phase2_{}", std::process::id()));
        compile_with_options(&prog, &bin, &BuildOptions::default()).expect("compile");
        let status = std::process::Command::new(&bin).status().expect("run");
        let _ = std::fs::remove_file(&bin);
        assert_eq!(status.code(), Some(0));
    }

    #[test]
    fn dx_prelude_print_string_eq_and_vec_from() {
        let src = r#"
struct String {
    ptr: *mut u8,
    len: usize,
    cap: usize,
}

struct Vec<T> {
    ptr: *mut T,
    len: usize,
    cap: usize,
}

enum MyErr {
    Bad,
}

fn check_val(x: i32) -> i32 ! MyErr {
    if x < 0 {
        return MyErr.Bad
    }
    return x + 1
}

fn run_unit() -> () ! MyErr {
    println("ok_line")
    print("ok_inline")
    eprintln("err_line")
}

fn main() -> i32 {
    match run_unit() {
        ok(_) => {},
        err(_) => return 1,
    }
    match check_val(41) {
        ok(v) => {
            if v != 42 { return 2 }
        },
        err(_) => return 3,
    }
    unsafe {
        let a = String { ptr: "zev" as *mut u8, len: 3, cap: 4 }
        let b = String { ptr: "zev" as *mut u8, len: 3, cap: 4 }
        if not (a == "zev") or not ("zev" == a) or not (a == b) or (a != b) {
            return 4
        }
    }
    let v = Vec.from([10_i64, 20_i64, 30_i64])
    if v.len != 3 {
        return 5
    }
    return 0
}
"#;
        let prog = parse_test_program(src);
        let bin = std::env::temp_dir().join(format!("zev_cg_dx_{}", std::process::id()));
        compile_with_options(&prog, &bin, &BuildOptions::default()).expect("compile");
        let out = std::process::Command::new(&bin).output().expect("run");
        let _ = std::fs::remove_file(&bin);
        assert_eq!(out.status.code(), Some(0));
        let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        let stderr = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        assert!(stdout.contains("ok_line\nok_inline"));
        assert!(stderr.contains("err_line"));
    }
}
