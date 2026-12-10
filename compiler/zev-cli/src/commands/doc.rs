use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::time::Instant;

use zev_syntax::{load_program_with_deps, Lexer, Parser};

use crate::{docgen, manifest};

use super::CliContext;

pub fn run_doc(ctx: &CliContext, start: Instant) -> ! {
    let target_path = Path::new(&ctx.file);
    let mut doc_files = Vec::new();
    if ctx.discovered_manifest.is_some() && target_path.is_dir() {
        manifest::collect_zev_files_recursive(&target_path.join("src"), &mut doc_files);
    } else if target_path.is_dir() {
        manifest::collect_zev_files_recursive(target_path, &mut doc_files);
    } else {
        doc_files.push(target_path.to_path_buf());
    }

    let mut combined = String::new();
    let mut seen = HashSet::new();
    for df in &doc_files {
        let df_str = df.display().to_string();
        let (program, diags) = match load_program_with_deps(df, &ctx.dep_roots) {
            Ok(res) => res,
            Err(e) => {
                eprintln!("zev doc: {e}");
                process::exit(1);
            }
        };
        if !diags.is_empty() {
            for d in &diags {
                eprint!("{d}");
            }
            process::exit(1);
        }
        // Parse the target file directly so imported `std/*` types aren't mixed into its docs.
        let own_prog = fs::read_to_string(df)
            .ok()
            .and_then(|src| {
                let (toks, ldiags) = Lexer::new(&df_str, &src).tokenize();
                if !ldiags.is_empty() {
                    return None;
                }
                let (p, pdiags) = Parser::new(&df_str, &toks).parse_program();
                if pdiags.is_empty() { Some(p) } else { None }
            })
            .unwrap_or(program);
        combined.push_str(&docgen::render_markdown_docs_dedup(&df_str, &own_prog, &mut seen));
    }

    if ctx.to_stdout {
        print!("{combined}");
    } else {
        let out_path = ctx.out_flag.clone().unwrap_or_else(|| PathBuf::from("API.md"));
        if let Err(e) = fs::write(&out_path, &combined) {
            eprintln!("zev doc: failed to write `{}`: {e}", out_path.display());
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
