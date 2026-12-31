//! Lightweight documentation extractor for `zev doc [target] [--compact|--json]`.
//! Prints public `fn`, `struct`, and `enum` signatures with optional 1-line summaries
//! derived from leading `//` comments so humans and AI agents spend minimal tokens.

use std::fs;
use std::path::Path;

use crate::diag::escape_json;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocItem {
    pub kind: &'static str,
    pub name: String,
    pub signature: String,
    pub summary: String,
    pub line: usize,
}

pub fn extract_docs(source: &str) -> Vec<DocItem> {
    let mut items = Vec::new();
    let mut pending_doc: Vec<String> = Vec::new();
    let mut skip_test = false;

    for (idx, raw) in source.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            pending_doc.clear();
            continue;
        }
        if let Some(comment) = line.strip_prefix("//") {
            let text = comment.trim().trim_start_matches('/').trim();
            if !text.is_empty() {
                pending_doc.push(text.to_string());
            }
            continue;
        }
        if line == "@test" {
            skip_test = true;
            pending_doc.clear();
            continue;
        }
        let (is_pub, decl) = if let Some(rest) = line.strip_prefix("pub ") {
            (true, rest.trim())
        } else {
            (false, line)
        };
        if decl.starts_with("fn ") {
            if skip_test {
                skip_test = false;
                pending_doc.clear();
                continue;
            }
            let sig = line.split('{').next().unwrap_or(line).trim().to_string();
            let name = decl
                .strip_prefix("fn ")
                .unwrap_or("")
                .split(['(', '['])
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            let _ = is_pub;
            items.push(DocItem {
                kind: "fn",
                name,
                signature: sig,
                summary: pending_doc.first().cloned().unwrap_or_default(),
                line: idx + 1,
            });
            pending_doc.clear();
            continue;
        }
        if decl.starts_with("struct ")
            || decl.starts_with("enum ")
            || decl.starts_with("trait ")
            || decl.starts_with("const ")
        {
            let kind = if decl.starts_with("struct ") {
                "struct"
            } else if decl.starts_with("enum ") {
                "enum"
            } else if decl.starts_with("trait ") {
                "trait"
            } else {
                "const"
            };
            let sig = line.split('{').next().unwrap_or(line).trim().to_string();
            let name = sig
                .strip_prefix("pub ")
                .unwrap_or(&sig)
                .trim()
                .strip_prefix(kind)
                .unwrap_or("")
                .trim()
                .split(['[', ':', '{', '='])
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            items.push(DocItem {
                kind,
                name,
                signature: sig,
                summary: pending_doc.first().cloned().unwrap_or_default(),
                line: idx + 1,
            });
            pending_doc.clear();
            continue;
        }
        skip_test = false;
        pending_doc.clear();
    }
    items
}

pub fn render_docs_human(target: &str, items: &[DocItem], compact: bool) -> String {
    if items.is_empty() {
        return format!("# {}\n(no public items)\n", target);
    }
    let mut out = format!("# {}\n", target);
    for it in items {
        if compact {
            if it.summary.is_empty() {
                out.push_str(&format!("{}\n", it.signature));
            } else {
                out.push_str(&format!("{}  // {}\n", it.signature, it.summary));
            }
        } else {
            out.push_str(&format!("\n- `{}` (line {})\n", it.signature, it.line));
            if !it.summary.is_empty() {
                out.push_str(&format!("  {}\n", it.summary));
            }
        }
    }
    out
}

pub fn render_docs_json(target: &str, items: &[DocItem]) -> String {
    let entries: Vec<String> = items
        .iter()
        .map(|it| {
            format!(
                "{{\"kind\":\"{}\",\"name\":\"{}\",\"signature\":\"{}\",\"summary\":\"{}\",\"line\":{}}}",
                it.kind,
                escape_json(&it.name),
                escape_json(&it.signature),
                escape_json(&it.summary),
                it.line
            )
        })
        .collect();
    format!(
        "{{\"target\":\"{}\",\"items\":[{}]}}",
        escape_json(target),
        entries.join(",")
    )
}

/// Resolve `std.<mod>`, `<pkg>`, or a file path to a readable `.zev` file.
pub fn resolve_doc_target(raw: &str) -> Result<(String, String), String> {
    let direct = Path::new(raw);
    if direct.is_file() {
        let txt =
            fs::read_to_string(direct).map_err(|e| format!("failed to read '{}': {}", raw, e))?;
        return Ok((raw.to_string(), txt));
    }
    let segs: Vec<String> = raw.split('.').map(|s| s.to_string()).collect();
    if let Some(p) = crate::loader::resolve_import_path(Path::new("."), &segs) {
        let label = p.display().to_string();
        let txt =
            fs::read_to_string(&p).map_err(|e| format!("failed to read '{}': {}", label, e))?;
        return Ok((label, txt));
    }
    Err(format!(
        "could not resolve doc target '{}' (expected a .zev file, std.<mod>, or package name)",
        raw
    ))
}

