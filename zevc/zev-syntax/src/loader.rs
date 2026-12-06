use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use zev_diag::Diagnostic;

use crate::ast::{Item, Program};
use crate::lexer::Lexer;
use crate::parser::Parser;

pub fn load_program_with_imports(entry_file: &Path) -> Result<(Program, Vec<Diagnostic>), String> {
    let mut visited = HashSet::new();
    let mut all_items = Vec::new();
    let mut all_uses = Vec::new();
    let mut all_comments = Vec::new();
    let mut all_diags = Vec::new();
    let mut entry_module = None;

    load_recursive(
        entry_file,
        true,
        &mut visited,
        &mut entry_module,
        &mut all_uses,
        &mut all_items,
        &mut all_comments,
        &mut all_diags,
    )?;

    Ok((
        Program {
            module: entry_module,
            uses: all_uses,
            items: all_items,
            comments: all_comments,
        },
        all_diags,
    ))
}

fn load_recursive(
    file_path: &Path,
    is_entry: bool,
    visited: &mut HashSet<PathBuf>,
    entry_module: &mut Option<Vec<String>>,
    all_uses: &mut Vec<crate::ast::UseDecl>,
    all_items: &mut Vec<Item>,
    all_comments: &mut Vec<crate::ast::Comment>,
    all_diags: &mut Vec<Diagnostic>,
) -> Result<(), String> {
    let canonical = fs::canonicalize(file_path).unwrap_or_else(|_| file_path.to_path_buf());
    if !visited.insert(canonical) {
        return Ok(());
    }

    let file_str = file_path.display().to_string();
    let src = fs::read_to_string(file_path)
        .map_err(|e| format!("failed to read `{}`: {e}", file_path.display()))?;

    let (tokens, lex_diags) = Lexer::new(&file_str, &src).tokenize();
    all_diags.extend(lex_diags);
    let (prog, parse_diags) = Parser::new(&file_str, &tokens).parse_program();
    all_diags.extend(parse_diags);

    if is_entry {
        *entry_module = prog.module;
        *all_comments = prog.comments;
    }

    let base_dir = file_path.parent().unwrap_or_else(|| Path::new("."));
    for u in &prog.uses {
        if is_entry {
            all_uses.push(u.clone());
        }
        if u.path.first().map(|s| s.as_str()) == Some("std") {
            if let Some(std_file) = resolve_std_path(base_dir, &u.path) {
                load_recursive(
                    &std_file,
                    false,
                    visited,
                    entry_module,
                    all_uses,
                    all_items,
                    all_comments,
                    all_diags,
                )?;
            }
            continue;
        }

        if let Some(target_file) = resolve_import_path(base_dir, &u.path) {
            load_recursive(
                &target_file,
                false,
                visited,
                entry_module,
                all_uses,
                all_items,
                all_comments,
                all_diags,
            )?;
        }
    }

    if is_entry {
        all_items.extend(prog.items);
    } else {
        // Imported module: bring its items into scope (functions, structs, enums, etc.)
        all_items.extend(prog.items);
    }

    Ok(())
}

fn resolve_std_path(base_dir: &Path, path: &[String]) -> Option<PathBuf> {
    if path.len() < 2 {
        return None;
    }
    let rel = &path[1..];
    if let Ok(env_dir) = std::env::var("ZEV_STD_DIR") {
        if let Some(found) = resolve_import_path(Path::new(&env_dir), rel) {
            return Some(found);
        }
    }

    let mut cur = Some(base_dir);
    while let Some(dir) = cur {
        let candidate = dir.join("std");
        if candidate.is_dir() {
            if let Some(found) = resolve_import_path(&candidate, rel) {
                return Some(found);
            }
        }
        cur = dir.parent();
    }

    let builtin_std = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../std");
    if builtin_std.is_dir() {
        if let Some(found) = resolve_import_path(&builtin_std, rel) {
            return Some(found);
        }
    }
    None
}

fn resolve_import_path(base_dir: &Path, path: &[String]) -> Option<PathBuf> {
    if path.is_empty() {
        return None;
    }
    // 1. Exact path: a.b -> a/b.zev
    let mut exact = base_dir.to_path_buf();
    for (i, seg) in path.iter().enumerate() {
        if i + 1 == path.len() {
            exact.push(format!("{seg}.zev"));
        } else {
            exact.push(seg);
        }
    }
    if exact.exists() {
        return Some(exact);
    }

    // 2. Symbol import from module: math.add -> math.zev
    if path.len() >= 2 {
        let mut parent_mod = base_dir.to_path_buf();
        for (i, seg) in path[..path.len() - 1].iter().enumerate() {
            if i + 2 == path.len() {
                parent_mod.push(format!("{seg}.zev"));
            } else {
                parent_mod.push(seg);
            }
        }
        if parent_mod.exists() {
            return Some(parent_mod);
        }
    }

    None
}
