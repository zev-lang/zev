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
mod tests {
    use zev_syntax::load_program_with_imports;
    use super::*;
    use zev_codegen::compile_to_native;
    use zev_syntax::ast;

    fn parse_ok(src: &str) -> ast::Program {
        let (tokens, lex_diags) = Lexer::new("test.zev", src).tokenize();
        assert!(lex_diags.is_empty(), "lex errors: {lex_diags:?}");
        let (prog, parse_diags) = Parser::new("test.zev", &tokens).parse_program();
        assert!(parse_diags.is_empty(), "parse errors: {parse_diags:?}");
        prog
    }

    #[test]
    fn parses_basic_function_and_intents() {
        let prog = parse_ok(
            r#"
            module app
            use std.io

            fn damage(mut hp: u32, amount: u32) -> u32 {
                return hp - amount
            }

            fn main() {
                var hp: u32 = 100
                let next = damage(mut hp, 25)
                io.println(next)
            }
            "#,
        );
        assert_eq!(prog.items.len(), 2);
    }

    #[test]
    fn parses_region_struct_and_error_union() {
        let prog = parse_ok(
            r#"
            struct HttpRequest<region R> {
                path: view<R> Slice<u8>
            }

            fn parse_req(buf: Slice<u8>) -> u64 ! HttpError
                requires buf.len() > 0
            {
                region scratch = Arena.new(64 * 1024)? {
                    let x = buf[0] as u64
                    return x
                }
            }
            "#,
        );
        assert_eq!(prog.items.len(), 2);
    }

    #[test]
    fn formats_and_is_idempotent() {
        let messy = r#"module app
use std.io
fn add(a:i32,b:i32)->i32{return a+b}
fn main(){let x=add(1,2)
io.println(x)}
"#;
        let prog1 = parse_ok(messy);
        let fmt1 = format_program(&prog1);
        let prog2 = parse_ok(&fmt1);
        let fmt2 = format_program(&prog2);
        assert_eq!(fmt1, fmt2);
        assert!(fmt1.contains("fn add(a: i32, b: i32) -> i32 {"));
    }

    #[test]
    fn fmt_roundtrip_examples() {
        let vision_sample = r#"module vision.pipeline

use std.gpu
use std.npu

@gpu
fn normalize(rgba: DeviceSlice<u8>, mut out: DeviceSlice<f16>, n: usize) {
    let i = gpu.global_id()
    if i < n {
        out[i] = (rgba[i] as f16) / 255.0_f16
    }
}

@npu
fn score(x: Tensor<f16, 1, 64>, w: Tensor<f16, 64, 16>) -> Tensor<f16, 1, 16> {
    return npu.relu(npu.matmul(x, w))
}
"#;
        let server_sample = r#"module app.server

struct HttpRequest<region R> {
    path: view<R> Slice<u8>
}

fn handle(raw: Slice<u8>) -> u64 ! HttpError {
    region scratch = Arena.new(64 * 1024)? {
        return raw.len() as u64
    }
}
"#;
        for src in [vision_sample, server_sample] {
            let p1 = parse_ok(src);
            let f1 = format_program(&p1);
            let p2 = parse_ok(&f1);
            let f2 = format_program(&p2);
            assert_eq!(f1, f2);
        }
    }

    fn check_diags(src: &str) -> Vec<zev_diag::Diagnostic> {
        let prog = parse_ok(src);
        check_program("test.zev", &prog)
    }

    #[test]
    fn rejects_use_after_move_and_intent_mismatch() {
        let diags = check_diags(
            r#"
            struct Packet {
                id: u32
            }
            fn consume(move p: Packet) {}
            fn main() {
                let p = Packet { id: 1 }
                consume(move p)
                let x = p
            }
            "#,
        );
        assert!(diags.iter().any(|d| d.code == "E0205"), "{diags:?}");

        let intent_diags = check_diags(
            r#"
            fn bump(mut x: u32) {}
            fn main() {
                var n: u32 = 1
                bump(n)
            }
            "#,
        );
        assert!(
            intent_diags.iter().any(|d| d.code == "E0204"),
            "{intent_diags:?}"
        );
    }

    #[test]
    fn rejects_escaping_view_and_gpu_host_call() {
        let view_diags = check_diags(
            r#"
            struct BadHeader {
                path: view Slice<u8>
            }
            "#,
        );
        assert!(
            view_diags.iter().any(|d| d.code == "E0301"),
            "{view_diags:?}"
        );

        let gpu_diags = check_diags(
            r#"
            use std.io
            @gpu
            fn bad_kernel() {
                io.println("hi")
            }
            "#,
        );
        assert!(gpu_diags.iter().any(|d| d.code == "E0302"), "{gpu_diags:?}");
    }

