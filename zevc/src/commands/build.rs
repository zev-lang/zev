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
    let (program, mut diags) = match load_program_with_deps(Path::new(&ctx.file), &ctx.dep_roots) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("zevc: {e}");
            process::exit(1);
        }
    };
    let typed = if diags.is_empty() {
        let t = check_program_typed(&ctx.file, &program);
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
                format_diagnostics_json(&ctx.file, &diags, elapsed_ms, program.items.len())
            );
        } else if diags.is_empty() {
            println!(
                "ok: `{}` checked {} top-level item(s) in {:.2}ms",
                ctx.file,
                program.items.len(),
                elapsed_ms
            );
        } else {
            for d in &diags {
                eprint!("{d}");
            }
        }
        process::exit(if diags.is_empty() { 0 } else { 1 });
    }

    if !diags.is_empty() {
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        if ctx.json {
            println!(
                "{}",
                format_diagnostics_json(&ctx.file, &diags, elapsed_ms, program.items.len())
            );
        } else {
            for d in &diags {
                eprint!("{d}");
            }
        }
        process::exit(1);
    }

    let typed = typed.expect("typed program available when diagnostics are empty");
    let build_opts = BuildOptions {
        release: ctx.is_release,
        debug: ctx.is_debug,
        emit_c_only: ctx.emit_c_only,
        emit_llvm_only: ctx.emit_llvm_only,
        use_llvm: ctx.use_llvm,
        link_libs: ctx.link_libs.clone(),
    };

    if cmd == "build" && ctx.is_lib {
        let stem = Path::new(&ctx.file)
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
                if let Some((ref root, ref m)) = ctx.discovered_manifest {
                    (root.join("target"), m.name.clone())
                } else {
                    (
                        Path::new(&ctx.file)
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
                        escape_json(&ctx.file),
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
                process::exit(0);
            }
            Err(err) => {
                eprintln!("zevc: library build failed: {err}");
                process::exit(1);
            }
        }
    }

    let default_out = if cmd == "run" {
        std::env::temp_dir().join(format!("zev_run_{}", std::process::id()))
    } else if let Some((ref root, ref m)) = ctx.discovered_manifest {
        let target_dir = root.join("target");
        let _ = fs::create_dir_all(&target_dir);
        target_dir.join(if ctx.emit_llvm_only {
            format!("{}.ll", m.name)
        } else if ctx.emit_c_only {
            format!("{}.c", m.name)
        } else {
            m.name.clone()
        })
    } else {
        let stem = Path::new(&ctx.file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("a.out");
        PathBuf::from(if ctx.emit_llvm_only {
            format!("{stem}.ll")
        } else if ctx.emit_c_only {
            format!("{stem}.c")
        } else {
            stem.to_string()
        })
    };
    let out_path = ctx.out_flag.clone().unwrap_or(default_out);

    if let Err(err) = compile_typed_with_options(&typed, &out_path, &build_opts) {
        eprintln!("zevc: codegen failed: {err}");
        process::exit(1);
    }

    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    if cmd == "build" {
        if ctx.json {
            println!(
                "{{\"status\":\"ok\",\"file\":\"{}\",\"output\":\"{}\",\"compile_time_ms\":{:.3}}}",
                escape_json(&ctx.file),
                escape_json(&out_path.display().to_string()),
                elapsed_ms
            );
        } else {
            println!("built `{}` in {:.2}ms", out_path.display(), elapsed_ms);
        }
        process::exit(0);
    }

    let status = Command::new(&out_path).status();
    let _ = fs::remove_file(&out_path);
    match status {
        Ok(s) => process::exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("zevc: failed to execute binary: {e}");
            process::exit(1);
        }
    }
}
