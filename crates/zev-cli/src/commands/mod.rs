pub mod build;
pub mod doc;
pub mod test_bench;

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;
use std::time::Instant;

use zev_diag::{escape_json, format_diagnostics_json};
use zev_syntax::{format_program, Lexer, Parser};

use crate::manifest::{self, ZevManifest};

pub struct CliContext {
    pub file: String,
    pub json: bool,
    pub to_stdout: bool,
    pub check_only: bool,
    pub emit_llvm_only: bool,
    pub use_llvm: bool,
    pub is_lib: bool,
    pub is_release: bool,
    pub is_debug: bool,
    pub link_libs: Vec<String>,
    pub target: Option<String>,
    pub march: Option<String>,
    pub out_flag: Option<PathBuf>,
    pub discovered_manifest: Option<(PathBuf, ZevManifest)>,
    pub dep_roots: HashMap<String, PathBuf>,
    pub run_args: Vec<String>,
}

fn infer_pkg_name(target_dir: &std::path::Path) -> String {
    target_dir
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && *s != ".")
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            env::current_dir()
                .ok()
                .and_then(|p| p.file_name().and_then(|s| s.to_str()).map(|s| s.to_string()))
                .unwrap_or_else(|| "zev_app".to_string())
        })
}

fn template_label(template: manifest::ProjectTemplate) -> &'static str {
    match template {
        manifest::ProjectTemplate::Bin => "binary",
        manifest::ProjectTemplate::Lib => "library",
        manifest::ProjectTemplate::Workspace => "workspace",
    }
}

pub fn run_init(pos_arg: Option<&str>, template: manifest::ProjectTemplate) -> ! {
    let target_dir = pos_arg
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let pkg_name = infer_pkg_name(&target_dir);
    if let Err(e) = manifest::init_project_with_template(&target_dir, &pkg_name, template) {
        eprintln!("zev init: {e}");
        process::exit(1);
    }
    println!(
        "initialized Zev {} project `{}` in `{}`",
        template_label(template),
        pkg_name,
        target_dir.display()
    );
    process::exit(0);
}

pub fn run_new(pos_arg: Option<&str>, template: manifest::ProjectTemplate) -> ! {
    let Some(dir_arg) = pos_arg else {
        eprintln!("zev new: expected `<path>`");
        process::exit(2);
    };
    let target_dir = PathBuf::from(dir_arg);
    match manifest::new_project(&target_dir, None, template) {
        Ok(pkg_name) => {
            println!(
                "created Zev {} project `{}` in `{}`",
                template_label(template),
                pkg_name,
                target_dir.display()
            );
            process::exit(0);
        }
        Err(e) => {
            eprintln!("zev new: {e}");
            process::exit(1);
        }
    }
}

pub fn run_lex_parse_fmt(ctx: &CliContext, cmd: &str, start: Instant) -> ! {
    let src = match fs::read_to_string(&ctx.file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("zev: failed to read `{}`: {e}", ctx.file);
            process::exit(1);
        }
    };

    if cmd == "fmt" && std::path::Path::new(&ctx.file).file_name().and_then(|s| s.to_str()) == Some("zev.mod") {
        let parsed = match manifest::parse_manifest(&src) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("{e}");
                process::exit(1);
            }
        };
        let formatted = manifest::format_manifest(&parsed);
        finish_fmt(ctx, &src, &formatted);
    }

    let (tokens, mut diags) = Lexer::new(&ctx.file, &src).tokenize();

    if cmd == "lex" {
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        if ctx.json {
            println!(
                "{}",
                format_diagnostics_json(&ctx.file, &diags, elapsed_ms, tokens.len())
            );
        } else {
            for tok in &tokens {
                println!("{:?} @ {}:{}", tok.kind, tok.span.line, tok.span.col);
            }
        }
        process::exit(if diags.is_empty() { 0 } else { 1 });
    }

    let (program, parse_diags) = Parser::new(&ctx.file, &tokens).parse_program();
    diags.extend(parse_diags);
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

    match cmd {
        "parse" => {
            if ctx.json {
                println!(
                    "{}",
                    format_diagnostics_json(&ctx.file, &diags, elapsed_ms, program.items.len())
                );
            } else if diags.is_empty() {
                println!(
                    "ok: `{}` parsed {} top-level item(s) in {:.2}ms",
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
        "fmt" => {
            if !diags.is_empty() {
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

            let formatted = format_program(&program);
            finish_fmt(ctx, &src, &formatted);
        }
        other => {
            eprintln!("zev: unknown command `{other}` (expected `lex`, `parse`, `check`, `fmt`, `build`, or `run`)");
            process::exit(2);
        }
    }
}

fn finish_fmt(ctx: &CliContext, src: &str, formatted: &str) -> ! {
    if ctx.check_only {
        let is_formatted = src == formatted;
        if ctx.json {
            println!(
                "{{\"status\":\"{}\",\"file\":\"{}\",\"formatted\":{}}}",
                if is_formatted { "ok" } else { "needs_formatting" },
                escape_json(&ctx.file),
                is_formatted
            );
        } else if !is_formatted {
            eprintln!("fmt: `{}` is not formatted", ctx.file);
        }
        process::exit(if is_formatted { 0 } else { 1 });
    } else if ctx.to_stdout {
        print!("{formatted}");
    } else {
        if src != formatted {
            if let Err(e) = fs::write(&ctx.file, formatted) {
                eprintln!("zev: failed to write `{}`: {e}", ctx.file);
                process::exit(1);
            }
        }
        if ctx.json {
            println!(
                "{{\"status\":\"ok\",\"file\":\"{}\",\"updated\":{}}}",
                escape_json(&ctx.file),
                src != formatted
            );
        } else {
            println!("formatted `{}`", ctx.file);
        }
    }
    process::exit(0);
}
