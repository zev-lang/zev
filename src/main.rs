use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use zev::diag::{ErrorFormat, render_diagnostics};
use zev::{
    CompileOptions, ObjectOptions, Target, check_file_with, check_file_with_mode,
    compile_file_with_flags_and_mode, compile_tests_file, write_executable,
};

struct TempFile(PathBuf);

impl TempFile {
    fn new(path: PathBuf) -> Self {
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn parse_target_or_exit(raw: &str) -> Target {
    Target::parse(raw).unwrap_or_else(|| {
        let valid: Vec<&str> = Target::all().iter().map(|t| t.name()).collect();
        eprintln!(
            "error: unknown target '{}' (supported: {})",
            raw,
            valid.join(", ")
        );
        process::exit(2);
    })
}

fn collect_zev_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == ".git" || name == "target" {
                continue;
            }
            collect_zev_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("zev") {
            out.push(p);
        }
    }
}

fn collect_project_zev_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect_zev_files(root, &mut out);
    out
}

fn read_manifest_entry(dir: &Path) -> Option<String> {
    if let Ok(m) = zev::manifest::Manifest::load(dir) {
        if let Some(p) = m.resolve_entry(dir) {
            return Some(p.to_string_lossy().to_string());
        }
        return None;
    }
    if dir.join("src/main.zev").exists() {
        return Some("src/main.zev".to_string());
    }
    if dir.join("src/lib.zev").exists() {
        return Some("src/lib.zev".to_string());
    }
    None
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        print_usage();
        process::exit(if args.is_empty() { 2 } else { 0 });
    }

    let cmd = args[0].as_str();
    if cmd == "--version" || cmd == "-V" {
        println!("zev {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if cmd == "upgrade" {
        if let Err(e) = run_installer(false) {
            eprintln!("error: {}", e);
            process::exit(1);
        }
        return;
    }
    if cmd == "uninstall" {
        if let Err(e) = run_installer(true) {
            eprintln!("error: {}", e);
            process::exit(1);
        }
        return;
    }
    if cmd == "lsp" {
        if let Err(e) = zev::lsp::run_stdio() {
            eprintln!("error: lsp failed: {}", e);
            process::exit(1);
        }
        return;
    }
    if cmd == "init" {
        let is_lib = args.iter().any(|a| a == "--lib");
        if let Err(e) = init_project(Path::new("."), is_lib) {
            eprintln!("error: failed to initialize project: {}", e);
            process::exit(1);
        }
        println!(
            "initialized Zev {} in current directory",
            if is_lib { "library" } else { "project" }
        );
        return;
    }
    if cmd == "doc" {
        let compact = args.iter().any(|a| a == "--compact");
        let as_json = args
            .iter()
            .any(|a| a == "--json" || a == "--error-format=json");
        let target_arg = args.iter().skip(1).find(|a| !a.starts_with('-'));
        let target_raw = if let Some(t) = target_arg {
            t.clone()
        } else if let Some(entry) = read_manifest_entry(Path::new(".")) {
            entry
        } else {
            eprintln!("error: missing doc target (e.g. zev doc std.json --compact)");
            process::exit(2);
        };
        match zev::doc::resolve_doc_target(&target_raw) {
            Ok((label, src)) => {
                let items = zev::doc::extract_docs(&src);
                if as_json {
                    println!("{}", zev::doc::render_docs_json(&label, &items));
                } else {
                    print!("{}", zev::doc::render_docs_human(&label, &items, compact));
                }
            }
            Err(e) => {
                eprintln!("error: {}", e);
                process::exit(1);
            }
        }
        return;
    }
    if cmd == "show" {
        let as_json = args
            .iter()
            .any(|a| a == "--json" || a == "--error-format=json");
        let sig_flag = args.iter().any(|a| a == "--sig");
        let callers_flag = args.iter().any(|a| a == "--callers");
        let want_sig = sig_flag || !callers_flag;
        let want_callers = callers_flag || !sig_flag;
        let mut positional = args.iter().skip(1).filter(|a| !a.starts_with('-'));
        let Some(sym) = positional.next() else {
            eprintln!("error: missing symbol name after 'show' (e.g. zev show --callers parse)");
            process::exit(2);
        };
        let path_arg = positional.next();
        let mut root_bufs: Vec<PathBuf> = Vec::new();
        if let Some(p) = path_arg {
            root_bufs.push(PathBuf::from(p));
        } else {
            for cand in [".", "../packages"] {
                let p = Path::new(cand);
                if p.exists() {
                    root_bufs.push(p.to_path_buf());
                }
            }
        }
        let root_refs: Vec<&Path> = root_bufs.iter().map(|p| p.as_path()).collect();
        let (defs, callers) = zev::doc::collect_show(&root_refs, sym, want_sig, want_callers);
        if as_json {
            println!("{}", zev::doc::render_show_json(sym, &defs, &callers));
        } else {
            print!(
                "{}",
                zev::doc::render_show_human(sym, &defs, &callers, want_sig, want_callers)
            );
        }
        return;
    }
    if cmd == "map" {
        let as_json = args
            .iter()
            .any(|a| a == "--json" || a == "--error-format=json");
        let query = args
            .iter()
            .skip(1)
            .find(|a| !a.starts_with('-'))
            .map(|s| s.as_str());
        let mut root_bufs: Vec<PathBuf> = Vec::new();
        for cand in [".", "std", "packages", "../packages"] {
            let p = Path::new(cand);
            if p.exists() && !root_bufs.iter().any(|r| r == p) {
                // Skip redundant std/packages when "." already contains them.
                if (cand == "std" || cand == "packages") && Path::new(".").exists() {
                    continue;
                }
                root_bufs.push(p.to_path_buf());
            }
        }
        let root_refs: Vec<&Path> = root_bufs.iter().map(|p| p.as_path()).collect();
        let hits = zev::doc::collect_map_hits(&root_refs, query, true);
        if as_json {
            println!("{}", zev::doc::render_map_json(&hits));
        } else {
            print!("{}", zev::doc::render_map_human(&hits));
        }
        return;
    }
    if cmd == "lock" {
        let dir = Path::new(".");
        let m = match zev::manifest::Manifest::load(dir) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {}", e);
                process::exit(1);
            }
        };
        if let Err(e) = m.check_sdk(env!("CARGO_PKG_VERSION")) {
            eprintln!("error: {}", e);
            process::exit(1);
        }
        if !m.workspace_members.is_empty() {
            let mut failed = false;
            for member in &m.workspace_members {
                let mdir = dir.join(member);
                let mm = match zev::manifest::Manifest::load(&mdir) {
                    Ok(mm) => mm,
                    Err(e) => {
                        eprintln!("error [{}]: {}", member, e);
                        failed = true;
                        continue;
                    }
                };
                if let Err(e) = mm.check_sdk(env!("CARGO_PKG_VERSION")) {
                    eprintln!("error [{}]: {}", member, e);
                    failed = true;
                    continue;
                }
                match zev::manifest::resolve_local_lock(&mdir, &mm) {
                    Ok(lf) => {
                        let rendered = lf.render();
                        if let Err(e) = fs::write(mdir.join("zev.lock"), &rendered) {
                            eprintln!("error [{}]: failed to write zev.lock: {}", member, e);
                            failed = true;
                        } else {
                            println!(
                                "locked {}: wrote zev.lock ({} package(s))",
                                member,
                                lf.packages.len()
                            );
                        }
                    }
                    Err(e) => {
                        eprintln!("error [{}]: {}", member, e);
                        failed = true;
                    }
                }
            }
            if failed {
                process::exit(1);
            }
            return;
        }
        match zev::manifest::resolve_local_lock(dir, &m) {
            Ok(lf) => {
                let rendered = lf.render();
                if let Err(e) = fs::write(dir.join("zev.lock"), &rendered) {
                    eprintln!("error: failed to write zev.lock: {}", e);
                    process::exit(1);
                }
                println!("wrote zev.lock ({} package(s))", lf.packages.len());
            }
            Err(e) => {
                eprintln!("error: {}", e);
                process::exit(1);
            }
        }
        return;
    }
    if cmd == "llms" {
        let full = args.iter().any(|a| a == "--full");
        print!("{}", zev::diag::zev_llms_doc(full));
        return;
    }
    if cmd == "explain" {
        let as_json = args
            .iter()
            .any(|a| a == "--json" || a == "--error-format=json");
        let Some(code) = args.iter().skip(1).find(|a| !a.starts_with('-')) else {
            eprintln!("error: missing diagnostic code after 'explain' (e.g. Z2001)");
            process::exit(2);
        };
        let norm = code.to_ascii_uppercase();
        let Some(ex) = zev::diag::explain_code(&norm) else {
            eprintln!("error: unknown diagnostic code '{}'", code);
            process::exit(2);
        };
        if as_json {
            println!("{}", ex.format_json());
        } else {
            print!("{}", ex.format_human());
        }
        return;
    }
    if cmd == "new" {
        let mut is_lib = false;
        let mut name_opt: Option<&str> = None;
        for arg in args.iter().skip(1) {
            if arg == "--lib" {
                is_lib = true;
            } else if arg.starts_with('-') {
                eprintln!("error: unknown flag '{}' for 'new'", arg);
                process::exit(2);
            } else if name_opt.is_none() {
                name_opt = Some(arg.as_str());
            } else {
                eprintln!("error: unexpected extra argument '{}'", arg);
                process::exit(2);
            }
        }
        let Some(name) = name_opt else {
            eprintln!("error: missing project directory after 'new'");
            print_usage();
            process::exit(2);
        };
        if let Err(e) = scaffold_project(Path::new(name), is_lib) {
            eprintln!("error: failed to create project '{}': {}", name, e);
            process::exit(1);
        }
        println!(
            "created Zev {} '{}'",
            if is_lib { "library" } else { "project" },
            name
        );
        if is_lib {
            println!("  cd {} && zev test", name);
        } else {
            println!("  cd {} && zev run", name);
        }
        return;
    }
    let mut file: Option<String> = None;
    let mut output: Option<PathBuf> = None;
    let mut emit_header: Option<PathBuf> = None;
    let mut dump_ir = false;
    let mut dump_asm = false;
    let mut release = false;
    let mut no_cache = false;
    let mut trace = false;
    let mut symbols = false;
    let mut emit_obj = false;
    let mut freestanding = false;
    let mut wasm_max_pages: Option<u32> = None;
    let mut fmt_stdout = false;
    let mut fmt_check = false;
    let mut error_format = ErrorFormat::Human;
    let mut target = Target::LinuxX86_64;
    let mut link_libs: Vec<String> = Vec::new();
    let mut linker: Option<String> = None;
    let mut run_args: Vec<String> = Vec::new();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {
                run_args.extend_from_slice(&args[i + 1..]);
                break;
            }
            "-o" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: missing path after -o");
                    process::exit(2);
                }
                output = Some(PathBuf::from(&args[i]));
            }
            "--emit-header" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: missing path after --emit-header");
                    process::exit(2);
                }
                emit_header = Some(PathBuf::from(&args[i]));
            }
            "--dump-ir" => dump_ir = true,
            "--dump-asm" => dump_asm = true,
            "--release" => release = true,
            "--no-cache" => no_cache = true,
            "--trace" => trace = true,
            "--symbols" => symbols = true,
            "--emit-obj" => emit_obj = true,
            "--freestanding" => {
                freestanding = true;
                emit_obj = true;
            }
            "--wasm-max-pages" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: missing page count after --wasm-max-pages");
                    process::exit(2);
                }
                match args[i].parse::<u32>() {
                    Ok(n) => wasm_max_pages = Some(n),
                    Err(_) => {
                        eprintln!(
                            "error: invalid page count '{}' for --wasm-max-pages",
                            args[i]
                        );
                        process::exit(2);
                    }
                }
            }
            flag if flag.starts_with("--wasm-max-pages=") => {
                let raw = &flag["--wasm-max-pages=".len()..];
                match raw.parse::<u32>() {
                    Ok(n) => wasm_max_pages = Some(n),
                    Err(_) => {
                        eprintln!("error: invalid page count '{}' for --wasm-max-pages", raw);
                        process::exit(2);
                    }
                }
            }
            "--link" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: missing library or object path after --link");
                    process::exit(2);
                }
                link_libs.push(args[i].clone());
            }
            "--linker" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: missing linker name after --linker");
                    process::exit(2);
                }
                linker = Some(args[i].clone());
            }
            "-w" | "--write" => fmt_stdout = false,
            "--stdout" => fmt_stdout = true,
            "--check" => fmt_check = true,
            "--json" | "--error-format=json" => error_format = ErrorFormat::Json,
            "--error-format=human" => error_format = ErrorFormat::Human,
            "--target" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: missing target triple after --target");
                    process::exit(2);
                }
                target = parse_target_or_exit(&args[i]);
            }
            flag if flag.starts_with("--target=") => {
                let raw = &flag["--target=".len()..];
                target = parse_target_or_exit(raw);
            }
            flag if flag.starts_with('-') => {
                eprintln!("error: unknown flag '{}'", flag);
                process::exit(2);
            }
            path => {
                if file.is_some() {
                    eprintln!("error: unexpected extra argument '{}'", path);
                    process::exit(2);
                }
                file = Some(path.to_string());
            }
        }
        i += 1;
    }

    let opts = CompileOptions {
        check_overflow: !release,
        optimize: true,
        target,
    };

    // For `check`, `test`, and `fmt` with no explicit path, operate on all .zev files in the project
    // (or across all `[workspace] members` when defined in `zev.toml`).
    if file.is_none() && matches!(cmd, "check" | "test" | "fmt") {
        let project_files = if let Some(members) = load_workspace_members(Path::new(".")) {
            let mut all = Vec::new();
            for mdir in members {
                if !mdir.is_dir() {
                    eprintln!(
                        "error: workspace member '{}' does not exist",
                        mdir.display()
                    );
                    process::exit(1);
                }
                all.extend(collect_project_zev_files(&mdir));
            }
            all
        } else {
            collect_project_zev_files(Path::new("."))
        };
        if project_files.is_empty() {
            eprintln!("error: no .zev files found in current directory");
            process::exit(2);
        }
        if cmd == "fmt" {
            let mut failed = false;
            let mut formatted_count = 0usize;
            for pf in &project_files {
                let pf_str = pf.display().to_string();
                let src = fs::read_to_string(pf).unwrap_or_default();
                let formatted = zev::fmt::format_source(&src);
                let normalized = src.replace("\r\n", "\n");
                if fmt_check {
                    if formatted != normalized {
                        eprintln!("format check failed: '{}'", pf_str);
                        failed = true;
                    }
                } else if fmt_stdout {
                    print!("{}", formatted);
                } else if formatted != normalized {
                    if let Err(e) = fs::write(pf, &formatted) {
                        eprintln!("error: failed to write '{}': {}", pf_str, e);
                        failed = true;
                    } else {
                        formatted_count += 1;
                    }
                }
            }
            if failed {
                process::exit(1);
            }
            if !fmt_check && !fmt_stdout {
                println!(
                    "formatted {} file(s) ({} changed)",
                    project_files.len(),
                    formatted_count
                );
            }
            return;
        }
        if cmd == "check" {
            let mut had_err = false;
            for pf in &project_files {
                let pf_str = pf.display().to_string();
                let src = fs::read_to_string(pf).unwrap_or_default();
                if !dump_ir && emit_header.is_none() {
                    match zev::check_file_cached(pf, opts) {
                        Ok(true) => continue,
                        Ok(false) => {
                            let warns = zev::collect_warnings_file(pf);
                            if !warns.is_empty() {
                                eprint!(
                                    "{}",
                                    render_diagnostics(&warns, &pf_str, &src, error_format)
                                );
                            }
                        }
                        Err(diags) => {
                            eprintln!(
                                "{}",
                                render_diagnostics(&diags, &pf_str, &src, error_format)
                            );
                            had_err = true;
                        }
                    }
                    continue;
                }
                match check_file_with(pf, opts) {
                    Ok(ir) => {
                        let warns = zev::collect_warnings_file(pf);
                        if !warns.is_empty() {
                            eprint!(
                                "{}",
                                render_diagnostics(&warns, &pf_str, &src, error_format)
                            );
                        }
                        if dump_ir {
                            print!("{}", ir);
                        }
                    }
                    Err(diags) => {
                        eprintln!(
                            "{}",
                            render_diagnostics(&diags, &pf_str, &src, error_format)
                        );
                        had_err = true;
                    }
                }
            }
            if had_err {
                process::exit(1);
            }
            if error_format == ErrorFormat::Json {
                println!("[]");
            }
            return;
        }
        // `cmd == "test"` falls through with `file = Some(".")` (or runs workspace members directly).
        if cmd == "test"
            && let Some(members) = load_workspace_members(Path::new("."))
        {
            if !opts.target.can_run_on_host() {
                eprintln!(
                    "error: built '{}' test binaries cannot execute on host OS '{}'",
                    opts.target,
                    std::env::consts::OS
                );
                process::exit(1);
            }
            let mut passed = 0usize;
            let mut failed = 0usize;
            let mut seen_tests = std::collections::HashSet::new();
            let mut all_tests = Vec::new();
            for tf in &project_files {
                match compile_tests_file(tf, opts) {
                    Ok(ts) => {
                        for t in ts {
                            if seen_tests.insert(t.name.clone()) {
                                all_tests.push(t);
                            }
                        }
                    }
                    Err(diags) => {
                        let tf_str = tf.display().to_string();
                        let tf_src = fs::read_to_string(tf).unwrap_or_default();
                        eprintln!(
                            "{}",
                            render_diagnostics(&diags, &tf_str, &tf_src, error_format)
                        );
                        process::exit(1);
                    }
                }
            }
            let _ = members;
            if all_tests.is_empty() {
                if error_format == ErrorFormat::Json {
                    println!("{{\"passed\":0,\"failed\":0,\"tests\":[]}}");
                } else {
                    println!("running 0 tests");
                }
                return;
            }
            if error_format == ErrorFormat::Human {
                println!("running {} test(s)", all_tests.len());
            }
            for (idx, t) in all_tests.iter().enumerate() {
                let tmp = TempFile::new(env::temp_dir().join(format!(
                    "zev_ws_test_{}_{}",
                    process::id(),
                    idx
                )));
                if let Err(e) = write_executable(tmp.path(), &t.bytes) {
                    eprintln!("error: failed to write temp test binary: {}", e);
                    process::exit(1);
                }
                let ok = Command::new(tmp.path())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if ok {
                    passed += 1;
                    if error_format == ErrorFormat::Human {
                        println!("  test {} ... ok", t.name);
                    }
                } else {
                    failed += 1;
                    if error_format == ErrorFormat::Human {
                        println!("  test {} ... FAILED", t.name);
                    }
                }
            }
            if error_format == ErrorFormat::Json {
                println!("{{\"passed\":{},\"failed\":{}}}", passed, failed);
            } else {
                println!("test result: {} passed; {} failed", passed, failed);
            }
            if failed > 0 {
                process::exit(1);
            }
            return;
        }
    }

    let file_path = file
        .or_else(|| {
            if cmd == "test" {
                Some(".".to_string())
            } else {
                read_manifest_entry(Path::new("."))
            }
        })
        .unwrap_or_else(|| {
            eprintln!("error: missing input .zev file (and no src/main.zev or src/lib.zev found)");
            print_usage();
            process::exit(2);
        });

    let path = Path::new(&file_path);
    if matches!(cmd, "check" | "build" | "run" | "test") {
        enforce_enclosing_sdk(path);
    }
    let source = fs::read_to_string(path).unwrap_or_default();

    match cmd {
        "check" => {
            if !freestanding && !dump_ir && emit_header.is_none() {
                match zev::check_file_cached(path, opts) {
                    Ok(hit) => {
                        if !hit {
                            let warns = zev::collect_warnings_file(path);
                            if !warns.is_empty() {
                                eprint!(
                                    "{}",
                                    render_diagnostics(&warns, &file_path, &source, error_format)
                                );
                            } else if error_format == ErrorFormat::Json {
                                println!("[]");
                            }
                        } else if error_format == ErrorFormat::Json {
                            println!("[]");
                        }
                    }
                    Err(diags) => {
                        eprintln!(
                            "{}",
                            render_diagnostics(&diags, &file_path, &source, error_format)
                        );
                        process::exit(1);
                    }
                }
                return;
            }
            match check_file_with_mode(path, opts, freestanding) {
                Ok(ir) => {
                    if let Some(ref hpath) = emit_header {
                        match zev::emit_c_header_file(path) {
                            Ok(hdr) => {
                                if let Some(parent) = hpath.parent()
                                    && !parent.as_os_str().is_empty()
                                {
                                    let _ = fs::create_dir_all(parent);
                                }
                                if let Err(e) = fs::write(hpath, hdr) {
                                    eprintln!(
                                        "error: failed to write '{}': {}",
                                        hpath.display(),
                                        e
                                    );
                                    process::exit(1);
                                }
                            }
                            Err(diags) => {
                                eprintln!(
                                    "{}",
                                    render_diagnostics(&diags, &file_path, &source, error_format)
                                );
                                process::exit(1);
                            }
                        }
                    }
                    let warns = zev::collect_warnings_file(path);
                    if !warns.is_empty() {
                        eprint!(
                            "{}",
                            render_diagnostics(&warns, &file_path, &source, error_format)
                        );
                    }
                    if dump_ir {
                        print!("{}", ir);
                    } else if error_format == ErrorFormat::Json && warns.is_empty() {
                        println!("[]");
                    }
                }
                Err(diags) => {
                    eprintln!(
                        "{}",
                        render_diagnostics(&diags, &file_path, &source, error_format)
                    );
                    process::exit(1);
                }
            }
        }
        "build" => {
            let mode = ObjectOptions {
                emit_obj,
                freestanding,
                wasm_max_pages,
            };
            match compile_file_with_flags_and_mode(path, opts, trace, symbols, mode) {
                Ok(bin) => {
                    maybe_update_lockfile(path);
                    if let Some(ref hpath) = emit_header {
                        match zev::emit_c_header_file(path) {
                            Ok(hdr) => {
                                if let Some(parent) = hpath.parent()
                                    && !parent.as_os_str().is_empty()
                                {
                                    let _ = fs::create_dir_all(parent);
                                }
                                if let Err(e) = fs::write(hpath, hdr) {
                                    eprintln!(
                                        "error: failed to write '{}': {}",
                                        hpath.display(),
                                        e
                                    );
                                    process::exit(1);
                                }
                            }
                            Err(diags) => {
                                eprintln!(
                                    "{}",
                                    render_diagnostics(&diags, &file_path, &source, error_format)
                                );
                                process::exit(1);
                            }
                        }
                    }
                    if dump_ir {
                        print!("{}", bin.ir);
                    }
                    if dump_asm {
                        print_asm_dump(&bin.code, bin.entry_offset);
                    }
                    let out_path = output.unwrap_or_else(|| {
                        let base = default_out_path(&file_path);
                        if bin.is_object && (mode.emit_obj || mode.freestanding) {
                            let ext = if target == Target::WindowsX86_64 {
                                "obj"
                            } else {
                                "o"
                            };
                            base.with_extension(ext)
                        } else {
                            base
                        }
                    });
                    if let Some(parent) = out_path.parent()
                        && !parent.as_os_str().is_empty()
                    {
                        let _ = fs::create_dir_all(parent);
                    }
                    if bin.is_object && (mode.emit_obj || mode.freestanding) {
                        if let Err(e) = fs::write(&out_path, &bin.bytes) {
                            eprintln!("error: failed to write '{}': {}", out_path.display(), e);
                            process::exit(1);
                        }
                    } else if bin.is_object {
                        if let Err(e) = link_with_native(
                            path,
                            &bin.bytes,
                            &out_path,
                            &link_libs,
                            linker.as_deref(),
                            release,
                        ) {
                            eprintln!("error: {}", e);
                            process::exit(1);
                        }
                    } else if let Err(e) = write_executable(&out_path, &bin.bytes) {
                        eprintln!("error: failed to write '{}': {}", out_path.display(), e);
                        process::exit(1);
                    }
                }
                Err(diags) => {
                    eprintln!(
                        "{}",
                        render_diagnostics(&diags, &file_path, &source, error_format)
                    );
                    process::exit(1);
                }
            }
        }
        "run" => match compile_file_with_flags_and_mode(
            path,
            opts,
            trace,
            symbols,
            ObjectOptions::default(),
        ) {
            Ok(bin) => {
                if dump_ir {
                    print!("{}", bin.ir);
                }
                if dump_asm {
                    print_asm_dump(&bin.code, bin.entry_offset);
                }
                if !opts.target.can_run_on_host() {
                    eprintln!(
                        "error: built '{}' binary cannot execute on host OS '{}'",
                        opts.target,
                        std::env::consts::OS
                    );
                    process::exit(1);
                }
                let tmp = TempFile::new(env::temp_dir().join(format!("zev_run_{}", process::id())));
                if bin.is_object {
                    if let Err(e) = link_with_native(
                        path,
                        &bin.bytes,
                        tmp.path(),
                        &link_libs,
                        linker.as_deref(),
                        release,
                    ) {
                        eprintln!("error: {}", e);
                        drop(tmp);
                        process::exit(1);
                    }
                } else if let Err(e) = write_executable(tmp.path(), &bin.bytes) {
                    eprintln!("error: failed to write temp binary: {}", e);
                    drop(tmp);
                    process::exit(1);
                }
                let status = Command::new(tmp.path()).args(&run_args).status();
                drop(tmp);
                match status {
                    Ok(st) => process::exit(st.code().unwrap_or(1)),
                    Err(e) => {
                        eprintln!("error: failed to run binary: {}", e);
                        process::exit(1);
                    }
                }
            }
            Err(diags) => {
                eprintln!(
                    "{}",
                    render_diagnostics(&diags, &file_path, &source, error_format)
                );
                process::exit(1);
            }
        },
        "test" => {
            let test_files: Vec<PathBuf> = if path.is_dir() {
                let mut found = Vec::new();
                collect_zev_files(path, &mut found);
                found
            } else {
                vec![path.to_path_buf()]
            };
            if !opts.target.can_run_on_host() {
                eprintln!(
                    "error: built '{}' test binaries cannot execute on host OS '{}'",
                    opts.target,
                    std::env::consts::OS
                );
                process::exit(1);
            }
            let mut passed = 0usize;
            let mut failed = 0usize;
            let mut skipped_files = 0usize;
            let mut json_items: Vec<String> = Vec::new();
            let mut seen_tests = std::collections::HashSet::new();
            let mut all_tests: Vec<(usize, zev::CompiledTest)> = Vec::new();
            let mut file_stats: Vec<(PathBuf, usize, usize)> = Vec::new(); // (path, total, failures)
            let use_test_cache = !no_cache && run_args.is_empty();
            for tf in &test_files {
                if use_test_cache && zev::cache::is_ns_cached("test_cache_v1", tf, opts) {
                    skipped_files += 1;
                    continue;
                }
                match compile_tests_file(tf, opts) {
                    Ok(ts) => {
                        let fidx = file_stats.len();
                        let mut count = 0usize;
                        for t in ts {
                            if seen_tests.insert(t.name.clone()) {
                                all_tests.push((fidx, t));
                                count += 1;
                            }
                        }
                        file_stats.push((tf.clone(), count, 0));
                    }
                    Err(diags) => {
                        let tf_str = tf.display().to_string();
                        let tf_src = fs::read_to_string(tf).unwrap_or_default();
                        eprintln!(
                            "{}",
                            render_diagnostics(&diags, &tf_str, &tf_src, error_format)
                        );
                        process::exit(1);
                    }
                }
            }
            if all_tests.is_empty() {
                if error_format == ErrorFormat::Json {
                    println!("{{\"passed\":0,\"failed\":0,\"tests\":[]}}");
                } else if skipped_files > 0 {
                    println!(
                        "running 0 tests ({} unchanged file(s) cached)",
                        skipped_files
                    );
                } else {
                    println!("running 0 tests");
                }
                return;
            }
            if error_format == ErrorFormat::Human {
                if skipped_files > 0 {
                    println!(
                        "running {} test(s) ({} unchanged file(s) cached)",
                        all_tests.len(),
                        skipped_files
                    );
                } else {
                    println!("running {} test(s)", all_tests.len());
                }
            }
            for (idx, (fidx, t)) in all_tests.iter().enumerate() {
                let tmp = TempFile::new(env::temp_dir().join(format!(
                    "zev_test_{}_{}",
                    process::id(),
                    idx
                )));
                if let Err(e) = write_executable(tmp.path(), &t.bytes) {
                    eprintln!("error: failed to write test binary: {}", e);
                    drop(tmp);
                    process::exit(1);
                }
                let status = Command::new(tmp.path()).args(&run_args).status();
                drop(tmp);
                let ok = matches!(status, Ok(st) if st.success());
                if ok {
                    passed += 1;
                } else {
                    failed += 1;
                    file_stats[*fidx].2 += 1;
                }
                if error_format == ErrorFormat::Json {
                    json_items.push(format!("{{\"name\":\"{}\",\"ok\":{}}}", t.name, ok));
                } else if ok {
                    println!("  test {} ... ok", t.name);
                } else {
                    println!("  test {} ... FAILED", t.name);
                }
            }
            if use_test_cache {
                for (tf, total, fails) in &file_stats {
                    if *total > 0 && *fails == 0 {
                        let deps = zev::test_dep_files(tf);
                        zev::cache::store_ns_cache("test_cache_v1", tf, opts, &deps);
                    }
                }
            }
            if error_format == ErrorFormat::Json {
                println!(
                    "{{\"passed\":{},\"failed\":{},\"tests\":[{}]}}",
                    passed,
                    failed,
                    json_items.join(",")
                );
            } else {
                println!("test result: {} passed; {} failed", passed, failed);
            }
            if failed > 0 {
                process::exit(1);
            }
        }
        "fmt" => {
            let formatted = zev::fmt::format_source(&source);
            let normalized = source.replace("\r\n", "\n");
            if fmt_check {
                if formatted != normalized {
                    eprintln!("format check failed: '{}'", file_path);
                    process::exit(1);
                }
            } else if fmt_stdout {
                print!("{}", formatted);
            } else if formatted != normalized
                && let Err(e) = fs::write(path, &formatted)
            {
                eprintln!("error: failed to write '{}': {}", file_path, e);
                process::exit(1);
            }
        }
        other => {
            eprintln!("error: unknown command '{}'", other);
            print_usage();
            process::exit(2);
        }
    }
}

