use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::Instant;

use zev_codegen::{compile_lib_with_options, compile_typed_with_options, BuildOptions};
use zev_diag::{escape_json, format_diagnostics_json};
use zev_sema::check_program_typed;
use zev_syntax::load_program_with_deps;

use super::CliContext;

pub fn run_check_build_run(ctx: &CliContext, cmd: &str, start: Instant) -> ! {
    if let Some((ref root, ref m)) = ctx.discovered_manifest {
        if m.is_virtual_workspace() && matches!(cmd, "check" | "build") {
            if let Some(ws) = &m.workspace {
                let mut any_failed = false;
                for rel in &ws.members {
                    let mdir = root.join(rel);
                    let Ok(Some((mroot, mm))) = crate::manifest::discover_manifest(&mdir) else {
                        eprintln!("zev: missing `zev.mod` in workspace member `{rel}`");
                        any_failed = true;
                        continue;
                    };
                    let deps = match crate::manifest::resolve_dependencies(&mroot, &mm) {
                        Ok(d) => d,
                        Err(e) => {
                            eprintln!("zev: {e}");
                            any_failed = true;
                            continue;
                        }
                    };
                    let entry = mroot.join(mm.effective_entry(None)).display().to_string();
                    let ok = execute_single_target(ctx, &entry, &deps, Some((root, &mm)), cmd, start);
                    if !ok {
                        any_failed = true;
                    }
                }
                process::exit(if any_failed { 1 } else { 0 });
            }
        }
    }

    let m_ref = ctx
        .discovered_manifest
        .as_ref()
        .map(|(r, m)| (r.as_path(), m));
    let ok = execute_single_target(ctx, &ctx.file, &ctx.dep_roots, m_ref, cmd, start);
    if !ok {
        process::exit(1);
    }
    process::exit(0);
}

