mod commands;
mod daemon;
mod docgen;
mod inspect;
mod lsp;
mod manifest;

pub(crate) use daemon::{extract_json_int, extract_json_str};

use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use std::process;
use std::time::Instant;

use commands::CliContext;

fn format_usage() -> &'static str {
    concat!(
        "Zev Programming Language Toolchain\n\n",
        "Usage: zev <COMMAND> [PATH] [OPTIONS] [-- <ARGS...>]\n\n",
        "Project & Package:\n",
        "  new [dir]        Create a new Zev project\n",
        "  init [dir]       Initialize a Zev project in an existing directory\n",
        "  add <spec>       Add a dependency (path or git URL) to zev.mod\n",
        "  update           Update dependencies in zev.lock\n",
        "  clean            Remove build artifacts (--all clears global cache)\n\n",
        "Build & Run:\n",
        "  build [path]     Compile a binary or library (--lib, --release, --target)\n",
        "  run [path]       Compile and execute a Zev program\n",
        "  check [path]     Run semantic and memory-safety checks\n",
        "  test [path]      Discover and run @test functions\n",
        "  bench [path]     Run @bench benchmarks in release mode\n\n",
        "Code & Docs:\n",
        "  fmt [file]       Format Zev source code (--check, --stdout)\n",
        "  doc [path]       Generate Markdown documentation from /// comments\n",
        "  lex <file>       Tokenize a Zev source file\n",
        "  parse <file>     Parse a Zev source file and print AST\n\n",
        "Tooling & Maintenance:\n",
        "  inspect          Run the JSON inspector\n",
        "  serve            Start the JSON-RPC daemon over stdio\n",
        "  lsp              Start the Language Server Protocol server\n",
        "  upgrade          Upgrade the Zev toolchain to the latest release\n",
        "  version          Print the Zev CLI version\n",
        "  help             Print this help message\n\n",
        "Options:\n",
        "  -h, --help       Print help\n",
        "  -V, --version    Print version\n",
        "  --bin <name>     Select a binary target\n",
        "  --lib            Target a library crate\n",
        "  --workspace      Initialize a workspace\n",
        "  --release        Build with optimizations\n",
        "  --debug          Build with debug info\n",
        "  --locked         Require zev.lock to be up to date\n",
        "  --all            Clean global build cache (with `clean`)\n",
        "  --check          Check formatting without modifying files (with `fmt`)\n",
        "  --stdout         Write output to stdout\n",
        "  --json           Emit JSON output\n",
        "  --emit-llvm      Emit LLVM IR only\n",
        "  -l <lib>         Link an external library\n",
        "  -o <out>         Specify output path\n",
        "  --target <triple>  Target triple\n",
        "  --march <arch>   Target CPU architecture\n",
    )
}

fn print_usage() {
    eprint!("{}", format_usage());
}