fn print_asm_dump(code: &[u8], entry_offset: usize) {
    println!(
        "text+rodata: {} bytes (entry offset: 0x{:x})",
        code.len(),
        entry_offset
    );
    for (i, chunk) in code.chunks(16).enumerate() {
        print!("  {:04x}:", i * 16);
        for b in chunk {
            print!(" {:02x}", b);
        }
        println!();
    }
}

fn default_out_path(input: &str) -> PathBuf {
    let p = Path::new(input);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("a.out");
    PathBuf::from("build").join(stem)
}

fn enforce_enclosing_sdk(source_path: &Path) {
    let abs = fs::canonicalize(source_path).unwrap_or_else(|_| source_path.to_path_buf());
    let start = if abs.is_dir() {
        Some(abs.as_path())
    } else {
        abs.parent()
    };
    let mut dir = start;
    while let Some(d) = dir {
        if d.join("zev.toml").is_file() {
            if let Ok(m) = zev::manifest::Manifest::load(d)
                && let Err(e) = m.check_sdk(env!("CARGO_PKG_VERSION"))
            {
                eprintln!("error: {}", e);
                process::exit(1);
            }
            return;
        }
        dir = d.parent();
    }
}

fn find_enclosing_manifest(source_path: &Path) -> Option<(PathBuf, zev::manifest::Manifest)> {
    let abs = fs::canonicalize(source_path).unwrap_or_else(|_| source_path.to_path_buf());
    let mut dir = abs.parent();
    while let Some(d) = dir {
        let manifest_path = d.join("zev.toml");
        if manifest_path.is_file() {
            let m = zev::manifest::Manifest::load(d).ok()?;
            return Some((d.to_path_buf(), m));
        }
        dir = d.parent();
    }
    None
}

