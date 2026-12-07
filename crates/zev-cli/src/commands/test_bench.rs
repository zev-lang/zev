use std::fs;
use std::path::Path;
use std::process::{self, Command};
use std::time::Instant;

use zev_codegen::{BuildOptions, compile_benches_to_native, compile_tests_with_options};
use zev_diag::format_diagnostics_json;
use zev_sema::check_program;
use zev_syntax::load_program_with_deps;

use crate::manifest;

use super::CliContext;

pub fn run_bench(ctx: &CliContext, start: Instant) -> ! {
    let target_path = Path::new(&ctx.file);
    let mut bench_files = Vec::new();
    if let Some((ref root, ref m)) = ctx.discovered_manifest {
        if target_path.is_dir() {
            collect_manifest_files(root, m, target_path, "benches", &mut bench_files);
        } else {
            bench_files.push(target_path.to_path_buf());
        }
    } else if target_path.is_dir() {
        manifest::collect_zev_files_recursive(target_path, &mut bench_files);
    } else {
        bench_files.push(target_path.to_path_buf());
    }

    let mut total_benches = 0usize;
    for bf in &bench_files {
        let bf_str = bf.display().to_string();
        let (program, mut diags) = match load_program_with_deps(bf, &ctx.dep_roots) {
            Ok(res) => res,
            Err(e) => {
                eprintln!("zev bench: {e}");
                process::exit(1);
            }
        };
        if diags.is_empty() {
            diags.extend(check_program(&bf_str, &program));
        }
        if !diags.is_empty() {
            for d in &diags {
                eprint!("{d}");
            }
            process::exit(1);
        }
        let bench_bin = std::env::temp_dir().join(format!(
            "zev_bench_{}_{}",
            std::process::id(),
            bf.file_stem().and_then(|s| s.to_str()).unwrap_or("b")
        ));
        let names = match compile_benches_to_native(&program, &bench_bin) {
            Ok(n) => n,
            Err(e) => {
                eprintln!("zev bench: codegen failed for `{bf_str}`: {e}");
                process::exit(1);
            }
        };
        if names.is_empty() {
            let _ = fs::remove_file(&bench_bin);
            continue;
        }
        total_benches += names.len();
        let out = Command::new(&bench_bin).output();
        let _ = fs::remove_file(&bench_bin);
        match out {
            Ok(o) if o.status.success() => {
                print!("{}", String::from_utf8_lossy(&o.stdout));
            }
            Ok(o) => {
                eprint!("{}", String::from_utf8_lossy(&o.stderr));
                process::exit(1);
            }
            Err(e) => {
                eprintln!("zev bench: failed to run `{bf_str}`: {e}");
                process::exit(1);
            }
        }
    }
    println!(
        "\nbench result: ok. {total_benches} benchmark(s) ran in {:.2}ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    process::exit(0);
}

pub fn run_test(ctx: &CliContext, start: Instant) -> ! {
    let target_path = Path::new(&ctx.file);
    let mut test_files = Vec::new();
    if let Some((ref root, ref m)) = ctx.discovered_manifest {
        if target_path.is_dir() {
            collect_manifest_files(root, m, target_path, "tests", &mut test_files);
        } else {
            test_files.push(target_path.to_path_buf());
        }
    } else if target_path.is_dir() {
        if let Ok(entries) = fs::read_dir(target_path) {
            for ent in entries.flatten() {
                let p = ent.path();
                if p.extension().and_then(|s| s.to_str()) == Some("zev") {
                    test_files.push(p);
                }
            }
        }
        test_files.sort();
    } else {
        test_files.push(target_path.to_path_buf());
    }

    let mut total_tests = 0usize;
    let mut failed_files = 0usize;
    let mut json_errors: Vec<String> = Vec::new();
    for tf in &test_files {
        let tf_str = tf.display().to_string();
        let (program, mut diags) = match load_program_with_deps(tf, &ctx.dep_roots) {
            Ok(res) => res,
            Err(e) => {
                eprintln!("zev test: {e}");
                process::exit(1);
            }
        };
        if diags.is_empty() {
            diags.extend(check_program(&tf_str, &program));
        }
        if !diags.is_empty() {
            failed_files += 1;
            if ctx.json {
                json_errors.push(format_diagnostics_json(
                    &tf_str,
                    &diags,
                    0.0,
                    program.items.len(),
                ));
            } else {
                for d in &diags {
                    eprint!("{d}");
                }
            }
            continue;
        }

        let test_bin = std::env::temp_dir().join(format!(
            "zev_test_{}_{}",
            std::process::id(),
            tf.file_stem().and_then(|s| s.to_str()).unwrap_or("t")
        ));
        let (pkg_name, pkg_version, pkg_module) = if let Some((_, ref m)) = ctx.discovered_manifest {
            let pname = m.effective_name().to_string();
            let pver = m
                .package
                .as_ref()
                .map(|p| p.version.clone())
                .unwrap_or_else(|| "0.0.0".to_string());
            let pmod = m.module.clone().unwrap_or_else(|| pname.clone());
            (Some(pname), Some(pver), Some(pmod))
        } else {
            (None, None, None)
        };
        let test_opts = BuildOptions {
            use_llvm: true,
            link_libs: ctx.link_libs.clone(),
            pkg_name,
            pkg_version,
            pkg_module,
            ..Default::default()
        };
        let names = match compile_tests_with_options(&program, &test_bin, &test_opts) {
            Ok(n) => n,
            Err(e) => {
                failed_files += 1;
                eprintln!("zev test: codegen failed for `{tf_str}`: {e}");
                continue;
            }
        };
        if names.is_empty() {
            let _ = fs::remove_file(&test_bin);
            continue;
        }
        let status = Command::new(&test_bin).status();
        let _ = fs::remove_file(&test_bin);
        match status {
            Ok(s) if s.success() => {
                total_tests += names.len();
                if !ctx.json {
                    for n in &names {
                        println!("test `{tf_str}`::{n} ... ok");
                    }
                }
            }
            _ => {
                failed_files += 1;
                if !ctx.json {
                    eprintln!("test `{tf_str}` ... FAILED");
                }
            }
        }
    }

    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    if ctx.json {
        println!(
            "{{\"status\":\"{}\",\"passed\":{},\"failed_files\":{},\"errors\":[{}],\"compile_time_ms\":{:.3}}}",
            if failed_files == 0 { "ok" } else { "failed" },
            total_tests,
            failed_files,
            json_errors.join(","),
            elapsed_ms
        );
    } else {
        println!(
            "\ntest result: {}. {} passed; {} failed file(s) in {:.2}ms",
            if failed_files == 0 { "ok" } else { "FAILED" },
            total_tests,
            failed_files,
            elapsed_ms
        );
    }
    process::exit(if failed_files == 0 { 0 } else { 1 });
}

fn collect_manifest_files(
    root: &Path,
    m: &manifest::ZevManifest,
    target_path: &Path,
    extra_dir: &str,
    out: &mut Vec<std::path::PathBuf>,
) {
    if let Some(ws) = &m.workspace {
        for rel in &ws.members {
            let mdir = root.join(rel);
            manifest::collect_zev_files_recursive(&mdir.join("src"), out);
            manifest::collect_zev_files_recursive(&mdir.join(extra_dir), out);
        }
    }
    manifest::collect_zev_files_recursive(&target_path.join("src"), out);
    manifest::collect_zev_files_recursive(&target_path.join(extra_dir), out);
    if !target_path.join("src").exists() {
        if let Ok(entries) = fs::read_dir(target_path) {
            let mut top: Vec<std::path::PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("zev"))
                .collect();
            top.sort();
            for p in top {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
}