fn first_positional_arg(args: &[String]) -> Option<String> {
    let mut i = 2;
    while i < args.len() {
        let a = &args[i];
        if a == "-l" || a == "-o" || a == "--target" || a == "--march" || a == "--bin" {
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

fn split_cli_and_run_args(raw_args: &[String]) -> (Vec<String>, Vec<String>) {
    if let Some(idx) = raw_args.iter().position(|a| a == "--") {
        return (raw_args[..idx].to_vec(), raw_args[idx + 1..].to_vec());
    }
    if raw_args.get(1).map(|s| s.as_str()) != Some("run") {
        return (raw_args.to_vec(), Vec::new());
    }
    let mut zev_args = raw_args[..2].to_vec();
    let mut run_args = Vec::new();
    let mut seen_pos = false;
    let mut forwarding = false;
    let mut i = 2;
    while i < raw_args.len() {
        let a = &raw_args[i];
        if forwarding {
            run_args.push(a.clone());
            i += 1;
            continue;
        }
        if matches!(a.as_str(), "-l" | "-o" | "--target" | "--march" | "--bin") {
            zev_args.push(a.clone());
            if let Some(val) = raw_args.get(i + 1) {
                zev_args.push(val.clone());
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if matches!(
            a.as_str(),
            "--json"
                | "--stdout"
                | "--check"
                | "--emit-llvm"
                | "--llvm"
                | "--lib"
                | "--release"
                | "--debug"
                | "--locked"
        ) || a.starts_with("--target=") || a.starts_with("--march=")
        {
            zev_args.push(a.clone());
            i += 1;
            continue;
        }
        if !seen_pos && !a.starts_with('-') && std::path::Path::new(a).exists() {
            zev_args.push(a.clone());
            seen_pos = true;
            i += 1;
            continue;
        }
        forwarding = true;
        run_args.push(a.clone());
        i += 1;
    }
    (zev_args, run_args)
}

fn main() {
    let raw_args: Vec<String> = env::args().collect();
    if raw_args.len() < 2 {
        print_usage();
        process::exit(2);
    }
    let (args, run_args) = split_cli_and_run_args(&raw_args);

    let cmd = args[1].as_str();
    match cmd {
        "help" | "--help" | "-h" => {
            print!("{}", format_usage());
            return;
        }
        "version" | "--version" | "-V" => {
            println!("zev {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        "upgrade" => {
            if let Err(e) = commands::upgrade::execute_upgrade() {
                eprintln!("zev upgrade: {e}");
                process::exit(1);
            }
            return;
        }
        "inspect" => daemon::run_inspect(&args),
        "serve" => {
            daemon::run_stdio_server();
            return;
        }
        "lsp" => {
            lsp::run_lsp_server();
            return;
        }
        _ => {}
    }
    let json = args.iter().any(|a| a == "--json");
    let to_stdout = args.iter().any(|a| a == "--stdout");
    let check_only = args.iter().any(|a| a == "--check");
    let emit_llvm_only = args.iter().any(|a| a == "--emit-llvm");
    let use_llvm = args.iter().any(|a| a == "--llvm");
    let mut is_lib = args.iter().any(|a| a == "--lib");
    let mut is_release = args.iter().any(|a| a == "--release");
    let is_debug = args.iter().any(|a| a == "--debug");
    let locked = args.iter().any(|a| a == "--locked");
    let mut link_libs: Vec<String> = args
        .windows(2)
        .filter(|w| w[0] == "-l")
        .map(|w| w[1].clone())
        .collect();
    let out_flag = args
        .windows(2)
        .find(|w| w[0] == "-o")
        .map(|w| PathBuf::from(&w[1]));
    let mut target = args
        .windows(2)
        .find(|w| w[0] == "--target")
        .map(|w| w[1].clone())
        .or_else(|| {
            args.iter()
                .find_map(|a| a.strip_prefix("--target=").map(|s| s.to_string()))
        });
    let mut march = args
        .windows(2)
        .find(|w| w[0] == "--march")
        .map(|w| w[1].clone())
        .or_else(|| {
            args.iter()
                .find_map(|a| a.strip_prefix("--march=").map(|s| s.to_string()))
        });
    let selected_bin = args
        .windows(2)
        .find(|w| w[0] == "--bin")
        .map(|w| w[1].clone());

    let is_workspace = args.iter().any(|a| a == "--workspace");
    let template = if is_workspace {
        manifest::ProjectTemplate::Workspace
    } else if is_lib {
        manifest::ProjectTemplate::Lib
    } else {
        manifest::ProjectTemplate::Bin
    };
    let pos_arg = first_positional_arg(&args);
    if cmd == "new" {
        commands::run_new(pos_arg.as_deref(), template);
    }
    if cmd == "init" {
        commands::run_init(pos_arg.as_deref(), template);
    }
    if cmd == "add" {
        let Some(spec) = pos_arg.as_deref() else {
            eprintln!("zev add: expected `<path_or_git_url>`");
            process::exit(2);
        };
        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        match manifest::discover_manifest(&cwd) {
            Ok(Some((root, _))) => match manifest::add_dependency_to_manifest(&root, spec) {
                Ok(dep_name) => {
                    println!("added `{dep_name}` to `{}`", root.join("zev.mod").display());
                    process::exit(0);
                }
                Err(e) => {
                    eprintln!("zev add: {e}");
                    process::exit(1);
                }
            },
            Ok(None) => {
                eprintln!("zev add: no `zev.mod` found in current or parent directories");
                process::exit(2);
            }
            Err(e) => {
                eprintln!("zev add: {e}");
                process::exit(1);
            }
        }
    }
    if cmd == "update" {
        let search = pos_arg
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        match manifest::discover_manifest(&search) {
            Ok(Some((root, m))) => match manifest::resolve_dependencies_with_mode(&root, &m, false, true) {
                Ok(deps) => {
                    println!("updated `zev.lock` ({} dependencies)", deps.len());
                    process::exit(0);
                }
                Err(e) => {
                    eprintln!("zev update: {e}");
                    process::exit(1);
                }
            },
            Ok(None) => {
                eprintln!("zev update: no `zev.mod` found");
                process::exit(2);
            }
            Err(e) => {
                eprintln!("zev update: {e}");
                process::exit(1);
            }
        }
    }
    if cmd == "clean" {
        let clean_all = args.iter().any(|a| a == "--all");
        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let root = manifest::discover_manifest(&cwd)
            .ok()
            .flatten()
            .map(|(r, _)| r)
            .unwrap_or(cwd);
        let mut removed = 0usize;
        let target_dir = root.join("target");
        if target_dir.is_dir() {
            match std::fs::remove_dir_all(&target_dir) {
                Ok(()) => {
                    println!("removed `{}`", target_dir.display());
                    removed += 1;
                }
                Err(e) => {
                    eprintln!("zev clean: failed to remove `{}`: {e}", target_dir.display());
                    process::exit(1);
                }
            }
        }
        if clean_all {
            let cache_dir = zev_codegen::cache_dir();
            if cache_dir.is_dir() {
                match std::fs::remove_dir_all(&cache_dir) {
                    Ok(()) => {
                        println!("removed `{}`", cache_dir.display());
                        removed += 1;
                    }
                    Err(e) => {
                        eprintln!("zev clean: failed to remove `{}`: {e}", cache_dir.display());
                        process::exit(1);
                    }
                }
            }
        }
        if removed == 0 {
            println!("nothing to clean");
        }
        process::exit(0);
    }

    let search_start = match &pos_arg {
        Some(p) => {
            let path = PathBuf::from(p);
            if path.is_dir() {
                path
            } else {
                path.parent()
                    .map(|parent| parent.to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("."))
            }
        }
        None => env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let discovered_manifest = match manifest::discover_manifest(&search_start) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("zev: {e}");
            process::exit(1);
        }
    };

    let file = if let Some(p) = pos_arg {
        let path = PathBuf::from(&p);
        if path.is_dir() && !matches!(cmd, "test" | "bench" | "doc") {
            if let Some((ref root, ref m)) = discovered_manifest {
                root.join(m.effective_entry(selected_bin.as_deref()))
                    .display()
                    .to_string()
            } else {
                p
            }
        } else {
            p
        }
    } else if matches!(cmd, "check" | "fmt" | "build" | "run" | "test" | "bench" | "doc") {
        if let Some((ref root, ref m)) = discovered_manifest {
            if matches!(cmd, "test" | "bench" | "doc") {
                root.display().to_string()
            } else if m.is_virtual_workspace() {
                if let Some(first_member) = m.workspace.as_ref().and_then(|w| w.members.first()) {
                    let mdir = root.join(first_member);
                    if let Ok(Some((mroot, mm))) = manifest::discover_manifest(&mdir) {
                        mroot
                            .join(mm.effective_entry(selected_bin.as_deref()))
                            .display()
                            .to_string()
                    } else {
                        mdir.join("src/main.zev").display().to_string()
                    }
                } else {
                    eprintln!("zev: workspace has no members");
                    process::exit(2);
                }
            } else {
                root.join(m.effective_entry(selected_bin.as_deref()))
                    .display()
                    .to_string()
            }
        } else {
            eprintln!("zev: no input file given and no `zev.mod` found in current or parent directories");
            print_usage();
            process::exit(2);
        }
    } else {
        print_usage();
        process::exit(2);
    };

    if let Some((_, ref m)) = discovered_manifest {
        if m.effective_is_lib(selected_bin.as_deref()) && !is_lib {
            is_lib = true;
        }
        let opt = m.effective_opt(selected_bin.as_deref());
        if matches!(
            opt,
            manifest::OptLevel::Safe | manifest::OptLevel::Speed | manifest::OptLevel::Size
        ) && !is_debug
            && !is_release
        {
            is_release = true;
        }
        if target.is_none() {
            if let Some(triple) = m
                .primary_artifact(selected_bin.as_deref())
                .and_then(|a| a.target)
                .and_then(|t| t.llvm_triple().map(|s| s.to_string()))
                .or_else(|| m.targets.default.llvm_triple().map(|s| s.to_string()))
            {
                target = Some(triple);
            }
        }
        if march.is_none() {
            march = m
                .primary_artifact(selected_bin.as_deref())
                .and_then(|a| a.target)
                .and_then(|t| t.clang_march().map(|s| s.to_string()))
                .or_else(|| m.targets.default.clang_march().map(|s| s.to_string()));
        }
        for lib in m.system_libs() {
            if !link_libs.contains(&lib) {
                link_libs.push(lib);
            }
        }
    }

    let dep_roots = if let Some((ref root, ref m)) = discovered_manifest {
        match manifest::resolve_dependencies_with_mode(root, m, locked, false) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("zev: {e}");
                process::exit(1);
            }
        }
    } else {
        HashMap::new()
    };

    for dep_dir in dep_roots.values() {
        if let Ok(text) = std::fs::read_to_string(dep_dir.join("zev.mod")) {
            if let Ok(dm) = manifest::parse_manifest(&text) {
                for lib in dm.system_libs() {
                    if !link_libs.contains(&lib) {
                        link_libs.push(lib);
                    }
                }
            }
        }
    }

    let ctx = CliContext {
        file,
        json,
        to_stdout,
        check_only,
        emit_llvm_only,
        use_llvm,
        is_lib,
        is_release,
        is_debug,
        link_libs,
        target,
        march,
        out_flag,
        discovered_manifest,
        dep_roots,
        run_args,
    };

    let start = Instant::now();
    match cmd {
        "doc" => commands::doc::run_doc(&ctx, start),
        "bench" => commands::test_bench::run_bench(&ctx, start),
        "test" => commands::test_bench::run_test(&ctx, start),
        "check" | "build" | "run" => commands::build::run_check_build_run(&ctx, cmd, start),
        _ => commands::run_lex_parse_fmt(&ctx, cmd, start),
    }
}

#[cfg(test)]
mod tests;