/// Auto-update `zev.lock` next to the enclosing `zev.toml` when `[dependencies]` are declared.
fn maybe_update_lockfile(source_path: &Path) {
    if let Some((d, m)) = find_enclosing_manifest(source_path)
        && !m.dependencies.is_empty()
        && let Ok(lf) = zev::manifest::resolve_local_lock(&d, &m)
    {
        let _ = fs::write(d.join("zev.lock"), lf.render());
    }
}

fn compile_native_sources(
    manifest_dir: &Path,
    native: &zev::manifest::NativeSpec,
    release: bool,
) -> Result<(Vec<TempFile>, Vec<String>), String> {
    if native.has_inputs() && !native.allow_ffi {
        return Err(
            "native build requires 'allow_ffi = true' in [native] section of zev.toml".to_string(),
        );
    }
    let mut objs = Vec::with_capacity(native.c_sources.len());
    let mut extra_links = Vec::with_capacity(native.c_sources.len() + native.libs.len());
    for (idx, rel_c) in native.c_sources.iter().enumerate() {
        let src_path = manifest_dir.join(rel_c);
        let obj_tmp =
            TempFile::new(env::temp_dir().join(format!("zev_native_{}_{}.o", process::id(), idx)));
        let mut cmd = Command::new("cc");
        cmd.arg("-c");
        if release {
            cmd.arg("-O2");
        }
        for inc in &native.include_dirs {
            cmd.arg(format!("-I{}", manifest_dir.join(inc).display()));
        }
        cmd.arg(&src_path).arg("-o").arg(obj_tmp.path());
        let output = cmd
            .output()
            .map_err(|e| format!("failed to invoke 'cc' for '{}': {}", src_path.display(), e))?;
        if !output.status.success() {
            return Err(format!(
                "failed to compile native C source '{}':\n{}",
                src_path.display(),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        extra_links.push(obj_tmp.path().display().to_string());
        objs.push(obj_tmp);
    }
    for lib in &native.libs {
        if lib.ends_with(".o")
            || lib.ends_with(".a")
            || lib.ends_with(".so")
            || lib.ends_with(".dylib")
            || lib.contains('/')
        {
            extra_links.push(manifest_dir.join(lib).display().to_string());
        } else {
            extra_links.push(lib.clone());
        }
    }
    Ok((objs, extra_links))
}

fn link_with_native(
    source_path: &Path,
    obj_bytes: &[u8],
    out_path: &Path,
    cli_link_libs: &[String],
    linker: Option<&str>,
    release: bool,
) -> Result<(), String> {
    let (_native_objs, mut merged_libs) =
        if let Some((dir, m)) = find_enclosing_manifest(source_path) {
            if m.native.has_inputs() {
                compile_native_sources(&dir, &m.native, release)?
            } else {
                (Vec::new(), Vec::new())
            }
        } else {
            (Vec::new(), Vec::new())
        };
    merged_libs.extend_from_slice(cli_link_libs);
    link_object(obj_bytes, out_path, &merged_libs, linker)
}

fn link_object(
    obj_bytes: &[u8],
    out_path: &Path,
    link_libs: &[String],
    linker: Option<&str>,
) -> Result<(), String> {
    let obj_path = TempFile::new(env::temp_dir().join(format!("zev_obj_{}.o", process::id())));
    fs::write(obj_path.path(), obj_bytes).map_err(|e| {
        format!(
            "failed to write temp object '{}': {}",
            obj_path.path().display(),
            e
        )
    })?;
    let mut cmd = Command::new("cc");
    if let Some(ld) = linker {
        cmd.arg(format!("-fuse-ld={}", ld));
    }
    cmd.arg("-no-pie")
        .arg(obj_path.path())
        .arg("-o")
        .arg(out_path);
    for lib in link_libs {
        if lib.ends_with(".o")
            || lib.ends_with(".a")
            || lib.ends_with(".so")
            || lib.ends_with(".dylib")
            || lib.contains('/')
        {
            cmd.arg(lib);
        } else {
            cmd.arg(format!("-l{}", lib));
        }
    }
    let output = cmd
        .output()
        .map_err(|e| format!("failed to invoke 'cc' linker: {}", e))?;
    if !output.status.success() {
        return Err(format!(
            "linker failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(())
}

const DEFAULT_GITIGNORE: &str =
    "target/\nbuild/\n.zev/\n*.o\n*.out\n*.exe\n.DS_Store\n.env\n.env.*\n!.env.example\n";

const MIT_LICENSE: &str = "MIT License\n\nCopyright (c) 2026\n\nPermission is hereby granted, free of charge, to any person obtaining a copy\nof this software and associated documentation files (the \"Software\"), to deal\nin the Software without restriction, including without limitation the rights\nto use, copy, modify, merge, publish, distribute, sublicense, and/or sell\ncopies of the Software, and to permit persons to whom the Software is\nfurnished to do so, subject to the following conditions:\n\nThe above copyright notice and this permission notice shall be included in all\ncopies or substantial portions of the Software.\n\nTHE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR\nIMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,\nFITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE\nAUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER\nLIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,\nOUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE\nSOFTWARE.\n";

fn init_project(dir: &Path, is_lib: bool) -> std::io::Result<()> {
    let abs = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let name = abs
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("zev-app");
    fs::create_dir_all(dir.join("src"))?;
    if !dir.join("zev.toml").exists() {
        let manifest = format!(
            "[package]\nname = \"{}\"\nversion = \"0.1.0\"\ndescription = \"\"\nlicense = \"MIT\"\n\n[environment]\nsdk = \">=0.2.0\"\n",
            name
        );
        fs::write(dir.join("zev.toml"), manifest)?;
    }
    if !dir.join(".gitignore").exists() {
        fs::write(dir.join(".gitignore"), DEFAULT_GITIGNORE)?;
    }
    if is_lib {
        if !dir.join("src/lib.zev").exists() {
            fs::write(
                dir.join("src/lib.zev"),
                "fn add(a: i64, b: i64) -> i64 {\n    return a + b\n}\n\n@test\nfn test_add() -> i64 {\n    if add(20, 22) != 42 {\n        return 1\n    }\n    return 0\n}\n",
            )?;
        }
        if !dir.join("README.md").exists() {
            fs::write(
                dir.join("README.md"),
                format!(
                    "# {}\n\nA Zev library.\n\n## Test\n\n```bash\nzev test\n```\n",
                    name
                ),
            )?;
        }
        if !dir.join("CHANGELOG.md").exists() {
            fs::write(
                dir.join("CHANGELOG.md"),
                "# Changelog\n\n## 0.1.0\n\n- Initial release.\n",
            )?;
        }
        if !dir.join("LICENSE").exists() {
            fs::write(dir.join("LICENSE"), MIT_LICENSE)?;
        }
    } else {
        if !dir.join("src/main.zev").exists() {
            fs::write(
                dir.join("src/main.zev"),
                "fn main() -> i64 {\n    println(\"Hello from Zev!\")\n    return 0\n}\n",
            )?;
        }
        if !dir.join("README.md").exists() {
            fs::write(
                dir.join("README.md"),
                format!(
                    "# {}\n\nA Zev project.\n\n## Run\n\n```bash\nzev run\n```\n",
                    name
                ),
            )?;
        }
    }
    Ok(())
}

fn scaffold_project(dir: &Path, is_lib: bool) -> std::io::Result<()> {
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("zev-app");
    fs::create_dir_all(dir.join("src"))?;
    let manifest = format!(
        "[package]\nname = \"{}\"\nversion = \"0.1.0\"\ndescription = \"\"\nlicense = \"MIT\"\n\n[environment]\nsdk = \">=0.2.0\"\n",
        name
    );
    fs::write(dir.join("zev.toml"), manifest)?;
    fs::write(dir.join(".gitignore"), DEFAULT_GITIGNORE)?;
    if is_lib {
        let lib_zev = r#"fn add(a: i64, b: i64) -> i64 {
    return a + b
}

@test
fn test_add() -> i64 {
    if add(20, 22) != 42 {
        return 1
    }
    return 0
}
"#;
        let readme = format!(
            "# {}\n\nA Zev library.\n\n## Test\n\n```bash\nzev test\n```\n",
            name
        );
        let changelog = "# Changelog\n\n## 0.1.0\n\n- Initial release.\n";
        fs::write(dir.join("src/lib.zev"), lib_zev)?;
        fs::write(dir.join("README.md"), readme)?;
        fs::write(dir.join("CHANGELOG.md"), changelog)?;
        fs::write(dir.join("LICENSE"), MIT_LICENSE)?;
    } else {
        let main_zev = r#"fn greet() -> i64 {
    println("Hello from Zev!")
    return 0
}

fn main() -> i64 {
    return greet()
}

@test
fn test_greet() -> i64 {
    return greet()
}
"#;
        let readme = format!(
            "# {}\n\nA Zev project.\n\n## Run\n\n```bash\nzev run\n```\n\n## Test\n\n```bash\nzev test\n```\n",
            name
        );
        fs::write(dir.join("src/main.zev"), main_zev)?;
        fs::write(dir.join("README.md"), readme)?;
    }
    Ok(())
}

fn run_installer(uninstall: bool) -> Result<(), String> {
    if uninstall {
        println!("Uninstalling Zev toolchain...");
    } else {
        println!("Upgrading Zev toolchain from GitHub...");
    }
    #[cfg(windows)]
    let status = {
        let ps_cmd = if uninstall {
            "& ([scriptblock]::Create((irm https://raw.githubusercontent.com/zev-lang/zev/main/scripts/install.ps1))) -Uninstall"
        } else {
            "irm https://raw.githubusercontent.com/zev-lang/zev/main/scripts/install.ps1 | iex"
        };
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                ps_cmd,
            ])
            .status()
            .or_else(|_| {
                Command::new("pwsh")
                    .args(["-NoProfile", "-Command", ps_cmd])
                    .status()
            })
            .map_err(|e| format!("failed to invoke PowerShell: {}", e))?
    };
    #[cfg(not(windows))]
    let status = {
        let sh_cmd = if uninstall {
            "curl -fsSL https://raw.githubusercontent.com/zev-lang/zev/main/scripts/install.sh | sh -s -- --uninstall"
        } else {
            "curl -fsSL https://raw.githubusercontent.com/zev-lang/zev/main/scripts/install.sh | sh"
        };
        Command::new("sh")
            .arg("-c")
            .arg(sh_cmd)
            .status()
            .map_err(|e| format!("failed to invoke sh: {}", e))?
    };
    if status.success() {
        Ok(())
    } else {
        Err(if uninstall {
            "uninstall failed".to_string()
        } else {
            "upgrade failed".to_string()
        })
    }
}

fn load_workspace_members(dir: &Path) -> Option<Vec<PathBuf>> {
    if !dir.join("zev.toml").exists() {
        return None;
    }
    let m = zev::manifest::Manifest::load(dir).ok()?;
    if m.workspace_members.is_empty() {
        return None;
    }
    Some(
        m.workspace_members
            .into_iter()
            .map(|rel| dir.join(rel))
            .collect(),
    )
}

fn print_usage() {
    eprintln!("usage:");
    eprintln!("  zev new       <dir> [--lib]");
    eprintln!("  zev init      [--lib]");
    eprintln!("  zev doc       [file.zev|std.<mod>|pkg] [--compact|--json]");
    eprintln!(
        "  zev map       [query] [--json]  (search fn/struct/enum/trait & builtin signatures)"
    );
    eprintln!(
        "  zev show      [--sig|--callers] [--json] <sym> [path]  (inspect definitions & call sites)"
    );
    eprintln!(
        "  zev build     [file.zev] [-o <out>] [--target <triple>] [--emit-obj] [--freestanding] [--wasm-max-pages <N>] [--link <lib|obj>] [--emit-header <out.h>] [--release] [--trace] [--symbols] [--dump-ir] [--dump-asm] [--json]"
    );
    eprintln!(
        "  zev run       [file.zev] [--target <triple>] [--link <lib|obj>] [--release] [--trace] [--symbols] [--dump-ir] [--dump-asm] [--json] [-- <args...>]"
    );
    eprintln!("  zev check     [file.zev] [--dump-ir] [--json]");
    eprintln!(
        "  zev test      [file.zev|dir] [--target <triple>] [--release] [--no-cache] [--json]"
    );
    eprintln!("  zev fmt       [file.zev] [--check] [--stdout]");
    eprintln!("  zev explain   <Zxxxx> [--json]");
    eprintln!("  zev lock      (resolve local deps, check semver, write zev.lock with sha256)");
    eprintln!("  zev llms      [--full]");
    eprintln!("  zev lsp       (start stdio JSON-RPC language server)");
    eprintln!("  zev upgrade   (upgrade Zev toolchain from GitHub Releases)");
    eprintln!("  zev uninstall (remove Zev toolchain installed via install script)");
    eprintln!("  zev --version (print version)");
}