fn execute_single_target(
    ctx: &CliContext,
    file: &str,
    dep_roots: &std::collections::HashMap<String, PathBuf>,
    manifest_info: Option<(&Path, &crate::manifest::ZevManifest)>,
    cmd: &str,
    start: Instant,
) -> bool {
    let (program, mut diags) = match load_program_with_deps(Path::new(file), dep_roots) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("zev: {e}");
            return false;
        }
    };
    let typed = if diags.is_empty() {
        let t = check_program_typed(file, &program);
        diags.extend(t.diagnostics.clone());
        Some(t)
    } else {
        None
    };

    if cmd == "check" {
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        if ctx.json {
            println!(
                "{}",
                format_diagnostics_json(file, &diags, elapsed_ms, program.items.len())
            );
        } else if diags.is_empty() {
            println!(
                "ok: `{}` checked {} top-level item(s) in {:.2}ms",
                file,
                program.items.len(),
                elapsed_ms
            );
        } else {
            for d in &diags {
                eprint!("{d}");
            }
        }
        return diags.is_empty();
    }

    if !diags.is_empty() {
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        if ctx.json {
            println!(
                "{}",
                format_diagnostics_json(file, &diags, elapsed_ms, program.items.len())
            );
        } else {
            for d in &diags {
                eprint!("{d}");
            }
        }
        return false;
    }

    let typed = typed.expect("typed program available when diagnostics are empty");
    let (pkg_name, pkg_version, pkg_module, is_lib, opt_level, mut link_libs) =
        if let Some((_, m)) = manifest_info {
            let pname = m.effective_name().to_string();
            let pver = m
                .package
                .as_ref()
                .map(|p| p.version.clone())
                .unwrap_or_else(|| "0.0.0".to_string());
            let pmod = m.module.clone().unwrap_or_else(|| pname.clone());
            let mut libs = ctx.link_libs.clone();
            for lib in m.system_libs() {
                if !libs.contains(&lib) {
                    libs.push(lib);
                }
            }
            (
                Some(pname),
                Some(pver),
                Some(pmod),
                ctx.is_lib || m.effective_is_lib(None),
                m.effective_opt(None),
                libs,
            )
        } else {
            let stem = Path::new(file)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("app")
                .to_string();
            (
                Some(stem.clone()),
                Some("0.0.0".to_string()),
                Some(stem),
                ctx.is_lib,
                crate::manifest::OptLevel::Debug,
                ctx.link_libs.clone(),
            )
        };
    let _ = &mut link_libs;

    let release = ctx.is_release
        || (!ctx.is_debug
            && matches!(
                opt_level,
                crate::manifest::OptLevel::Safe
                    | crate::manifest::OptLevel::Speed
                    | crate::manifest::OptLevel::Size
            ));
    let no_overflow_checks = release
        || matches!(
            opt_level,
            crate::manifest::OptLevel::Speed | crate::manifest::OptLevel::Size
        );
    let opt_size = opt_level == crate::manifest::OptLevel::Size;

    let build_opts = BuildOptions {
        release,
        debug: ctx.is_debug,
        opt_size,
        no_overflow_checks,
        emit_llvm_only: ctx.emit_llvm_only,
        use_llvm: ctx.use_llvm,
        link_libs,
        target: ctx.target.clone(),
        march: ctx.march.clone(),
        pkg_name,
        pkg_version,
        pkg_module,
    };

    if cmd == "build" && is_lib {
        let stem = Path::new(file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("zevlib");
        let (out_dir, lib_name) = match &ctx.out_flag {
            Some(p) => (
                p.parent()
                    .filter(|d| !d.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf(),
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(stem)
                    .trim_start_matches("lib")
                    .to_string(),
            ),
            None => {
                if let Some((root, m)) = manifest_info {
                    (root.join("target"), m.effective_name().to_string())
                } else {
                    (
                        Path::new(file)
                            .parent()
                            .filter(|d| !d.as_os_str().is_empty())
                            .unwrap_or_else(|| Path::new("."))
                            .to_path_buf(),
                        stem.to_string(),
                    )
                }
            }
        };
        match compile_lib_with_options(&typed.program, &out_dir, &lib_name, &build_opts) {
            Ok(art) => {
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                if ctx.json {
                    println!(
                        "{{\"status\":\"ok\",\"file\":\"{}\",\"shared\":\"{}\",\"static\":\"{}\",\"header\":\"{}\",\"compile_time_ms\":{:.3}}}",
                        escape_json(file),
                        escape_json(&art.shared_lib.display().to_string()),
                        escape_json(&art.static_lib.display().to_string()),
                        escape_json(&art.header.display().to_string()),
                        elapsed_ms
                    );
                } else {
                    println!(
                        "built library in {:.2}ms:\n  shared: {}\n  static: {}\n  header: {}",
                        elapsed_ms,
                        art.shared_lib.display(),
                        art.static_lib.display(),
                        art.header.display()
                    );
                }
                return true;
            }
            Err(err) => {
                eprintln!("zev: library build failed: {err}");
                return false;
            }
        }
    }

    let default_out = if cmd == "run" {
        std::env::temp_dir().join(format!("zev_run_{}", std::process::id()))
    } else if let Some((root, m)) = manifest_info {
        let target_dir = root.join("target");
        let _ = fs::create_dir_all(&target_dir);
        let name = m.effective_name();
        target_dir.join(if ctx.emit_llvm_only {
            format!("{name}.ll")
        } else {
            name.to_string()
        })
    } else {
        let stem = Path::new(file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("a.out");
        PathBuf::from(if ctx.emit_llvm_only {
            format!("{stem}.ll")
        } else {
            stem.to_string()
        })
    };
    let out_path = ctx.out_flag.clone().unwrap_or(default_out);

    if let Err(err) = compile_typed_with_options(&typed, &out_path, &build_opts) {
        eprintln!("zev: codegen failed: {err}");
        return false;
    }

    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    if cmd == "build" {
        if ctx.json {
            println!(
                "{{\"status\":\"ok\",\"file\":\"{}\",\"output\":\"{}\",\"compile_time_ms\":{:.3}}}",
                escape_json(file),
                escape_json(&out_path.display().to_string()),
                elapsed_ms
            );
        } else {
            println!("built `{}` in {:.2}ms", out_path.display(), elapsed_ms);
        }
        return true;
    }

    let status = Command::new(&out_path).args(&ctx.run_args).status();
    if ctx.out_flag.is_none() {
        let _ = fs::remove_file(&out_path);
    }
    match status {
        Ok(s) => {
            if !s.success() {
                process::exit(s.code().unwrap_or(1));
            }
            true
        }
        Err(e) => {
            eprintln!("zev: failed to execute binary: {e}");
            false
        }
    }
}
