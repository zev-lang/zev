use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::ast::Program;
use crate::diag::{escape_json, Diagnostic};
use crate::{lexer, parser};

use super::write_message;

fn find_project_entry_uri(file_uri: &str) -> Option<String> {
    let path = uri_to_path(file_uri)?;
    let mut dir = path.parent();
    while let Some(d) = dir {
        let toml_path = d.join("zev.toml");
        if let Ok(text) = fs::read_to_string(&toml_path) {
            for raw in text.lines() {
                let line = raw.trim();
                if line.starts_with("entry") {
                    if let Some((_, val)) = line.split_once('=') {
                        let entry = val.trim().trim_matches('"').trim_matches('\'');
                        let entry_path = d.join(entry);
                        if entry_path.exists() {
                            return Some(path_to_uri(&entry_path));
                        }
                    }
                }
            }
            if d.join("src/main.zev").exists() {
                return Some(path_to_uri(&d.join("src/main.zev")));
            }
            if d.join("src/lib.zev").exists() {
                return Some(path_to_uri(&d.join("src/lib.zev")));
            }
            return None;
        }
        dir = d.parent();
    }
    None
}

pub(super) fn check_buffer_with_imports(
    docs: &HashMap<String, String>,
    uri: &str,
    source: &str,
) -> Result<Vec<Diagnostic>, Vec<Diagnostic>> {
    // If this file belongs to a `zev.toml` project, check from the project entry point
    // so sibling modules and `fn main()` resolve accurately.
    let root_uri = find_project_entry_uri(uri).unwrap_or_else(|| uri.to_string());
    let root_src_owned: String;
    let root_source = if root_uri == uri {
        source
    } else if let Some(open) = docs.get(&root_uri) {
        open.as_str()
    } else if let Some(rpath) = uri_to_path(&root_uri) {
        match fs::read_to_string(rpath) {
            Ok(t) => {
                root_src_owned = t;
                root_src_owned.as_str()
            }
            Err(_) => source,
        }
    } else {
        source
    };

    let tokens = lexer::lex(root_source)?;
    let mut prog = parser::parse(tokens)?;
    for f in &mut prog.functions {
        if f.file.is_none() {
            f.file = Some(root_uri.clone());
        }
    }

    // Merge declarations from transitively imported modules (using unsaved `source` for `uri`).
    if !prog.imports.is_empty() {
        let mut visited = HashSet::new();
        visited.insert(root_uri.clone());
        let mut stack: Vec<String> = Vec::new();
        for imp in &prog.imports {
            if let Some(dep_path) = resolve_import_path(&root_uri, &imp.path) {
                stack.push(path_to_uri(&dep_path));
            }
        }
        let mut dep_structs = Vec::new();
        let mut dep_enums = Vec::new();
        let mut dep_externs = Vec::new();
        let mut dep_funcs = Vec::new();
        while let Some(dep_uri) = stack.pop() {
            if !visited.insert(dep_uri.clone()) {
                continue;
            }
            let dep_src = if dep_uri == uri {
                source.to_string()
            } else if let Some(open) = docs.get(&dep_uri) {
                open.clone()
            } else if let Some(path) = uri_to_path(&dep_uri) {
                let Ok(text) = fs::read_to_string(path) else {
                    continue;
                };
                text
            } else {
                continue;
            };
            let Some(dep_prog) = parse_program_best_effort(&dep_src) else {
                continue;
            };
            for imp in &dep_prog.imports {
                if let Some(next_path) = resolve_import_path(&dep_uri, &imp.path) {
                    stack.push(path_to_uri(&next_path));
                }
            }
            dep_structs.extend(dep_prog.structs);
            dep_enums.extend(dep_prog.enums);
            dep_externs.extend(dep_prog.externs);
            for mut f in dep_prog.functions {
                if f.file.is_none() {
                    f.file = Some(dep_uri.clone());
                }
                dep_funcs.push(f);
            }
        }
        dep_structs.extend(prog.structs);
        dep_enums.extend(prog.enums);
        dep_externs.extend(prog.externs);
        dep_funcs.extend(prog.functions);
        prog.structs = dep_structs;
        prog.enums = dep_enums;
        prog.externs = dep_externs;
        prog.functions = dep_funcs;
        prog.imports.clear();
    }

    crate::mono::monomorphize(&mut prog)?;
    let _ = crate::sema::check(&prog)?;
    let warnings = crate::sema::collect_warnings(&prog);
    Ok(warnings)
}

