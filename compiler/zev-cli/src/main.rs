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

use clap::{Args, CommandFactory, Parser, Subcommand};
use commands::CliContext;

#[derive(Parser)]
#[command(
    name = "zev",
    version,
    about = "Zev Programming Language Toolchain",
    propagate_version = true,
    arg_required_else_help = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Default)]
struct BuildFlags {
    /// Source file or project directory
    path: Option<String>,
    /// Select a binary target
    #[arg(long)]
    bin: Option<String>,
    /// Target a library crate
    #[arg(long)]
    lib: bool,
    /// Build with optimizations
    #[arg(long)]
    release: bool,
    /// Build with debug info
    #[arg(long)]
    debug: bool,
    /// Require zev.lock to be up to date
    #[arg(long)]
    locked: bool,
    /// Emit LLVM IR only
    #[arg(long)]
    emit_llvm: bool,
    /// Use LLVM backend
    #[arg(long)]
    llvm: bool,
    /// Emit JSON output
    #[arg(long)]
    json: bool,
    /// Link an external library
    #[arg(short = 'l', value_name = "LIB")]
    link_libs: Vec<String>,
    /// Specify output path
    #[arg(short = 'o', value_name = "OUT")]
    out: Option<PathBuf>,
    /// Target triple
    #[arg(long)]
    target: Option<String>,
    /// Target CPU architecture
    #[arg(long)]
    march: Option<String>,
}

