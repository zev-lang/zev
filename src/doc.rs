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
        if line.starts_with("fn ") {
            if skip_test {
                skip_test = false;
                pending_doc.clear();
                continue;
            }
            let sig = line.split('{').next().unwrap_or(line).trim().to_string();
            let name = sig
                .strip_prefix("fn ")
                .unwrap_or("")
                .split(['(', '['])
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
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
        if line.starts_with("struct ") || line.starts_with("enum ") {
            let kind = if line.starts_with("struct ") { "struct" } else { "enum" };
            let sig = line.split('{').next().unwrap_or(line).trim().to_string();
            let name = sig
                .strip_prefix(kind)
                .unwrap_or("")
                .trim()
                .split('[')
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
        let txt = fs::read_to_string(direct)
            .map_err(|e| format!("failed to read '{}': {}", raw, e))?;
        return Ok((raw.to_string(), txt));
    }
    let segs: Vec<String> = raw.split('.').map(|s| s.to_string()).collect();
    if let Some(p) = crate::loader::resolve_import_path(Path::new("."), &segs) {
        let label = p.display().to_string();
        let txt = fs::read_to_string(&p)
            .map_err(|e| format!("failed to read '{}': {}", label, e))?;
        return Ok((label, txt));
    }
    Err(format!(
        "could not resolve doc target '{}' (expected a .zev file, std.<mod>, or package name)",
        raw
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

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