pub(super) fn publish_diagnostics(
    writer: &mut impl Write,
    docs: &HashMap<String, String>,
    uri: &str,
    source: &str,
) -> io::Result<()> {
    let diags = match check_buffer_with_imports(docs, uri, source) {
        Ok(w) => w,
        Err(d) => d,
    };
    let is_lib_path = uri.contains("/std/")
        || uri.contains("/packages/")
        || uri.ends_with("/src/lib.zev")
        || uri.ends_with("lex_core.zev");
    let items: Vec<String> = diags
        .iter()
        .filter(|d| !(is_lib_path && d.code == "Z1002"))
        .filter(|d| d.file.as_deref().is_none_or(|f| f == uri))
        .map(|d| diagnostic_to_lsp(d, source))
        .collect();
    let notif = format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":\"{}\",\"diagnostics\":[{}]}}}}",
        escape_json(uri),
        items.join(",")
    );
    write_message(writer, &notif)
}

fn diagnostic_to_lsp(d: &Diagnostic, source: &str) -> String {
    let (line, col) = d.line_col(source);
    let l0 = line.saturating_sub(1);
    let c0 = col.saturating_sub(1);
    let span_len = d.span.end.saturating_sub(d.span.start).max(1) as usize;
    let message = match &d.help {
        Some(h) => format!("{}\nhelp: {}", d.message, h),
        None => d.message.clone(),
    };
    let severity = if d.is_warning { 2 } else { 1 };
    let related = if d.notes.is_empty() {
        String::new()
    } else {
        let items: Vec<String> = d
            .notes
            .iter()
            .map(|n| {
                let nuri = n.file.as_deref().unwrap_or("");
                let (nl, nc) = d.line_col(source);
                let _ = (nl, nc);
                let nsrc_owned;
                let nsrc = if let Some(f) = n.file.as_deref()
                    && let Some(p) = uri_to_path(f)
                    && let Ok(t) = fs::read_to_string(p)
                {
                    nsrc_owned = t;
                    nsrc_owned.as_str()
                } else {
                    source
                };
                let start = (n.span.start as usize).min(nsrc.len());
                let (mut rline, mut rcol) = (0usize, 0usize);
                for b in nsrc[..start].bytes() {
                    if b == b'\n' {
                        rline += 1;
                        rcol = 0;
                    } else {
                        rcol += 1;
                    }
                }
                let rlen = n.span.end.saturating_sub(n.span.start).max(1) as usize;
                format!(
                    "{{\"location\":{{\"uri\":\"{}\",\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}}},\"message\":\"{}\"}}",
                    escape_json(nuri),
                    rline,
                    rcol,
                    rline,
                    rcol + rlen,
                    escape_json(&n.label)
                )
            })
            .collect();
        format!(",\"relatedInformation\":[{}]", items.join(","))
    };
    format!(
        "{{\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"severity\":{},\"code\":\"{}\",\"source\":\"zev\",\"message\":\"{}\"{}}}",
        l0,
        c0,
        l0,
        c0 + span_len,
        severity,
        escape_json(d.code),
        escape_json(&message),
        related
    )
}

pub(super) fn parse_program_best_effort(source: &str) -> Option<Program> {
    let tokens = lexer::lex(source).ok()?;
    parser::parse(tokens).ok()
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    uri.strip_prefix("file://").map(PathBuf::from)
}

pub(super) fn path_to_uri(path: &Path) -> String {
    let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    format!("file://{}", abs.to_string_lossy())
}

fn resolve_import_path(base_uri: &str, segs: &[String]) -> Option<PathBuf> {
    let base_path = uri_to_path(base_uri)?;
    let base_dir = base_path.parent().unwrap_or_else(|| Path::new("."));
    crate::loader::resolve_import_path(base_dir, segs)
}

/// Collect `(uri, source, Program)` for `root_uri` and all transitively imported modules.
pub(super) fn collect_module_scope(docs: &HashMap<String, String>, root_uri: &str) -> Vec<(String, String, Program)> {
    let mut out = Vec::new();
    let mut visited = HashSet::new();
    let mut stack = vec![root_uri.to_string()];

    while let Some(uri) = stack.pop() {
        if !visited.insert(uri.clone()) {
            continue;
        }
        let src = if let Some(open) = docs.get(&uri) {
            open.clone()
        } else if let Some(path) = uri_to_path(&uri) {
            let Ok(text) = fs::read_to_string(path) else {
                continue;
            };
            text
        } else {
            continue;
        };
        let Some(prog) = parse_program_best_effort(&src) else {
            continue;
        };
        for imp in &prog.imports {
            if let Some(dep_path) = resolve_import_path(&uri, &imp.path) {
                stack.push(path_to_uri(&dep_path));
            }
        }
        out.push((uri, src, prog));
    }
    out
}

