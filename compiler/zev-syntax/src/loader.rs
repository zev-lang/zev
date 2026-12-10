use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use zev_diag::Diagnostic;

use crate::ast::{Item, Program};
use crate::lexer::Lexer;
use crate::parser::Parser;

pub fn load_program_with_imports(entry_file: &Path) -> Result<(Program, Vec<Diagnostic>), String> {
    load_program_with_deps(entry_file, &HashMap::new())
}

pub fn load_program_with_deps(
    entry_file: &Path,
    deps: &HashMap<String, PathBuf>,
) -> Result<(Program, Vec<Diagnostic>), String> {
    let src = fs::read_to_string(entry_file)
        .map_err(|e| format!("failed to read `{}`: {e}", entry_file.display()))?;
    load_program_from_source(entry_file, &src, deps)
}

pub fn load_program_from_source(
    entry_file: &Path,
    entry_src: &str,
    deps: &HashMap<String, PathBuf>,
) -> Result<(Program, Vec<Diagnostic>), String> {
    let mut visited = HashSet::new();
    let mut all_items = Vec::new();
    let mut all_uses = Vec::new();
    let mut all_comments = Vec::new();
    let mut all_diags = Vec::new();
    let mut entry_module = None;

    load_recursive_with_src(
        entry_file,
        Some(entry_src),
        true,
        None,
        deps,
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

#[allow(clippy::too_many_arguments)]
fn load_recursive_with_src(
    file_path: &Path,
    override_src: Option<&str>,
    is_entry: bool,
    import_name: Option<&str>,
    deps: &HashMap<String, PathBuf>,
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
    let owned_src;
    let src = match override_src {
        Some(s) => s,
        None => {
            owned_src = fs::read_to_string(file_path)
                .map_err(|e| format!("failed to read `{}`: {e}", file_path.display()))?;
            &owned_src
        }
    };

    let (tokens, lex_diags) = Lexer::new(&file_str, src).tokenize();
    all_diags.extend(lex_diags);
    let (prog, parse_diags) = Parser::new(&file_str, &tokens).parse_program();
    all_diags.extend(parse_diags);

    if is_entry {
        *entry_module = prog.module.clone();
        *all_comments = prog.comments;
    }

    let base_dir_owned;
    let base_dir = match file_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => {
            base_dir_owned = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            &base_dir_owned
        }
    };
    for u in &prog.uses {
        let expanded_uses: Vec<crate::ast::UseDecl> = if let Some(group) = &u.group {
            group
                .iter()
                .map(|g| {
                    let mut p = u.path.clone();
                    p.push(g.clone());
                    crate::ast::UseDecl {
                        path: p,
                        group: None,
                        span: u.span,
                    }
                })
                .collect()
        } else {
            vec![u.clone()]
        };
        for eu in expanded_uses {
            if !all_uses.iter().any(|existing| existing.path == eu.path) {
                all_uses.push(eu.clone());
            }
            if eu.path.first().map(|s| s.as_str()) == Some("std") {
                if let Some((std_file, sym_mod)) = resolve_std_path(base_dir, &eu.path) {
                    let mod_hint = sym_mod
                        .as_deref()
                        .or_else(|| eu.path.last().map(|s| s.as_str()));
                    load_recursive_with_src(
                        &std_file,
                        None,
                        false,
                        mod_hint,
                        deps,
                        visited,
                        entry_module,
                        all_uses,
                        all_items,
                        all_comments,
                        all_diags,
                    )?;
                } else if !matches!(
                    eu.path.get(1).map(String::as_str),
                    Some("io" | "task" | "gpu" | "sync")
                ) {
                    all_diags.push(Diagnostic::from_code(
                        zev_diag::codes::UNDEFINED_IDENT,
                        file_path.display().to_string(),
                        eu.span,
                        format!("standard library module `{}` not found", eu.path.join(".")),
                    ));
                }
                continue;
            }

            if let Some(dep_name) = eu.path.first()
                && let Some(dep_root) = deps.get(dep_name) {
                    if let Some(dep_file) = resolve_dep_path(dep_root, &eu.path[1..]) {
                        load_recursive_with_src(
                            &dep_file,
                            None,
                            false,
                            eu.path.last().map(|s| s.as_str()),
                            deps,
                            visited,
                            entry_module,
                            all_uses,
                            all_items,
                            all_comments,
                            all_diags,
                        )?;
                    } else {
                        all_diags.push(Diagnostic::from_code(
                            zev_diag::codes::UNDEFINED_IDENT,
                            file_path.display().to_string(),
                            eu.span,
                            format!("dependency module `{}` not found", eu.path.join(".")),
                        ));
                    }
                    continue;
                }

            if let Some((target_file, sym_mod)) = resolve_import_path_with_mod(base_dir, &eu.path) {
                let mod_hint = sym_mod
                    .as_deref()
                    .or_else(|| eu.path.last().map(|s| s.as_str()));
                load_recursive_with_src(
                    &target_file,
                    None,
                    false,
                    mod_hint,
                    deps,
                    visited,
                    entry_module,
                    all_uses,
                    all_items,
                    all_comments,
                    all_diags,
                )?;
            } else {
                all_diags.push(Diagnostic::from_code(
                    zev_diag::codes::UNDEFINED_IDENT,
                    file_path.display().to_string(),
                    eu.span,
                    format!("module `{}` not found", eu.path.join(".")),
                ));
            }
        }
    }

    if is_entry {
        all_items.extend(prog.items);
    } else {
        let mod_name = import_name
            .map(|s| s.to_string())
            .or_else(|| prog.module.as_ref().and_then(|m| m.last()).cloned());
        // Imported module: bring its items into scope, excluding its unit tests/benchmarks
        all_items.extend(
            prog.items
                .into_iter()
                .filter(|item| {
                    !matches!(
                        item,
                        Item::Fn(f) if f.attrs.iter().any(|a| a.name == "test" || a.name == "bench")
                    )
                })
                .map(|item| match item {
                    Item::Fn(mut f) => {
                        f.module_name = mod_name.clone();
                        Item::Fn(f)
                    }
                    other => other,
                }),
        );
    }

    Ok(())
}

fn resolve_dep_path(dep_root: &Path, rel: &[String]) -> Option<PathBuf> {
    if rel.is_empty() {
        for cand in ["src/lib.zev", "src/main.zev", "lib.zev"] {
            let p = dep_root.join(cand);
            if p.exists() {
                return Some(p);
            }
        }
        return None;
    }
    let mut sub = PathBuf::new();
    for part in rel {
        sub.push(part);
    }
    sub.set_extension("zev");
    for base in [dep_root.join("src"), dep_root.to_path_buf()] {
        let cand = base.join(&sub);
        if cand.exists() {
            return Some(cand);
        }
    }
    for cand in ["src/lib.zev", "src/main.zev", "lib.zev"] {
        let p = dep_root.join(cand);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

fn resolve_std_in_root(std_root: &Path, rel: &[String]) -> Option<(PathBuf, Option<String>)> {
    let src_dir = std_root.join("src");
    if src_dir.is_dir()
        && let Some(found) = resolve_import_path_with_mod(&src_dir, rel) {
            return Some(found);
        }
    if std_root.is_dir()
        && let Some(found) = resolve_import_path_with_mod(std_root, rel) {
            return Some(found);
        }
    None
}

fn resolve_std_path(base_dir: &Path, path: &[String]) -> Option<(PathBuf, Option<String>)> {
    if path.len() < 2 {
        return None;
    }
    let rel = &path[1..];
    if let Ok(env_dir) = std::env::var("ZEV_STD_DIR")
        && !env_dir.is_empty()
            && let Some(found) = resolve_std_in_root(Path::new(&env_dir), rel) {
                return Some(found);
            }

    let start_dir_owned;
    let start_dir = if base_dir.as_os_str().is_empty() {
        start_dir_owned = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        start_dir_owned.as_path()
    } else {
        base_dir
    };

    let mut cur = Some(start_dir);
    while let Some(dir) = cur {
        let candidate = dir.join("std");
        if let Some(found) = resolve_std_in_root(&candidate, rel) {
            return Some(found);
        }
        cur = dir.parent();
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent() {
            for rel_std in [
                "std",
                "../lib/zev/std",
                "../share/zev/std",
                "../../std",
                "../../../std",
            ] {
                let candidate = exe_dir.join(rel_std);
                if let Some(found) = resolve_std_in_root(&candidate, rel) {
                    return Some(found);
                }
            }
        }

    #[cfg(debug_assertions)]
    {
        let dev_std = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../std");
        if let Some(found) = resolve_std_in_root(&dev_std, rel) {
            return Some(found);
        }
    }
    None
}

fn resolve_import_path_with_mod(base_dir: &Path, path: &[String]) -> Option<(PathBuf, Option<String>)> {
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
        return Some((exact, None));
    }

    // 2. Symbol import from module: math.add -> math.zev (module name = "math")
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
            return Some((parent_mod, path.get(path.len() - 2).cloned()));
        }
    }

    None
}
