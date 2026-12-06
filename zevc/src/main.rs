mod docgen;
mod manifest;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::Instant;

use zev_codegen::{
    compile_benches_to_native, compile_lib_with_options, compile_tests_to_native,
    compile_with_options, BuildOptions,
};
use zev_diag::{escape_json, format_diagnostics_json};
use zev_sema::check_program;
use zev_syntax::{format_program, load_program_with_deps, Lexer, Parser};

fn print_usage() {
    eprintln!(
        "Usage: zevc <init|lex|parse|check|fmt|build|run|test|bench|doc> [file_or_dir] [--json] [--stdout] [--check] [--lib] [--release|--debug] [-l <lib>] [-o <out>] [--emit-c]"
    );
}

fn first_positional_arg(args: &[String]) -> Option<String> {
    let mut i = 2;
    while i < args.len() {
        let a = &args[i];
        if a == "-l" || a == "-o" {
            i += 2;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        return Some(a.clone());
    }
    None
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_usage();
        process::exit(2);
    }

    let cmd = args[1].as_str();
    let json = args.iter().any(|a| a == "--json");
    let to_stdout = args.iter().any(|a| a == "--stdout");
    let check_only = args.iter().any(|a| a == "--check");
    let emit_c_only = args.iter().any(|a| a == "--emit-c");
    let emit_llvm_only = args.iter().any(|a| a == "--emit-llvm");
    let use_llvm = args.iter().any(|a| a == "--llvm");
    let mut is_lib = args.iter().any(|a| a == "--lib");
    let mut is_release = args.iter().any(|a| a == "--release");
    let is_debug = args.iter().any(|a| a == "--debug");
    let mut link_libs: Vec<String> = args
        .windows(2)
        .filter(|w| w[0] == "-l")
        .map(|w| w[1].clone())
        .collect();
    let out_flag = args
        .windows(2)
        .find(|w| w[0] == "-o")
        .map(|w| PathBuf::from(&w[1]));

    let pos_arg = first_positional_arg(&args);
    if cmd == "init" {
        let target_dir = pos_arg
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let pkg_name = target_dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && *s != ".")
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                env::current_dir()
                    .ok()
                    .and_then(|p| p.file_name().and_then(|s| s.to_str()).map(|s| s.to_string()))
                    .unwrap_or_else(|| "zev_app".to_string())
            });
        if let Err(e) = manifest::init_project(&target_dir, &pkg_name, is_lib) {
            eprintln!("zevc init: {e}");
            process::exit(1);
        }
        println!(
            "initialized Zev {} project `{}` in `{}`",
            if is_lib { "library" } else { "binary" },
            pkg_name,
            target_dir.display()
        );
        process::exit(0);
    }

    let discovered_manifest = if pos_arg.is_none() {
        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        match manifest::discover_manifest(&cwd) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("zevc: {e}");
                process::exit(1);
            }
        }
    } else {
        None
    };

    let file_owned = if let Some(p) = pos_arg {
        p
    } else if matches!(cmd, "check" | "fmt" | "build" | "run" | "test" | "bench" | "doc") {
        if let Some((ref root, ref m)) = discovered_manifest {
            if matches!(cmd, "test" | "bench" | "doc") {
                root.display().to_string()
            } else {
                root.join(&m.entry).display().to_string()
            }
        } else {
            eprintln!("zevc: no input file given and no `zev.toml` found in current or parent directories");
            print_usage();
            process::exit(2);
        }
    } else {
        print_usage();
        process::exit(2);
    };
    let file = file_owned.as_str();

    if let Some((_, ref m)) = discovered_manifest {
        if m.kind == "lib" && !is_lib {
            is_lib = true;
        }
        if m.release && !is_debug && !is_release {
            is_release = true;
        }
        for lib in &m.libs {
            if !link_libs.contains(lib) {
                link_libs.push(lib.clone());
            }
        }
    }

    let dep_roots = if let Some((ref root, ref m)) = discovered_manifest {
        match manifest::resolve_dependencies(root, m) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("zevc: {e}");
                process::exit(1);
            }
        }
    } else {
        std::collections::HashMap::new()
    };

    let start = Instant::now();
    if cmd == "doc" {
        let target_path = Path::new(file);
        let mut doc_files = Vec::new();
        if discovered_manifest.is_some() && target_path.is_dir() {
            manifest::collect_zev_files_recursive(&target_path.join("src"), &mut doc_files);
        } else if target_path.is_dir() {
            manifest::collect_zev_files_recursive(target_path, &mut doc_files);
        } else {
            doc_files.push(target_path.to_path_buf());
        }

        let mut combined = String::new();
        for df in &doc_files {
            let df_str = df.display().to_string();
            let (program, diags) = match load_program_with_deps(df, &dep_roots) {
                Ok(res) => res,
                Err(e) => {
                    eprintln!("zevc doc: {e}");
                    process::exit(1);
                }
            };
            if !diags.is_empty() {
                for d in &diags {
                    eprint!("{d}");
                }
                process::exit(1);
            }
            combined.push_str(&docgen::render_markdown_docs(&df_str, &program));
        }

        if to_stdout {
            print!("{combined}");
        } else {
            let out_path = out_flag.unwrap_or_else(|| PathBuf::from("API.md"));
            if let Err(e) = fs::write(&out_path, &combined) {
                eprintln!("zevc doc: failed to write `{}`: {e}", out_path.display());
                process::exit(1);
            }
            println!(
                "generated `{}` ({} file(s)) in {:.2}ms",
                out_path.display(),
                doc_files.len(),
                start.elapsed().as_secs_f64() * 1000.0
            );
        }
        process::exit(0);
    }

    if cmd == "bench" {
        let target_path = Path::new(file);
        let mut bench_files = Vec::new();
        if discovered_manifest.is_some() && target_path.is_dir() {
            manifest::collect_zev_files_recursive(&target_path.join("src"), &mut bench_files);
            manifest::collect_zev_files_recursive(&target_path.join("benches"), &mut bench_files);
        } else if target_path.is_dir() {
            manifest::collect_zev_files_recursive(target_path, &mut bench_files);
        } else {
            bench_files.push(target_path.to_path_buf());
        }

        let mut total_benches = 0usize;
        for bf in &bench_files {
            let bf_str = bf.display().to_string();
            let (program, mut diags) = match load_program_with_deps(bf, &dep_roots) {
                Ok(res) => res,
                Err(e) => {
                    eprintln!("zevc bench: {e}");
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
                    eprintln!("zevc bench: codegen failed for `{bf_str}`: {e}");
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
                    eprintln!("zevc bench: failed to run `{bf_str}`: {e}");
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

    if cmd == "test" {
        let target_path = Path::new(file);
        let mut test_files = Vec::new();
        if discovered_manifest.is_some() && target_path.is_dir() {
            manifest::collect_zev_files_recursive(&target_path.join("src"), &mut test_files);
            manifest::collect_zev_files_recursive(&target_path.join("tests"), &mut test_files);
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
        for tf in &test_files {
            let tf_str = tf.display().to_string();
            let (program, mut diags) = match load_program_with_deps(tf, &dep_roots) {
                Ok(res) => res,
                Err(e) => {
                    eprintln!("zevc test: {e}");
                    process::exit(1);
                }
            };
            if diags.is_empty() {
                diags.extend(check_program(&tf_str, &program));
            }
            if !diags.is_empty() {
                failed_files += 1;
                if json {
                    println!(
                        "{}",
                        format_diagnostics_json(&tf_str, &diags, 0.0, program.items.len())
                    );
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
            let names = match compile_tests_to_native(&program, &test_bin) {
                Ok(n) => n,
                Err(e) => {
                    failed_files += 1;
                    eprintln!("zevc test: codegen failed for `{tf_str}`: {e}");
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
                    if !json {
                        for n in &names {
                            println!("test `{tf_str}`::{n} ... ok");
                        }
                    }
                }
                _ => {
                    failed_files += 1;
                    if !json {
                        eprintln!("test `{tf_str}` ... FAILED");
                    }
                }
            }
        }

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        if json {
            println!(
                "{{\"status\":\"{}\",\"passed\":{},\"failed_files\":{},\"compile_time_ms\":{:.3}}}",
                if failed_files == 0 { "ok" } else { "failed" },
                total_tests,
                failed_files,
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

    if matches!(cmd, "check" | "build" | "run") {
        let (program, mut diags) = match load_program_with_deps(Path::new(file), &dep_roots) {
            Ok(res) => res,
            Err(e) => {
                eprintln!("zevc: {e}");
                process::exit(1);
            }
        };
        if diags.is_empty() {
            diags.extend(check_program(file, &program));
        }

        if cmd == "check" {
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            if json {
                println!(
                    "{}",
                    format_diagnostics_json(file, &diags, elapsed_ms, program.items.len())
                );
            } else if diags.is_empty() {
                println!(
                    "ok: `{file}` checked {} top-level item(s) in {:.2}ms",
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
            if json {
                println!(
                    "{}",
                    format_diagnostics_json(file, &diags, elapsed_ms, program.items.len())
                );
            } else {
                for d in &diags {
                    eprint!("{d}");
                }
            }
            process::exit(1);
        }

        let build_opts = BuildOptions {
            release: is_release,
            debug: is_debug,
            emit_c_only,
            emit_llvm_only,
            use_llvm,
            link_libs,
        };

        if cmd == "build" && is_lib {
            let stem = Path::new(file)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("zevlib");
            let (out_dir, lib_name) = match &out_flag {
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
                    if let Some((ref root, ref m)) = discovered_manifest {
                        (root.join("target"), m.name.clone())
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
            match compile_lib_with_options(&program, &out_dir, &lib_name, &build_opts) {
                Ok(art) => {
                    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                    if json {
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
        } else if let Some((ref root, ref m)) = discovered_manifest {
            let target_dir = root.join("target");
            let _ = fs::create_dir_all(&target_dir);
            target_dir.join(if emit_llvm_only {
                format!("{}.ll", m.name)
            } else if emit_c_only {
                format!("{}.c", m.name)
            } else {
                m.name.clone()
            })
        } else {
            let stem = Path::new(file)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("a.out");
            PathBuf::from(if emit_llvm_only {
                format!("{stem}.ll")
            } else if emit_c_only {
                format!("{stem}.c")
            } else {
                stem.to_string()
            })
        };
        let out_path = out_flag.unwrap_or(default_out);

        if let Err(err) = compile_with_options(&program, &out_path, &build_opts) {
            eprintln!("zevc: codegen failed: {err}");
            process::exit(1);
        }

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        if cmd == "build" {
            if json {
                println!(
                    "{{\"status\":\"ok\",\"file\":\"{}\",\"output\":\"{}\",\"compile_time_ms\":{:.3}}}",
                    escape_json(file),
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

    let src = match fs::read_to_string(file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("zevc: failed to read `{file}`: {e}");
            process::exit(1);
        }
    };

    let (tokens, mut diags) = Lexer::new(file, &src).tokenize();

    if cmd == "lex" {
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        if json {
            println!(
                "{}",
                format_diagnostics_json(file, &diags, elapsed_ms, tokens.len())
            );
        } else {
            for tok in &tokens {
                println!("{:?} @ {}:{}", tok.kind, tok.span.line, tok.span.col);
            }
        }
        process::exit(if diags.is_empty() { 0 } else { 1 });
    }

    let (program, parse_diags) = Parser::new(file, &tokens).parse_program();
    diags.extend(parse_diags);
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

    match cmd {
        "parse" => {
            if json {
                println!(
                    "{}",
                    format_diagnostics_json(file, &diags, elapsed_ms, program.items.len())
                );
            } else if diags.is_empty() {
                println!(
                    "ok: `{file}` parsed {} top-level item(s) in {:.2}ms",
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
        "fmt" => {
            if !diags.is_empty() {
                if json {
                    println!(
                        "{}",
                        format_diagnostics_json(file, &diags, elapsed_ms, program.items.len())
                    );
                } else {
                    for d in &diags {
                        eprint!("{d}");
                    }
                }
                process::exit(1);
            }

            let formatted = format_program(&program);
            if check_only {
                let is_formatted = src == formatted;
                if json {
                    println!(
                        "{{\"status\":\"{}\",\"file\":\"{}\",\"formatted\":{}}}",
                        if is_formatted {
                            "ok"
                        } else {
                            "needs_formatting"
                        },
                        escape_json(file),
                        is_formatted
                    );
                } else if !is_formatted {
                    eprintln!("fmt: `{file}` is not formatted");
                }
                process::exit(if is_formatted { 0 } else { 1 });
            } else if to_stdout {
                print!("{formatted}");
            } else {
                if src != formatted {
                    if let Err(e) = fs::write(file, &formatted) {
                        eprintln!("zevc: failed to write `{file}`: {e}");
                        process::exit(1);
                    }
                }
                if json {
                    println!(
                        "{{\"status\":\"ok\",\"file\":\"{}\",\"updated\":{}}}",
                        escape_json(file),
                        src != formatted
                    );
                } else {
                    println!("formatted `{file}`");
                }
            }
            process::exit(0);
        }
        other => {
            eprintln!("zevc: unknown command `{other}` (expected `lex`, `parse`, `check`, `fmt`, `build`, or `run`)");
            process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests;