#[derive(Debug, Clone)]
pub struct MapHit {
    pub file: String,
    pub item: DocItem,
}

fn collect_zev_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<std::path::PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.starts_with('.') || matches!(name, "target" | "build" | "node_modules") {
            continue;
        }
        if p.is_dir() {
            collect_zev_files(&p, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some("zev") {
            out.push(p);
        }
    }
}

/// Search `.zev` files under `roots` (plus `builtins.rs` when `include_builtins` is true)
/// for items whose file path, name, or signature matches `query` (case-insensitive substring).
pub fn collect_map_hits(
    roots: &[&Path],
    query: Option<&str>,
    include_builtins: bool,
) -> Vec<MapHit> {
    let needle = query.map(|q| q.to_ascii_lowercase()).unwrap_or_default();
    let matches = |file: &str, sig: &str, name: &str| -> bool {
        if needle.is_empty() {
            return true;
        }
        file.to_ascii_lowercase().contains(&needle)
            || sig.to_ascii_lowercase().contains(&needle)
            || name.to_ascii_lowercase().contains(&needle)
    };
    let mut hits = Vec::new();
    if include_builtins {
        for b in crate::builtins::ALL {
            if matches("builtin", b.signature, b.name) {
                hits.push(MapHit {
                    file: "builtin".to_string(),
                    item: DocItem {
                        kind: "fn",
                        name: b.name.to_string(),
                        signature: b.signature.to_string(),
                        summary: String::new(),
                        line: 0,
                    },
                });
            }
        }
    }
    let mut files = Vec::new();
    for root in roots {
        if root.is_file() {
            files.push(root.to_path_buf());
        } else if root.is_dir() {
            collect_zev_files(root, &mut files);
        }
    }
    for f in files {
        let Ok(src) = fs::read_to_string(&f) else {
            continue;
        };
        let label = f.display().to_string();
        for item in extract_docs(&src) {
            if matches(&label, &item.signature, &item.name) {
                hits.push(MapHit {
                    file: label.clone(),
                    item,
                });
            }
        }
    }
    hits
}

pub fn render_map_human(hits: &[MapHit]) -> String {
    if hits.is_empty() {
        return "(no matching items)\n".to_string();
    }
    let mut out = String::new();
    for h in hits {
        if h.item.line > 0 {
            out.push_str(&format!(
                "{}:{}: {}\n",
                h.file, h.item.line, h.item.signature
            ));
        } else {
            out.push_str(&format!("{}: {}\n", h.file, h.item.signature));
        }
    }
    out
}

pub fn render_map_json(hits: &[MapHit]) -> String {
    let entries: Vec<String> = hits
        .iter()
        .map(|h| {
            format!(
                "{{\"file\":\"{}\",\"line\":{},\"kind\":\"{}\",\"name\":\"{}\",\"signature\":\"{}\"}}",
                escape_json(&h.file),
                h.item.line,
                h.item.kind,
                escape_json(&h.item.name),
                escape_json(&h.item.signature)
            )
        })
        .collect();
    format!("[{}]", entries.join(","))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerHit {
    pub file: String,
    pub line: usize,
    pub col: usize,
    pub snippet: String,
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Find call sites `<sym>(...)` in `source`, skipping `//` comments, string literals,
/// identifier prefixes/suffixes (`add` vs `add_one`/`my_add`), and `fn <sym>(` declarations.
pub fn find_callers_in_source(file: &str, source: &str, sym: &str) -> Vec<CallerHit> {
    if sym.is_empty() {
        return Vec::new();
    }
    let sym_bytes = sym.as_bytes();
    let mut hits = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let bytes = line.as_bytes();
        let mut i = 0usize;
        let mut in_str = false;
        let mut escaped = false;
        while i < bytes.len() {
            let b = bytes[i];
            if in_str {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_str = false;
                }
                i += 1;
                continue;
            }
            if b == b'"' {
                in_str = true;
                i += 1;
                continue;
            }
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                break;
            }
            if i + sym_bytes.len() <= bytes.len() && &bytes[i..i + sym_bytes.len()] == sym_bytes {
                let prev_ok = i == 0 || !is_ident_byte(bytes[i - 1]);
                let mut after = i + sym_bytes.len();
                let next_ok = after < bytes.len() && !is_ident_byte(bytes[after]);
                if prev_ok && next_ok {
                    while after < bytes.len() && (bytes[after] == b' ' || bytes[after] == b'\t') {
                        after += 1;
                    }
                    let is_call =
                        after < bytes.len() && (bytes[after] == b'(' || bytes[after] == b'[');
                    let prefix = line[..i].trim_end();
                    let is_decl = prefix.ends_with("fn")
                        && prefix
                            .len()
                            .checked_sub(2)
                            .is_none_or(|p| p == 0 || !is_ident_byte(prefix.as_bytes()[p - 1]));
                    if is_call && !is_decl {
                        hits.push(CallerHit {
                            file: file.to_string(),
                            line: idx + 1,
                            col: i + 1,
                            snippet: line.trim().to_string(),
                        });
                    }
                    i += sym_bytes.len();
                    continue;
                }
            }
            i += 1;
        }
    }
    hits
}