    #[test]
    fn builds_and_runs_native_binary() {
        let src = r#"module app.hello

use std.io

@align(64)
struct Player {
    hp: u32
    score: u32
}

fn take_damage(mut p: Player, amount: u32) {
    if p.hp > amount {
        p.hp -= amount
    } else {
        p.hp = 0
    }
}

fn main() {
    defer io.println("cleanup complete (defer)")

    var hero = Player {
        hp: 100,
        score: 0,
    }

    for round in 1..=3 {
        take_damage(mut hero, 25)
        hero.score += (round as u32) * 10
    }

    io.println(hero.hp)
    io.println(hero.score)
}
"#;
        let prog = parse_ok(src);
        let diags = check_program("hello.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let out_bin = std::env::temp_dir().join(format!("zev_test_bin_{}", std::process::id()));
        compile_to_native(&prog, &out_bin, false).expect("native build failed");
        let output = Command::new(&out_bin)
            .output()
            .expect("failed to run built binary");
        let _ = fs::remove_file(&out_bin);

        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("25\n"), "unexpected stdout: {stdout}");
        assert!(stdout.contains("60\n"), "unexpected stdout: {stdout}");
        assert!(
            stdout.contains("cleanup complete (defer)"),
            "unexpected stdout: {stdout}"
        );
    }

    #[test]
    fn rejects_region_escape() {
        let diags = check_diags(
            r#"
            fn bad() -> u32 {
                region scratch = Arena.new(1024) {
                    let buf = scratch.alloc<u32>(4)
                    return buf
                }
            }
            "#,
        );
        assert!(diags.iter().any(|d| d.code == "E0301"), "{diags:?}");
    }