#[derive(Subcommand)]
enum Command {
    /// Create a new Zev project
    New {
        /// Project directory name
        dir: Option<String>,
        /// Initialize a library project
        #[arg(long)]
        lib: bool,
        /// Initialize a workspace
        #[arg(long)]
        workspace: bool,
    },
    /// Initialize a Zev project in an existing directory
    Init {
        /// Project directory (defaults to current directory)
        dir: Option<String>,
        /// Initialize a library project
        #[arg(long)]
        lib: bool,
        /// Initialize a workspace
        #[arg(long)]
        workspace: bool,
    },
    /// Add a dependency (path or git URL) to zev.mod
    Add {
        /// Path or git URL of the dependency
        spec: String,
    },
    /// Update dependencies in zev.lock
    Update {
        /// Project directory
        dir: Option<String>,
    },
    /// Remove build artifacts
    Clean {
        /// Also remove the global build cache
        #[arg(long)]
        all: bool,
    },
    /// Compile a Zev binary or library
    Build(BuildFlags),
    /// Compile and execute a Zev program
    Run {
        #[command(flatten)]
        flags: BuildFlags,
        /// Arguments passed to the compiled program
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Run semantic and memory-safety checks
    Check(BuildFlags),
    /// Discover and run @test functions
    Test(BuildFlags),
    /// Run @bench benchmarks in release mode
    Bench(BuildFlags),
    /// Format Zev source code
    Fmt {
        /// Zev source file
        file: Option<String>,
        /// Check formatting without modifying files
        #[arg(long)]
        check: bool,
        /// Write formatted output to stdout
        #[arg(long)]
        stdout: bool,
        /// Emit JSON output
        #[arg(long)]
        json: bool,
    },
    /// Generate Markdown documentation from /// comments
    Doc {
        /// File or directory
        path: Option<String>,
        /// Output file path
        #[arg(short = 'o', value_name = "OUT")]
        out: Option<PathBuf>,
        /// Write documentation to stdout
        #[arg(long)]
        stdout: bool,
    },
    /// Tokenize a Zev source file
    Lex {
        /// Zev source file
        file: String,
        /// Emit JSON output
        #[arg(long)]
        json: bool,
    },
    /// Parse a Zev source file and print AST
    Parse {
        /// Zev source file
        file: String,
        /// Emit JSON output
        #[arg(long)]
        json: bool,
    },
    /// Run the JSON inspector
    Inspect {
        /// Location as <file.zev>:<line>:<col>
        location: String,
        /// Emit JSON output
        #[arg(long)]
        json: bool,
    },
    /// Start the JSON-RPC daemon over stdio
    Serve,
    /// Start the Language Server Protocol server
    Lsp,
    /// Explain a compiler diagnostic code (e.g. E0202)
    Explain {
        /// Diagnostic code (e.g. E0202)
        code: String,
    },
    /// Upgrade the Zev toolchain to the latest release
    Upgrade,
    /// Print the Zev CLI version
    Version,
}

pub(crate) fn split_cli_and_run_args(raw_args: &[String]) -> (Vec<String>, Vec<String>) {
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
                | "-h"
                | "--help"
                | "-V"
                | "--version"
        ) || a.starts_with("--target=")
            || a.starts_with("--march=")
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

fn project_template(lib: bool, workspace: bool) -> manifest::ProjectTemplate {
    if workspace {
        manifest::ProjectTemplate::Workspace
    } else if lib {
        manifest::ProjectTemplate::Lib
    } else {
        manifest::ProjectTemplate::Bin
    }
}

fn main() {
    let raw_args: Vec<String> = env::args().collect();
    let (args, mut run_args) = split_cli_and_run_args(&raw_args);
    let cli = Cli::parse_from(&args);

    let (cmd_name, mut flags, pos_arg, to_stdout, check_only) = match cli.command {
        Command::New { dir, lib, workspace } => {
            commands::run_new(dir.as_deref(), project_template(lib, workspace));
        }
        Command::Init { dir, lib, workspace } => {
            commands::run_init(dir.as_deref(), project_template(lib, workspace));
        }
        Command::Add { spec } => {
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            match manifest::discover_manifest(&cwd) {
                Ok(Some((root, _))) => match manifest::add_dependency_to_manifest(&root, &spec) {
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
        Command::Update { dir } => {
            let search = dir
                .map(PathBuf::from)
                .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            match manifest::discover_manifest(&search) {
                Ok(Some((root, m))) => {
                    match manifest::resolve_dependencies_with_mode(&root, &m, false, true) {
                        Ok(deps) => {
                            println!("updated `zev.lock` ({} dependencies)", deps.len());
                            process::exit(0);
                        }
                        Err(e) => {
                            eprintln!("zev update: {e}");
                            process::exit(1);
                        }
                    }
                }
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
        Command::Clean { all } => {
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
            if all {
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
        Command::Inspect { location, json } => {
            let mut inspect_args = vec!["zev".to_string(), "inspect".to_string(), location];
            if json {
                inspect_args.push("--json".to_string());
            }
            daemon::run_inspect(&inspect_args);
        }
        Command::Serve => {
            daemon::run_stdio_server();
            return;
        }
        Command::Lsp => {
            lsp::run_lsp_server();
            return;
        }
        Command::Explain { code } => {
            let normalized = code.to_uppercase();
            match zev_diag::lookup_code(&normalized) {
                Some(dc) => {
                    println!("{} ({}): {}", dc.code, dc.category, dc.title);
                    if let Some(help) = dc.help {
                        println!("help: {help}");
                    }
                    return;
                }
                None => {
                    eprintln!("zev explain: unknown diagnostic code `{code}`");
                    process::exit(2);
                }
            }
        }
        Command::Upgrade => {
            if let Err(e) = commands::upgrade::execute_upgrade() {
                eprintln!("zev upgrade: {e}");
                process::exit(1);
            }
            return;
        }
        Command::Version => {
            println!("zev {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Command::Build(f) => {
            let p = f.path.clone();
            ("build", f, p, false, false)
        }
        Command::Run { flags: f, args: extra } => {
            run_args.extend(extra);
            let p = f.path.clone();
            ("run", f, p, false, false)
        }
        Command::Check(f) => {
            let p = f.path.clone();
            ("check", f, p, false, false)
        }
        Command::Test(f) => {
            let p = f.path.clone();
            ("test", f, p, false, false)
        }
        Command::Bench(f) => {
            let p = f.path.clone();
            ("bench", f, p, false, false)
        }
        Command::Fmt {
            file,
            check,
            stdout,
            json,
        } => {
            let f = BuildFlags {
                path: file.clone(),
                json,
                ..Default::default()
            };
            ("fmt", f, file, stdout, check)
        }
        Command::Doc { path, out, stdout } => {
            let f = BuildFlags {
                path: path.clone(),
                out,
                ..Default::default()
            };
            ("doc", f, path, stdout, false)
        }
        Command::Lex { file, json } => {
            let f = BuildFlags {
                path: Some(file.clone()),
                json,
                ..Default::default()
            };
            ("lex", f, Some(file), false, false)
        }
        Command::Parse { file, json } => {
            let f = BuildFlags {
                path: Some(file.clone()),
                json,
                ..Default::default()
            };
            ("parse", f, Some(file), false, false)
        }
    };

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

    let selected_bin = flags.bin.as_deref();
    let file = if let Some(p) = pos_arg {
        let path = PathBuf::from(&p);
        if path.is_dir() && !matches!(cmd_name, "test" | "bench" | "doc") {
            if let Some((ref root, ref m)) = discovered_manifest {
                root.join(m.effective_entry(selected_bin))
                    .display()
                    .to_string()
            } else {
                p
            }
        } else {
            p
        }
    } else if matches!(
        cmd_name,
        "check" | "fmt" | "build" | "run" | "test" | "bench" | "doc"
    ) {
        if let Some((ref root, ref m)) = discovered_manifest {
            if matches!(cmd_name, "test" | "bench" | "doc") {
                root.display().to_string()
            } else if m.is_virtual_workspace() {
                if let Some(first_member) = m.workspace.as_ref().and_then(|w| w.members.first()) {
                    let mdir = root.join(first_member);
                    if let Ok(Some((mroot, mm))) = manifest::discover_manifest(&mdir) {
                        mroot
                            .join(mm.effective_entry(selected_bin))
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
                root.join(m.effective_entry(selected_bin))
                    .display()
                    .to_string()
            }
        } else {
            eprintln!(
                "zev: no input file given and no `zev.mod` found in current or parent directories"
            );
            let _ = Cli::command().print_help();
            eprintln!();
            process::exit(2);
        }
    } else {
        let _ = Cli::command().print_help();
        eprintln!();
        process::exit(2);
    };

    if let Some((_, ref m)) = discovered_manifest {
        if m.effective_is_lib(selected_bin) && !flags.lib {
            flags.lib = true;
        }
        let opt = m.effective_opt(selected_bin);
        if matches!(
            opt,
            manifest::OptLevel::Safe | manifest::OptLevel::Speed | manifest::OptLevel::Size
        ) && !flags.debug
            && !flags.release
        {
            flags.release = true;
        }
        if flags.target.is_none() {
            if let Some(triple) = m
                .primary_artifact(selected_bin)
                .and_then(|a| a.target)
                .and_then(|t| t.llvm_triple().map(|s| s.to_string()))
                .or_else(|| m.targets.default.llvm_triple().map(|s| s.to_string()))
            {
                flags.target = Some(triple);
            }
        }
        if flags.march.is_none() {
            flags.march = m
                .primary_artifact(selected_bin)
                .and_then(|a| a.target)
                .and_then(|t| t.clang_march().map(|s| s.to_string()))
                .or_else(|| m.targets.default.clang_march().map(|s| s.to_string()));
        }
        for lib in m.system_libs() {
            if !flags.link_libs.contains(&lib) {
                flags.link_libs.push(lib);
            }
        }
    }

    let dep_roots = if let Some((ref root, ref m)) = discovered_manifest {
        match manifest::resolve_dependencies_with_mode(root, m, flags.locked, false) {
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
                    if !flags.link_libs.contains(&lib) {
                        flags.link_libs.push(lib);
                    }
                }
            }
        }
    }

    let ctx = CliContext {
        file,
        json: flags.json,
        to_stdout,
        check_only,
        emit_llvm_only: flags.emit_llvm,
        use_llvm: flags.llvm,
        is_lib: flags.lib,
        is_release: flags.release,
        is_debug: flags.debug,
        link_libs: flags.link_libs,
        target: flags.target,
        march: flags.march,
        out_flag: flags.out,
        discovered_manifest,
        dep_roots,
        run_args,
    };

    let start = Instant::now();
    match cmd_name {
        "doc" => commands::doc::run_doc(&ctx, start),
        "bench" => commands::test_bench::run_bench(&ctx, start),
        "test" => commands::test_bench::run_test(&ctx, start),
        "check" | "build" | "run" => commands::build::run_check_build_run(&ctx, cmd_name, start),
        _ => commands::run_lex_parse_fmt(&ctx, cmd_name, start),
    }
}

#[cfg(test)]
mod tests;