pub fn collect_show(
    roots: &[&Path],
    sym: &str,
    want_sig: bool,
    want_callers: bool,
) -> (Vec<MapHit>, Vec<CallerHit>) {
    let target = sym.rsplit('.').next().unwrap_or(sym);
    let mut defs = Vec::new();
    let mut callers = Vec::new();
    if want_sig {
        for b in crate::builtins::ALL {
            if b.name == target {
                defs.push(MapHit {
                    file: "builtin".to_string(),
                    item: DocItem {
                        kind: "fn",
                        name: b.name.to_string(),
                        signature: b.signature.to_string(),
                        summary: String::new(),
                        line: 0,
                    },
                });
            }
        }
    }
    let mut files = Vec::new();
    for root in roots {
        if root.is_file() {
            files.push(root.to_path_buf());
        } else if root.is_dir() {
            collect_zev_files(root, &mut files);
        }
    }
    for f in files {
        let Ok(src) = fs::read_to_string(&f) else {
            continue;
        };
        let label = f.display().to_string();
        if want_sig {
            for item in extract_docs(&src) {
                if item.name == target {
                    defs.push(MapHit {
                        file: label.clone(),
                        item,
                    });
                }
            }
        }
        if want_callers {
            callers.extend(find_callers_in_source(&label, &src, target));
        }
    }
    (defs, callers)
}

pub fn render_show_human(
    sym: &str,
    defs: &[MapHit],
    callers: &[CallerHit],
    want_sig: bool,
    want_callers: bool,
) -> String {
    let mut out = String::new();
    if want_sig {
        if defs.is_empty() {
            out.push_str(&format!("# {} (no definitions found)\n", sym));
        } else {
            for d in defs {
                if d.item.line > 0 {
                    out.push_str(&format!(
                        "{}:{}: {}\n",
                        d.file, d.item.line, d.item.signature
                    ));
                } else {
                    out.push_str(&format!("{}: {}\n", d.file, d.item.signature));
                }
                if !d.item.summary.is_empty() {
                    out.push_str(&format!("  // {}\n", d.item.summary));
                }
            }
        }
    }
    if want_callers {
        if want_sig && !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("callers ({}):\n", callers.len()));
        for c in callers {
            out.push_str(&format!(
                "  {}:{}:{}: {}\n",
                c.file, c.line, c.col, c.snippet
            ));
        }
    }
    out
}

pub fn render_show_json(sym: &str, defs: &[MapHit], callers: &[CallerHit]) -> String {
    let d_json = render_map_json(defs);
    let c_entries: Vec<String> = callers
        .iter()
        .map(|c| {
            format!(
                "{{\"file\":\"{}\",\"line\":{},\"col\":{},\"snippet\":\"{}\"}}",
                escape_json(&c.file),
                c.line,
                c.col,
                escape_json(&c.snippet)
            )
        })
        .collect();
    format!(
        "{{\"symbol\":\"{}\",\"defs\":{},\"callers\":[{}]}}",
        escape_json(sym),
        d_json,
        c_entries.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_callers_skipping_decls_comments_and_strings() {
        let src = r#"
fn add(a: i64, b: i64) -> i64 {
    return a + b
}
fn add_one(x: i64) -> i64 {
    // add(1, 2)
    let msg = "add(3, 4)"
    let _ = msg
    return add(x, 1)
}
fn other(x: i64) -> i64 {
    return my_add(x, 2) + obj.add(x, 3)
}
"#;
        let hits = find_callers_in_source("sample.zev", src, "add");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].line, 9);
        assert_eq!(hits[1].line, 12);
        assert!(hits[1].snippet.contains("obj.add(x, 3)"));
    }

    #[test]
    fn extracts_sigs_summaries_and_skips_tests() {
        let src = r#"
// Add two numbers.
fn add(a: i64, b: i64) -> i64 {
    return a + b
}

// A 2D point.
struct Point {
    x: i64,
    y: i64,
}

@test
fn test_add() -> i64 {
    return 0
}
"#;
        let items = extract_docs(src);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "add");
        assert_eq!(items[0].summary, "Add two numbers.");
        assert_eq!(items[1].kind, "struct");
        assert_eq!(items[1].name, "Point");
        let j = render_docs_json("sample.zev", &items);
        assert!(j.contains("\"name\":\"add\""));
        assert!(j.contains("\"name\":\"Point\""));
    }
}