    #[test]
    fn builds_and_runs_region_arena() {
        let src = r#"
        use std.io

        fn sum_in_region() -> u32 {
            var total: u32 = 0
            region scratch = Arena.new(4096) {
                var buf = scratch.alloc<u32>(5)
                for i in 0..5 {
                    buf[i] = (i as u32) * 10
                }
                for i in 0..5 {
                    total += buf[i]
                }
            }
            return total
        }

        fn main() {
            let res = sum_in_region()
            io.println(res)
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("region_test.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let out_bin = std::env::temp_dir().join(format!("zev_region_bin_{}", std::process::id()));
        compile_to_native(&prog, &out_bin, false).expect("region build failed");
        let output = Command::new(&out_bin)
            .output()
            .expect("failed to run region binary");
        let _ = fs::remove_file(&out_bin);

        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout.trim(), "100");
    }

    #[test]
    fn builds_and_runs_error_union_try_and_match() {
        let src = r#"
        use std.io

        enum MathError {
            DivByZero
            NegativeInput
        }

        fn safe_div(a: i32, b: i32) -> i32 ! MathError {
            if b == 0 {
                return MathError.DivByZero
            }
            return a / b
        }

        fn compute(x: i32, y: i32) -> i32 ! MathError {
            if x < 0 {
                return MathError.NegativeInput
            }
            let q = safe_div(x, y)?
            return q + 10
        }

        enum Packet {
            Ping
            Move(x: i32, y: i32)
        }

        fn main() {
            match compute(100, 4) {
                ok(v) => io.println(v)
                err(_) => io.println(-1)
            }
            match compute(100, 0) {
                ok(v) => io.println(v)
                err(_) => io.println(-99)
            }
            let p = Packet.Move(7, 8)
            match p {
                Packet.Ping => io.println(0)
                Packet.Move(x, y) => io.println(x + y)
            }
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("err_test.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let out_bin = std::env::temp_dir().join(format!("zev_err_bin_{}", std::process::id()));
        compile_to_native(&prog, &out_bin, false).expect("error-union build failed");
        let output = Command::new(&out_bin).output().expect("failed to run error-union binary");
        let _ = fs::remove_file(&out_bin);

        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout.trim(), "35\n-99\n15");
    }

    #[test]
    fn builds_and_runs_slice_subslices_and_iteration() {
        let src = r#"
        use std.io

        fn sum_slice(s: Slice<u32>) -> u32 {
            var acc: u32 = 0
            for v in s {
                acc += v
            }
            return acc
        }

        fn main() {
            region r = Arena.new(4096) {
                var buf = r.alloc<u32>(5)
                for i in 0..5 {
                    buf[i] = (i as u32) + 1
                }
                let sub = buf[1..4]
                io.println(sub.len())
                io.println(sum_slice(sub))
            }
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("slice_test.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let out_bin = std::env::temp_dir().join(format!("zev_slice_bin_{}", std::process::id()));
        compile_to_native(&prog, &out_bin, false).expect("slice build failed");
        let output = Command::new(&out_bin).output().expect("failed to run slice binary");
        let _ = fs::remove_file(&out_bin);

        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout.trim(), "3\n9");
    }

    #[test]
    fn loads_and_runs_multi_file_imports() {
        let dir = std::env::temp_dir().join(format!("zev_multifile_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("math.zev"),
            "module math\npub fn square(n: i32) -> i32 { return n * n }\n",
        )
        .unwrap();
        let entry = dir.join("main.zev");
        fs::write(
            &entry,
            "module app\nuse std.io\nuse math\nfn main() { io.println(math.square(9)) }\n",
        )
        .unwrap();

        let (prog, diags) = load_program_with_imports(&entry).unwrap();
        assert!(diags.is_empty(), "load diags: {diags:?}");
        let sema_diags = check_program("main.zev", &prog);
        assert!(sema_diags.is_empty(), "sema diags: {sema_diags:?}");

        let out_bin = dir.join("app_bin");
        compile_to_native(&prog, &out_bin, false).expect("multi-file build failed");
        let output = Command::new(&out_bin).output().unwrap();
        let _ = fs::remove_dir_all(&dir);

        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "81");
    }

    #[test]
    fn builds_and_runs_impl_methods_and_self() {
        let src = r#"
        use std.io

        struct Counter {
            value: u32
        }

        impl Counter {
            pub fn new(start: u32) -> Self {
                return Counter { value: start }
            }

            pub fn add(mut self, delta: u32) {
                self.value += delta
            }

            pub fn get(self) -> u32 {
                return self.value
            }
        }

        fn main() {
            var c = Counter.new(10)
            c.add(32)
            io.println(c.get())
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("impl_test.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let out_bin = std::env::temp_dir().join(format!("zev_impl_bin_{}", std::process::id()));
        compile_to_native(&prog, &out_bin, false).expect("impl build failed");
        let output = Command::new(&out_bin).output().unwrap();
        let _ = fs::remove_file(&out_bin);

        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
    }

    #[test]
    fn builds_and_runs_task_scope_and_channel() {
        let src = r#"
        use std.io
        use std.sync.Channel
        use std.task

        fn main() {
            let ch = Channel<i32>.new(8)

            task.scope(|s| {
                for i in 1..=4 {
                    s.spawn(|| {
                        let val = (i as i32) * 10
                        ch.send(move val)
                    })
                }
            })

            var sum: i32 = 0
            for _ in 0..4 {
                sum += ch.recv()
            }
            ch.close()
            io.println(sum)
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("task_test.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let out_bin = std::env::temp_dir().join(format!("zev_task_bin_{}", std::process::id()));
        compile_to_native(&prog, &out_bin, false).expect("task.scope build failed");
        let output = Command::new(&out_bin).output().unwrap();
        let _ = fs::remove_file(&out_bin);

        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "100");
    }

    #[test]
    fn builds_and_runs_simd_vectors() {
        let src = r#"
        use std.io

        fn main() {
            let a = Simd<4, i32>.from(1, 2, 3, 4)
            let b = Simd<4, i32>.splat(10)
            let c = a * b + Simd<4, i32>.splat(1)
            io.println(c.reduce_add())
            io.println(c.reduce_max())
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("simd_test.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let out_bin = std::env::temp_dir().join(format!("zev_simd_bin_{}", std::process::id()));
        compile_to_native(&prog, &out_bin, false).expect("simd build failed");
        let output = Command::new(&out_bin).output().unwrap();
        let _ = fs::remove_file(&out_bin);

        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "104\n41");
    }

    #[test]
    fn preserves_doc_and_line_comments_in_fmt() {
        let src = r#"module app

use std.io

/// Adds two numbers
fn add(a: i32, b: i32) -> i32 {
    // compute sum
    let sum = a + b // inline note
    return sum
}
"#;
        let p1 = parse_ok(src);
        let f1 = format_program(&p1);
        assert!(f1.contains("/// Adds two numbers"), "{f1}");
        assert!(f1.contains("// compute sum"), "{f1}");
        assert!(f1.contains("let sum = a + b // inline note"), "{f1}");

        let p2 = parse_ok(&f1);
        let f2 = format_program(&p2);
        assert_eq!(f1, f2);
    }

    #[test]
    fn rejects_extern_call_outside_unsafe() {
        let diags = check_diags(
            r#"
            extern "c" {
                fn abs(x: i32) -> i32
            }
            fn main() {
                let y = abs(-42)
            }
            "#,
        );
        assert!(diags.iter().any(|d| d.code == "E0303"), "{diags:?}");
    }

    #[test]
    fn builds_and_runs_extern_c_ffi() {
        let src = r#"
        use std.io

        extern "c" {
            fn abs(x: i32) -> i32
            fn strlen(s: str) -> usize
        }

        @repr("c")
        struct CPoint {
            x: i32
            y: i32
        }

        fn main() {
            let p = CPoint { x: 1, y: 2 }
            var a: i32 = 0
            var n: usize = 0
            unsafe {
                a = abs(-42)
                n = strlen("hello Zev")
            }
            io.println(a + p.x)
            io.println(n)
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("ffi_test.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let out_bin = std::env::temp_dir().join(format!("zev_ffi_bin_{}", std::process::id()));
        compile_to_native(&prog, &out_bin, false).expect("ffi build failed");
        let output = Command::new(&out_bin).output().unwrap();
        let _ = fs::remove_file(&out_bin);

        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "43\n9");
    }

    #[test]
    fn emits_suggested_ast_patch_in_json() {
        let diags = check_diags(
            r#"
            struct BadHeader {
                path: view Slice<u8>
            }
            fn bump(mut x: u32) {}
            fn main() {
                let n: u32 = 1
                bump(n)
            }
            "#,
        );
        let e0301 = diags.iter().find(|d| d.code == "E0301").unwrap();
        assert!(e0301.to_json().contains("\"suggested_ast_patch\":{\"op\":\"replace_struct\""));
        let e0204 = diags.iter().find(|d| d.code == "E0204").unwrap();
        assert!(e0204.to_json().contains("\"suggested_ast_patch\":{\"op\":\"update_intent\",\"replacement_code\":\"mut n\"}"));
    }

    #[test]
    fn builds_and_runs_contracts_requires_and_ensures() {
        let ok_src = r#"
        use std.io

        fn withdraw(balance: u64, amount: u64) -> u64
            requires amount <= balance
            ensures result <= balance
        {
            return balance - amount
        }

        fn main() {
            io.println(withdraw(100, 35))
        }
        "#;
        let prog = parse_ok(ok_src);
        let diags = check_program("contract_ok.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let out_bin = std::env::temp_dir().join(format!("zev_contract_ok_{}", std::process::id()));
        compile_to_native(&prog, &out_bin, false).expect("contract build failed");
        let output = Command::new(&out_bin).output().unwrap();
        let _ = fs::remove_file(&out_bin);
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "65");

        let bad_src = r#"
        fn withdraw(balance: u64, amount: u64) -> u64
            requires amount <= balance
        {
            return balance - amount
        }
        fn main() {
            let _ = withdraw(10, 50)
        }
        "#;
        let bad_prog = parse_ok(bad_src);
        let bad_bin = std::env::temp_dir().join(format!("zev_contract_bad_{}", std::process::id()));
        compile_to_native(&bad_prog, &bad_bin, false).expect("contract bad build failed");
        let bad_out = Command::new(&bad_bin).output().unwrap();
        let _ = fs::remove_file(&bad_bin);
        assert!(!bad_out.status.success());
        let stderr = String::from_utf8_lossy(&bad_out.stderr);
        assert!(stderr.contains("contract `requires` failed"), "{stderr}");
    }

    #[test]
    fn builds_and_runs_std_fs_file_io() {
        let tmp_file = std::env::temp_dir().join(format!("zev_fs_test_{}.txt", std::process::id()));
        let path_str = tmp_file.display().to_string();
        let src = format!(
            r#"
            use std.fs.File
            use std.io

            fn main() {{
                let w = File.create("{path_str}")
                w.write_str("Zev FS works!")
                w.close()

                region r = Arena.new(1024) {{
                    let f = File.open("{path_str}")
                    defer f.close()
                    var buf = r.alloc<u8>(64)
                    let n = f.read(mut buf)
                    let view_slice = buf[0..n]
                    if view_slice == "Zev FS works!" {{
                        io.println("fs_ok")
                    }}
                }}
            }}
            "#
        );
        let prog = parse_ok(&src);
        let diags = check_program("fs_test.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let out_bin = std::env::temp_dir().join(format!("zev_fs_bin_{}", std::process::id()));
        compile_to_native(&prog, &out_bin, false).expect("fs build failed");
        let output = Command::new(&out_bin).output().unwrap();
        let _ = fs::remove_file(&out_bin);
        let _ = fs::remove_file(&tmp_file);

        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "fs_ok");
    }

    #[test]
    fn builds_and_runs_live_http_server() {
        let src = r#"
        use std.bytes
        use std.io
        use std.net.{TcpListener, TcpStream}
        use std.task

        fn main() {
            let listener = TcpListener.bind(0)
            let port = listener.local_port()

            task.scope(|s| {
                s.spawn(|| {
                    let client = TcpStream.connect("127.0.0.1", port)
                    defer client.close()
                    client.write_all("GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
                    region resp_r = Arena.new(1024) {
                        var rbuf = resp_r.alloc<u8>(256)
                        let n = client.read(mut rbuf)
                        let resp = rbuf[0..n]
                        if resp == "HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\n{\"status\":\"ok\"}" {
                            io.println("http_ok")
                        }
                    }
                })

                let conn = listener.accept()
                defer conn.close()
                region req_r = Arena.new(4096) {
                    var buf = req_r.alloc<u8>(512)
                    let n = conn.read(mut buf)
                    let raw = buf[0..n]
                    let (first_line, _) = bytes.split_once(raw, "\r\n")
                    let (method, rest) = bytes.split_once(first_line, " ")
                    let (path, _) = bytes.split_once(rest, " ")
                    if method == "GET" and path == "/health" {
                        conn.write_all("HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\n{\"status\":\"ok\"}")
                    } else {
                        conn.write_all("HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nNot Found")
                    }
                }
            })

            listener.close()
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("http_live.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let out_bin = std::env::temp_dir().join(format!("zev_http_bin_{}", std::process::id()));
        compile_to_native(&prog, &out_bin, false).expect("http build failed");
        let output = Command::new(&out_bin).output().unwrap();
        let _ = fs::remove_file(&out_bin);

        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "http_ok");
    }

    #[test]
    fn loads_and_runs_zev_stdlib_math_and_bytes() {
        let dir = std::env::temp_dir().join(format!("zev_std_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("app.zev");
        fs::write(
            &entry,
            r#"
            use std.io
            use std.math
            use std.bytes

            fn main() {
                let c = math.clamp_i32(150, 0, 100)
                let g = math.gcd_u64(48, 18)
                io.println(c)
                io.println(g)

                region r = Arena.new(1024) {
                    var buf = r.alloc<u8>(4)
                    buf[0] = 65
                    buf[1] = 66
                    buf[2] = 65
                    buf[3] = 67
                    let cnt = bytes.count_byte(buf, 65)
                    io.println(cnt)
                }
            }
            "#,
        )
        .unwrap();

        let (prog, diags) = load_program_with_imports(&entry).unwrap();
        assert!(diags.is_empty(), "load diags: {diags:?}");
        let sema_diags = check_program("app.zev", &prog);
        assert!(sema_diags.is_empty(), "sema diags: {sema_diags:?}");

        let out_bin = dir.join("app_std_bin");
        compile_to_native(&prog, &out_bin, false).expect("std build failed");
        let output = Command::new(&out_bin).output().unwrap();
        let _ = fs::remove_dir_all(&dir);

        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "100\n6\n2");
    }

    #[test]
    fn builds_shared_static_lib_and_c_header() {
        let src = r#"
        @repr("c")
        pub struct Vec2 {
            pub x: i32
            pub y: i32
        }

        pub fn dot(a: Vec2, b: Vec2) -> i32 {
            return a.x * b.x + a.y * b.y
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("vecmath.zev", &prog);
        assert!(diags.is_empty(), "sema errors: {diags:?}");

        let dir = std::env::temp_dir().join(format!("zev_lib_test_{}", std::process::id()));
        let art = compile_lib_with_options(
            &prog,
            &dir,
            "vecmath",
            &BuildOptions {
                release: true,
                ..Default::default()
            },
        )
        .expect("lib build failed");

        assert!(art.shared_lib.exists());
        assert!(art.static_lib.exists());
        assert!(art.header.exists());

        let c_caller = dir.join("caller.c");
        fs::write(
            &c_caller,
            r#"#include <stdio.h>
#include "vecmath.h"
int main(void) {
    Vec2 a = { .x = 3, .y = 4 };
    Vec2 b = { .x = 5, .y = 6 };
    printf("%d\n", dot(a, b));
    return 0;
}
"#,
        )
        .unwrap();

        let caller_bin = dir.join("caller");
        let cc = if Command::new("clang").arg("--version").output().is_ok() {
            "clang"
        } else {
            "cc"
        };
        let status = Command::new(cc)
            .arg(&c_caller)
            .arg(&art.static_lib)
            .arg("-I")
            .arg(&dir)
            .arg("-o")
            .arg(&caller_bin)
            .status()
            .unwrap();
        assert!(status.success());

        let out = Command::new(&caller_bin).output().unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "39");
    }

    #[test]
    fn builds_and_runs_generics_monomorphization() {
        let src = r#"
        use std.io

        struct Box<T> {
            val: T
        }

        impl Box<T> {
            pub fn new(v: T) -> Self {
                return Box<T> { val: v }
            }

            pub fn get(self) -> T {
                return self.val
            }
        }

        struct Pair<A, B> {
            first: A
            second: B
        }

        fn pick_max<T>(a: T, b: T) -> T {
            if a > b {
                return a
            }
            return b
        }

        fn wrap_max<T>(a: T, b: T) -> Box<T> {
            let m = pick_max<T>(a, b)
            return Box<T>.new(m)
        }

        fn main() {
            let m1 = pick_max(12, 42)
            let m2 = pick_max<u64>(100, 77)
            let b = wrap_max<i32>(5, 19)
            let p = Pair<i32, bool> { first: b.get(), second: true }
            io.println(m1)
            io.println(m2)
            io.println(p.first)
            if p.second {
                io.println(1)
            }
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("generics.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let bin = std::env::temp_dir().join(format!("zev_generics_bin_{}", std::process::id()));
        compile_to_native(&prog, &bin, false).expect("generics build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "42\n100\n19\n1"
        );
    }

    #[test]
    fn parses_manifest_and_initializes_project() {
        let dir = std::env::temp_dir().join(format!("zev_init_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        manifest::init_project(&dir, "demo_app", false).expect("init failed");

        let found = manifest::discover_manifest(&dir.join("src"))
            .expect("discover failed")
            .expect("manifest should exist");
        assert_eq!(found.0, dir);
        assert_eq!(found.1.name, "demo_app");
        assert_eq!(found.1.entry, "src/main.zev");
        assert_eq!(found.1.kind, "bin");

        let parsed = manifest::parse_manifest(
            r#"
            # comment
            [package]
            name = "my_lib"
            version = "0.2.0"
            entry = "src/lib.zev"
            kind = "lib"

            [build]
            release = true
            libs = ["m", "pthread"]
            "#,
        )
        .expect("parse_manifest failed");
        assert_eq!(parsed.name, "my_lib");
        assert_eq!(parsed.kind, "lib");
        assert!(parsed.release);
        assert_eq!(parsed.libs, vec!["m", "pthread"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_and_runs_gpu_kernel_cpu_fallback() {
        let src = r#"
        use std.io

        @gpu
        fn scale_add(inp: DeviceSlice<i32>, mut out: DeviceSlice<i32>, factor: i32, n: usize) {
            let i = gpu.global_id()
            if i < n {
                out[i] = inp[i] * factor + 1
            }
        }

        fn main() {
            let dev = gpu.default_device()
            region r = Arena.new(4096) {
                var host_in = r.alloc<i32>(4)
                host_in[0] = 2
                host_in[1] = 4
                host_in[2] = 6
                host_in[3] = 8

                let d_in = dev.upload(host_in)
                var d_out = dev.alloc<i32>(4)
                dev.launch(scale_add, 4, d_in, mut d_out, 3, 4)
                let host_out = d_out.download(r)

                io.println(host_out[0])
                io.println(host_out[1])
                io.println(host_out[2])
                io.println(host_out[3])
            }
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("gpu_test.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let bin = std::env::temp_dir().join(format!("zev_gpu_bin_{}", std::process::id()));
        compile_to_native(&prog, &bin, false).expect("gpu build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "7\n13\n19\n25"
        );
    }

    #[test]
    fn builds_and_runs_trait_impl() {
        let src = r#"
        use std.io

        trait Area {
            fn area(self) -> i32
            fn perimeter(self) -> i32
        }

        struct Rect {
            w: i32
            h: i32
        }

        impl Area for Rect {
            pub fn area(self) -> i32 {
                return self.w * self.h
            }

            pub fn perimeter(self) -> i32 {
                return 2 * (self.w + self.h)
            }
        }

        fn main() {
            let r = Rect { w: 4, h: 7 }
            io.println(r.area())
            io.println(r.perimeter())
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("trait_ok.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let bin = std::env::temp_dir().join(format!("zev_trait_bin_{}", std::process::id()));
        compile_to_native(&prog, &bin, false).expect("trait build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "28\n22");
    }

    #[test]
    fn rejects_incomplete_trait_impl() {
        let src = r#"
        trait Area {
            fn area(self) -> i32
            fn perimeter(self) -> i32
        }

        struct Rect {
            w: i32
            h: i32
        }

        impl Area for Rect {
            pub fn area(self) -> i32 {
                return self.w * self.h
            }
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("trait_err.zev", &prog);
        assert!(
            diags.iter().any(|d| d.code == "E0402"),
            "expected E0402 missing_trait_method, got {diags:?}"
        );
    }

    #[test]
    fn builds_and_runs_npu_tensor_matmul_and_relu() {
        let src = r#"
        use std.io

        @npu
        fn linear_relu(a: Tensor<i32, 2, 2>, b: Tensor<i32, 2, 2>) -> Tensor<i32, 2, 2> {
            let p = npu.matmul(a, b)
            return npu.relu(p)
        }

        fn main() {
            region r = Arena.new(4096) {
                var sa = r.alloc<i32>(4)
                sa[0] = 1
                sa[1] = -2
                sa[2] = 3
                sa[3] = 4

                var sb = r.alloc<i32>(4)
                sb[0] = 2
                sb[1] = 0
                sb[2] = 3
                sb[3] = -1

                let a = Tensor<i32, 2, 2>.from_slice(sa)
                let b = Tensor<i32, 2, 2>.from_slice(sb)
                let out = linear_relu(a, b)

                io.println(out.rows())
                io.println(out.cols())
                io.println(out[0])
                io.println(out[1])
                io.println(out[2])
                io.println(out[3])
            }
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("npu_test.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let bin = std::env::temp_dir().join(format!("zev_npu_bin_{}", std::process::id()));
        compile_to_native(&prog, &bin, false).expect("npu build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "2\n2\n0\n2\n18\n0"
        );
    }

    #[test]
    fn builds_and_runs_generic_trait_bound() {
        let src = r#"
        use std.io

        trait Area {
            fn area(self) -> i32
        }

        struct Square {
            side: i32
        }

        impl Area for Square {
            pub fn area(self) -> i32 {
                return self.side * self.side
            }
        }

        fn double_area<T: Area>(shape: T) -> i32 {
            return shape.area() * 2
        }

        fn main() {
            let s = Square { side: 5 }
            io.println(double_area(s))
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("trait_bound_ok.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let bin = std::env::temp_dir().join(format!("zev_tbound_bin_{}", std::process::id()));
        compile_to_native(&prog, &bin, false).expect("trait bound build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "50");
    }

    #[test]
    fn rejects_unsatisfied_trait_bound() {
        let src = r#"
        trait Area {
            fn area(self) -> i32
        }

        struct Point {
            x: i32
            y: i32
        }

        fn double_area<T: Area>(shape: T) -> i32 {
            return shape.area() * 2
        }

        fn main() {
            let p = Point { x: 1, y: 2 }
            let _ = double_area<Point>(p)
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("trait_bound_err.zev", &prog);
        assert!(
            diags.iter().any(|d| d.code == "E0404"),
            "expected E0404 trait_bound_not_satisfied, got {diags:?}"
        );
    }

    #[test]
    fn generates_markdown_docs_and_runs_bench() {
        let src = r#"
        /// Computes square of x.
        pub fn sq(x: i32) -> i32 {
            return x * x
        }

        @bench
        fn bench_sq() {
            let _ = sq(12)
        }
        "#;
        let prog = parse_ok(src);
        let md = docgen::render_markdown_docs("math_demo.zev", &prog);
        assert!(md.contains("## `fn sq(x: i32) -> i32`"));
        assert!(md.contains("Computes square of x."));

        let bin = std::env::temp_dir().join(format!("zev_bench_ut_{}", std::process::id()));
        let names = compile_benches_to_native(&prog, &bin).expect("bench compile failed");
        assert_eq!(names, vec!["bench_sq"]);
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("bench bench_sq ..."), "stdout: {stdout}");
    }

    #[test]
    fn resolves_manifest_path_dependencies() {
        let base = std::env::temp_dir().join(format!("zev_deps_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let lib_dir = base.join("mylib");
        let app_dir = base.join("myapp");
        manifest::init_project(&lib_dir, "mylib", true).unwrap();
        manifest::init_project(&app_dir, "myapp", false).unwrap();

        fs::write(
            app_dir.join("zev.toml"),
            r#"
[package]
name = "myapp"
version = "0.1.0"
entry = "src/main.zev"
kind = "bin"

[dependencies]
mylib = { path = "../mylib" }
"#,
        )
        .unwrap();
        fs::write(
            app_dir.join("src/main.zev"),
            r#"
use std.io
use mylib

fn main() {
    let p = Pair { a: 20, b: 22 }
    io.println(add_pair(p))
}
"#,
        )
        .unwrap();

        let (root, man) = manifest::discover_manifest(&app_dir).unwrap().unwrap();
        let deps = manifest::resolve_dependencies(&root, &man).unwrap();
        let (prog, diags) = load_program_with_deps(&root.join(&man.entry), &deps).unwrap();
        assert!(diags.is_empty(), "load diags: {diags:?}");
        let sema_diags = check_program("main.zev", &prog);
        assert!(sema_diags.is_empty(), "sema diags: {sema_diags:?}");

        let bin = base.join("myapp_bin");
        compile_to_native(&prog, &bin, false).expect("dep build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_dir_all(&base);
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
    }

    #[test]
    fn builds_and_runs_closures_with_captures() {
        let src = r#"
        use std.io

        fn main() {
            let factor = 3
            let offset = 7
            let transform = |x: i32| -> i32 {
                return x * factor + offset
            }
            let a = transform(10)
            let b = transform(4)
            io.println(a)
            io.println(b)
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("closure_test.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let bin = std::env::temp_dir().join(format!("zev_closure_bin_{}", std::process::id()));
        compile_to_native(&prog, &bin, false).expect("closure build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "37\n19");
    }

    #[test]
    fn builds_and_runs_direct_llvm_ir_backend() {
        let src = r#"
        use std.io

        fn fib(n: i32) -> i32 {
            if n <= 1 {
                return n
            }
            var a = 0
            var b = 1
            var i = 2
            while i <= n {
                let next = a + b
                a = b
                b = next
                i = i + 1
            }
            return b
        }

        fn main() {
            io.println(fib(10))
            io.println("llvm_ok")
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("llvm_test.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let dir = std::env::temp_dir().join(format!("zev_llvm_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ll_path = dir.join("out.ll");
        let bin_path = dir.join("out_bin");

        compile_with_options(
            &prog,
            &ll_path,
            &BuildOptions {
                emit_llvm_only: true,
                ..Default::default()
            },
        )
        .expect("emit-llvm failed");

        let status = Command::new("clang")
            .arg("-O3")
            .arg("-x")
            .arg("ir")
            .arg(&ll_path)
            .arg("-o")
            .arg(&bin_path)
            .status()
            .unwrap();
        assert!(status.success(), "clang failed to compile .ll");

        let out = Command::new(&bin_path).output().unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "55\nllvm_ok");
    }

    #[test]
    fn builds_and_runs_llvm_unsigned_and_float() {
        let src = r#"
        use std.io

        fn main() {
            let x: u64 = 0x9e3779b97f4a7c15
            let shifted = x >> 12
            let f = 3.5 * 2.0 + 1.5
            io.println(shifted)
            io.println(f)
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("llvm_uf.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let bin = std::env::temp_dir().join(format!("zev_llvm_uf_{}", std::process::id()));
        compile_with_options(
            &prog,
            &bin,
            &BuildOptions {
                use_llvm: true,
                release: true,
                ..Default::default()
            },
        )
        .expect("llvm build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "2783377641436327\n8.5"
        );
    }

    #[test]
    fn builds_and_runs_tuples_and_destructuring() {
        let src = r#"
        use std.io

        fn swap_pair(a: i32, b: i32) -> (i32, i32) {
            return (b, a)
        }

        fn main() {
            let (x, y) = swap_pair(10, 20)
            let ((nested, _), flag) = ((x + 1, 999), true)
            io.println(x)
            io.println(y)
            io.println(nested)
            if flag {
                io.println(99)
            }
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("tuple_test.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let bin = std::env::temp_dir().join(format!("zev_tuple_bin_{}", std::process::id()));
        compile_to_native(&prog, &bin, false).expect("tuple build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "20\n10\n21\n99"
        );
    }

    #[test]
    fn builds_and_runs_llvm_structs() {
        let src = r#"
        use std.io

        struct Vec2 {
            x: i32
            y: i32
        }

        fn dot(a: Vec2, b: Vec2) -> i32 {
            return a.x * b.x + a.y * b.y
        }

        fn main() {
            let a = Vec2 { x: 3, y: 4 }
            let b = Vec2 { x: 5, y: 6 }
            io.println(dot(a, b))
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("llvm_struct.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let bin = std::env::temp_dir().join(format!("zev_llvm_struct_{}", std::process::id()));
        compile_with_options(
            &prog,
            &bin,
            &BuildOptions {
                use_llvm: true,
                release: true,
                ..Default::default()
            },
        )
        .expect("llvm struct build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "39");
    }

    #[test]
    fn builds_and_runs_higher_order_fn_params() {
        let src = r#"
        use std.io

        fn apply_twice(x: i32, f: fn(i32) -> i32) -> i32 {
            return f(f(x))
        }

        fn main() {
            let offset = 3
            let add_off = |v: i32| -> i32 {
                return v + offset
            }
            let r1 = apply_twice(10, add_off)
            let r2 = apply_twice(5, |v: i32| -> i32 { return v * 2 })
            io.println(r1)
            io.println(r2)
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("hof_test.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let bin = std::env::temp_dir().join(format!("zev_hof_bin_{}", std::process::id()));
        compile_to_native(&prog, &bin, false).expect("hof build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "16\n20");
    }

    #[test]
    fn rejects_trait_method_type_mismatch() {
        let src = r#"
        trait Scale {
            fn scale(self, factor: i32) -> i32
        }

        struct Boxed {
            v: i32
        }

        impl Scale for Boxed {
            pub fn scale(self, factor: bool) -> i32 {
                return self.v
            }
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("trait_sig_err.zev", &prog);
        assert!(
            diags.iter().any(|d| d.code == "E0403"),
            "expected E0403 trait_signature_mismatch, got {diags:?}"
        );
    }

    #[test]
    fn builds_and_runs_returning_closure_and_struct_fn_field() {
        let src = r#"
        use std.io

        struct Handler {
            cb: fn(i32) -> i32
        }

        fn make_adder(k: i32) -> fn(i32) -> i32 {
            return |x: i32| -> i32 {
                return x + k
            }
        }

        fn main() {
            let add5 = make_adder(5)
            let h = Handler { cb: make_adder(10) }
            io.println(add5(7))
            io.println(h.cb(7))
        }
        "#;
        let prog = parse_ok(src);
        let diags = check_program("ret_closure.zev", &prog);
        assert!(diags.is_empty(), "sema diags: {diags:?}");

        let bin = std::env::temp_dir().join(format!("zev_ret_closure_{}", std::process::id()));
        compile_to_native(&prog, &bin, false).expect("ret closure build failed");
        let out = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "12\n17");
    }
}
