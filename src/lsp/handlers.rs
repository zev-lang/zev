use std::collections::{HashMap, HashSet};

use crate::ast::FuncDecl;
use crate::diag::{Diagnostic, escape_json};
use crate::lexer::TokenKind;
use crate::{fmt, lexer};

use super::json::Json;
use super::workspace::collect_module_scope;

const KEYWORDS: &[&str] = &[
    "fn", "struct", "enum", "trait", "impl", "extern", "let", "var", "ref", "mut", "move", "if",
    "else", "while", "for", "in", "match", "break", "continue", "return", "region", "requires",
    "ensures", "import", "as", "true", "false",
];

const TYPES: &[&str] = &[
    "i64", "i32", "u64", "u8", "f64", "bool", "str", "StrBuf", "Vec", "Option", "Result",
];

fn extract_uri_pos(params: Option<&Json>) -> Option<(&str, usize, usize)> {
    let p = params?;
    let uri = p.get("textDocument")?.get("uri")?.as_str()?;
    let pos = p.get("position")?;
    let line = pos.get("line")?.as_u64()? as usize;
    let ch = pos.get("character")?.as_u64()? as usize;
    Some((uri, line, ch))
}

fn word_at(source: &str, line: usize, ch: usize) -> Option<&str> {
    let line_str = source.lines().nth(line)?;
    let bytes = line_str.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let idx = ch.min(bytes.len().saturating_sub(1));
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    if !is_word(bytes[idx]) {
        return None;
    }
    let mut start = idx;
    while start > 0 && is_word(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = idx + 1;
    while end < bytes.len() && is_word(bytes[end]) {
        end += 1;
    }
    Some(&line_str[start..end])
}

pub(super) fn handle_hover(
    docs: &HashMap<String, String>,
    params: Option<&Json>,
) -> Option<String> {
    let (uri, line, ch) = extract_uri_pos(params)?;
    let src = docs.get(uri)?;
    let word = word_at(src, line, ch)?;

    if let Some(sig) = crate::builtins::find_signature(word) {
        return Some(hover_code_block(sig));
    }
    for (_mod_uri, _mod_src, prog) in collect_module_scope(docs, uri) {
        if let Some(f) = prog.functions.iter().find(|f| f.name == word) {
            return Some(hover_code_block(&format_func_sig(f)));
        }
        if let Some(s) = prog.structs.iter().find(|s| s.name == word) {
            let fields: Vec<String> = s
                .fields
                .iter()
                .map(|f| format!("{}: {}", f.name, f.ty.name()))
                .collect();
            return Some(hover_code_block(&format!(
                "struct {} {{ {} }}",
                s.name,
                fields.join(", ")
            )));
        }
        if let Some(e) = prog.enums.iter().find(|e| e.name == word) {
            let vars: Vec<String> = e
                .variants
                .iter()
                .map(|v| match &v.payload {
                    Some(ty) => format!("{}({})", v.name, ty.name()),
                    None => v.name.clone(),
                })
                .collect();
            return Some(hover_code_block(&format!(
                "enum {} {{ {} }}",
                e.name,
                vars.join(", ")
            )));
        }
    }
    None
}

fn hover_code_block(sig: &str) -> String {
    let md = format!("```zev\n{}\n```", sig);
    format!(
        "{{\"contents\":{{\"kind\":\"markdown\",\"value\":\"{}\"}}}}",
        escape_json(&md)
    )
}

fn format_func_sig(f: &FuncDecl) -> String {
    let tp = if f.type_params.is_empty() {
        String::new()
    } else {
        format!("[{}]", f.type_params.join(", "))
    };
    let ps: Vec<String> = f
        .params
        .iter()
        .map(|p| format!("{}: {}", p.name, p.ty.name()))
        .collect();
    format!(
        "fn {}{}({}) -> {}",
        f.name,
        tp,
        ps.join(", "),
        f.ret_ty.name()
    )
}

pub(super) fn handle_completion(docs: &HashMap<String, String>, params: Option<&Json>) -> String {
    let mut items: Vec<String> = Vec::new();
    for kw in KEYWORDS {
        items.push(format!("{{\"label\":\"{}\",\"kind\":14}}", escape_json(kw)));
    }
    for ty in TYPES {
        items.push(format!("{{\"label\":\"{}\",\"kind\":25}}", escape_json(ty)));
    }
    for b in crate::builtins::ALL {
        items.push(format!(
            "{{\"label\":\"{}\",\"kind\":3,\"detail\":\"{}\"}}",
            escape_json(b.name),
            escape_json(b.signature)
        ));
    }
    if let Some((uri, _, _)) = extract_uri_pos(params) {
        let mut seen = HashSet::new();
        for (_mod_uri, _mod_src, prog) in collect_module_scope(docs, uri) {
            for f in &prog.functions {
                if seen.insert(f.name.clone()) {
                    items.push(format!(
                        "{{\"label\":\"{}\",\"kind\":3,\"detail\":\"{}\"}}",
                        escape_json(&f.name),
                        escape_json(&format_func_sig(f))
                    ));
                }
            }
            for s in &prog.structs {
                if seen.insert(s.name.clone()) {
                    items.push(format!(
                        "{{\"label\":\"{}\",\"kind\":22}}",
                        escape_json(&s.name)
                    ));
                }
            }
            for e in &prog.enums {
                if seen.insert(e.name.clone()) {
                    items.push(format!(
                        "{{\"label\":\"{}\",\"kind\":13}}",
                        escape_json(&e.name)
                    ));
                }
            }
        }
    }
    format!("[{}]", items.join(","))
}

pub(super) fn handle_definition(
    docs: &HashMap<String, String>,
    params: Option<&Json>,
) -> Option<String> {
    let (uri, line, ch) = extract_uri_pos(params)?;
    let src = docs.get(uri)?;
    let word = word_at(src, line, ch)?;
    for (mod_uri, mod_src, prog) in collect_module_scope(docs, uri) {
        let span = prog
            .functions
            .iter()
            .find(|f| f.name == word)
            .map(|f| f.span)
            .or_else(|| prog.structs.iter().find(|s| s.name == word).map(|s| s.span))
            .or_else(|| prog.enums.iter().find(|e| e.name == word).map(|e| e.span));
        if let Some(span) = span {
            let d = Diagnostic::new("", "", span);
            let (l, c) = d.line_col(&mod_src);
            let l0 = l.saturating_sub(1);
            let c0 = c.saturating_sub(1);
            return Some(format!(
                "{{\"uri\":\"{}\",\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}}}",
                escape_json(&mod_uri),
                l0,
                c0,
                l0,
                c0 + word.len()
            ));
        }
    }
    None
}

/// Find the enclosing function call name and active 0-based parameter index before `(line, ch)`.
fn find_call_context(source: &str, line: usize, ch: usize) -> Option<(String, usize)> {
    let line_str = source.lines().nth(line)?;
    let end = ch.min(line_str.len());
    let prefix = &line_str.as_bytes()[..end];
    let mut depth: usize = 0;
    let mut commas: usize = 0;
    let mut i = prefix.len();
    while i > 0 {
        i -= 1;
        match prefix[i] {
            b')' => depth += 1,
            b',' if depth == 0 => commas += 1,
            b'(' => {
                if depth == 0 {
                    // Read identifier immediately before '('
                    let mut name_end = i;
                    while name_end > 0 && prefix[name_end - 1].is_ascii_whitespace() {
                        name_end -= 1;
                    }
                    let mut name_start = name_end;
                    while name_start > 0
                        && (prefix[name_start - 1].is_ascii_alphanumeric()
                            || prefix[name_start - 1] == b'_')
                    {
                        name_start -= 1;
                    }
                    if name_start < name_end {
                        let name = std::str::from_utf8(&prefix[name_start..name_end]).ok()?;
                        return Some((name.to_string(), commas));
                    }
                    return None;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

pub(super) fn handle_signature_help(
    docs: &HashMap<String, String>,
    params: Option<&Json>,
) -> Option<String> {
    let (uri, line, ch) = extract_uri_pos(params)?;
    let src = docs.get(uri)?;
    let (callee, active_param) = find_call_context(src, line, ch)?;

    if let Some(sig) = crate::builtins::find_signature(&callee) {
        return Some(format!(
            "{{\"signatures\":[{{\"label\":\"{}\"}}],\"activeSignature\":0,\"activeParameter\":{}}}",
            escape_json(sig),
            active_param
        ));
    }
    for (_mod_uri, _mod_src, prog) in collect_module_scope(docs, uri) {
        if let Some(f) = prog.functions.iter().find(|f| f.name == callee) {
            let sig = format_func_sig(f);
            let pjson: Vec<String> = f
                .params
                .iter()
                .map(|p| {
                    format!(
                        "{{\"label\":\"{}: {}\"}}",
                        escape_json(&p.name),
                        escape_json(&p.ty.name())
                    )
                })
                .collect();
            return Some(format!(
                "{{\"signatures\":[{{\"label\":\"{}\",\"parameters\":[{}]}}],\"activeSignature\":0,\"activeParameter\":{}}}",
                escape_json(&sig),
                pjson.join(","),
                active_param
            ));
        }
    }
    None
}

/// Emit LSP delta-encoded semantic tokens matching legend:
///   0 = keyword, 1 = type, 2 = function, 3 = number, 4 = string, 5 = comment
pub(super) fn handle_semantic_tokens(
    docs: &HashMap<String, String>,
    params: Option<&Json>,
) -> String {
    let Some(uri) = params
        .and_then(|p| p.get("textDocument"))
        .and_then(|t| t.get("uri"))
        .and_then(Json::as_str)
    else {
        return "{\"data\":[]}".to_string();
    };
    let Some(src) = docs.get(uri) else {
        return "{\"data\":[]}".to_string();
    };
    let Ok(tokens) = lexer::lex(src) else {
        return "{\"data\":[]}".to_string();
    };

    let mut data: Vec<usize> = Vec::new();
    let mut prev_line = 0usize;
    let mut prev_col = 0usize;

    for (idx, tok) in tokens.iter().enumerate() {
        let token_type = match &tok.kind {
            TokenKind::Fn
            | TokenKind::Struct
            | TokenKind::Enum
            | TokenKind::Let
            | TokenKind::Var
            | TokenKind::Ref
            | TokenKind::Mut
            | TokenKind::If
            | TokenKind::Else
            | TokenKind::While
            | TokenKind::For
            | TokenKind::In
            | TokenKind::Match
            | TokenKind::Break
            | TokenKind::Continue
            | TokenKind::Return
            | TokenKind::Region
            | TokenKind::Unsafe
            | TokenKind::Defer
            | TokenKind::Const
            | TokenKind::Requires
            | TokenKind::Ensures
            | TokenKind::Import
            | TokenKind::As
            | TokenKind::True
            | TokenKind::False => Some(0),
            TokenKind::Int(_) | TokenKind::FloatBits(_) => Some(3),
            TokenKind::Str(_) => Some(4),
            TokenKind::Ident(name) => {
                if TYPES.contains(&name.as_str())
                    || name.starts_with(|c: char| c.is_ascii_uppercase())
                {
                    Some(1)
                } else if tokens
                    .get(idx + 1)
                    .is_some_and(|n| matches!(n.kind, TokenKind::LParen))
                {
                    Some(2)
                } else {
                    None
                }
            }
            _ => None,
        };

        let Some(tt) = token_type else {
            continue;
        };
        let d = Diagnostic::new("", "", tok.span);
        let (l, c) = d.line_col(src);
        let l0 = l.saturating_sub(1);
        let c0 = c.saturating_sub(1);
        let len = tok.span.end.saturating_sub(tok.span.start) as usize;
        if len == 0 {
            continue;
        }
        let delta_line = l0.saturating_sub(prev_line);
        let delta_start = if delta_line == 0 {
            c0.saturating_sub(prev_col)
        } else {
            c0
        };
        data.push(delta_line);
        data.push(delta_start);
        data.push(len);
        data.push(tt);
        data.push(0); // modifiers
        prev_line = l0;
        prev_col = c0;
    }

    let joined: Vec<String> = data.iter().map(|n| n.to_string()).collect();
    format!("{{\"data\":[{}]}}", joined.join(","))
}

pub(super) fn handle_formatting(docs: &HashMap<String, String>, params: Option<&Json>) -> String {
    let Some(uri) = params
        .and_then(|p| p.get("textDocument"))
        .and_then(|t| t.get("uri"))
        .and_then(Json::as_str)
    else {
        return "[]".to_string();
    };
    let Some(src) = docs.get(uri) else {
        return "[]".to_string();
    };
    let formatted = fmt::format_source(src);
    if formatted == *src {
        return "[]".to_string();
    }
    let last_line = src.lines().count();
    format!(
        "[{{\"range\":{{\"start\":{{\"line\":0,\"character\":0}},\"end\":{{\"line\":{},\"character\":0}}}},\"newText\":\"{}\"}}]",
        last_line + 1,
        escape_json(&formatted)
    )
}

fn byte_to_line_col(src: &str, byte_offset: usize) -> (usize, usize) {
    let clamped = byte_offset.min(src.len());
    let mut line = 1usize;
    let mut col = 1usize;
    for b in &src.as_bytes()[..clamped] {
        if *b == b'\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

fn lsp_range_for_span(src: &str, span: crate::diag::Span) -> String {
    let (sl, sc) = byte_to_line_col(src, span.start as usize);
    let (el, ec) = byte_to_line_col(src, span.end as usize);
    format!(
        "{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}",
        sl.saturating_sub(1),
        sc.saturating_sub(1),
        el.saturating_sub(1),
        ec.saturating_sub(1)
    )
}

/// Returns LSP `DocumentSymbol[]` for all top-level `struct`, `enum`, `trait`, `fn`, and `extern fn` declarations.
pub(super) fn handle_document_symbol(
    docs: &HashMap<String, String>,
    params: Option<&Json>,
) -> String {
    let Some(uri) = params
        .and_then(|p| p.get("textDocument"))
        .and_then(|t| t.get("uri"))
        .and_then(Json::as_str)
    else {
        return "[]".to_string();
    };
    let Some(src) = docs.get(uri) else {
        return "[]".to_string();
    };
    let Ok(tokens) = crate::lexer::lex(src) else {
        return "[]".to_string();
    };
    let Ok(prog) = crate::parser::parse(tokens) else {
        return "[]".to_string();
    };
    let mut syms = Vec::new();
    // LSP SymbolKind: Struct = 23, Enum = 10, Interface (Trait) = 11, Function = 12
    for s in &prog.structs {
        let r = lsp_range_for_span(src, s.span);
        syms.push(format!(
            "{{\"name\":\"{}\",\"kind\":23,\"range\":{},\"selectionRange\":{}}}",
            escape_json(&s.name),
            r,
            r
        ));
    }
    for e in &prog.enums {
        let r = lsp_range_for_span(src, e.span);
        syms.push(format!(
            "{{\"name\":\"{}\",\"kind\":10,\"range\":{},\"selectionRange\":{}}}",
            escape_json(&e.name),
            r,
            r
        ));
    }
    for t in &prog.traits {
        let r = lsp_range_for_span(src, t.span);
        syms.push(format!(
            "{{\"name\":\"{}\",\"kind\":11,\"range\":{},\"selectionRange\":{}}}",
            escape_json(&t.name),
            r,
            r
        ));
    }
    for ef in &prog.externs {
        let r = lsp_range_for_span(src, ef.span);
        syms.push(format!(
            "{{\"name\":\"{}\",\"kind\":12,\"range\":{},\"selectionRange\":{}}}",
            escape_json(&ef.name),
            r,
            r
        ));
    }
    for f in &prog.functions {
        let r = lsp_range_for_span(src, f.span);
        syms.push(format!(
            "{{\"name\":\"{}\",\"kind\":12,\"range\":{},\"selectionRange\":{}}}",
            escape_json(&f.name),
            r,
            r
        ));
    }
    format!("[{}]", syms.join(","))
}

/// Returns LSP `CodeAction[]` quick-fixes derived from `Diagnostic::fix`.
pub(super) fn handle_code_action(docs: &HashMap<String, String>, params: Option<&Json>) -> String {
    let Some(uri) = params
        .and_then(|p| p.get("textDocument"))
        .and_then(|t| t.get("uri"))
        .and_then(Json::as_str)
    else {
        return "[]".to_string();
    };
    let Some(src) = docs.get(uri) else {
        return "[]".to_string();
    };
    let req_line = params
        .and_then(|p| p.get("range"))
        .and_then(|r| r.get("start"))
        .and_then(|s| s.get("line"))
        .and_then(Json::as_u64)
        .map(|l| (l as usize) + 1);
    let diags = match crate::check_source(src) {
        Ok(_) => return "[]".to_string(),
        Err(ds) => ds,
    };
    let mut actions = Vec::new();
    for d in &diags {
        let Some(fix) = &d.fix else {
            continue;
        };
        if let Some(rl) = req_line {
            let (dl, _) = byte_to_line_col(src, fix.span.start as usize);
            if dl != rl {
                continue;
            }
        }
        let range = lsp_range_for_span(src, fix.span);
        let title = format!("Fix [{}]: replace with '{}'", d.code, fix.replacement);
        actions.push(format!(
            "{{\"title\":\"{}\",\"kind\":\"quickfix\",\"edit\":{{\"changes\":{{\"{}\":[{{\"range\":{},\"newText\":\"{}\"}}]}}}}}}",
            escape_json(&title),
            escape_json(uri),
            range,
            escape_json(&fix.replacement)
        ));
    }
    format!("[{}]", actions.join(","))
}

fn find_ident_spans(src: &str, target: &str) -> Vec<crate::diag::Span> {
    let Ok(tokens) = crate::lexer::lex(src) else {
        return Vec::new();
    };
    tokens
        .into_iter()
        .filter_map(|t| match t.kind {
            TokenKind::Ident(ref name) if name == target => Some(t.span),
            _ => None,
        })
        .collect()
}

fn ident_at_position(src: &str, params: Option<&Json>) -> Option<String> {
    let pos = params.and_then(|p| p.get("position"))?;
    let line = pos.get("line").and_then(Json::as_u64)? as usize;
    let ch = pos.get("character").and_then(Json::as_u64)? as usize;
    let off = line_col_to_byte(src, line, ch)?;
    let tokens = crate::lexer::lex(src).ok()?;
    tokens.into_iter().find_map(|t| match t.kind {
        TokenKind::Ident(name)
            if (t.span.start as usize) <= off && off <= (t.span.end as usize) =>
        {
            Some(name)
        }
        _ => None,
    })
}

fn line_col_to_byte(src: &str, target_line: usize, target_col: usize) -> Option<usize> {
    let mut line = 0usize;
    let mut col = 0usize;
    for (i, b) in src.bytes().enumerate() {
        if line == target_line && col == target_col {
            return Some(i);
        }
        if b == b'\n' {
            if line == target_line {
                return Some(i);
            }
            line += 1;
            col = 0;
        } else {
            col += 1;
        }
    }
    if line == target_line {
        Some(src.len())
    } else {
        None
    }
}

/// Returns LSP `Location[]` for all identifier occurrences in the current document.
pub(super) fn handle_references(docs: &HashMap<String, String>, params: Option<&Json>) -> String {
    let Some(uri) = params
        .and_then(|p| p.get("textDocument"))
        .and_then(|t| t.get("uri"))
        .and_then(Json::as_str)
    else {
        return "[]".to_string();
    };
    let Some(src) = docs.get(uri) else {
        return "[]".to_string();
    };
    let Some(name) = ident_at_position(src, params) else {
        return "[]".to_string();
    };
    let locs: Vec<String> = find_ident_spans(src, &name)
        .into_iter()
        .map(|sp| {
            format!(
                "{{\"uri\":\"{}\",\"range\":{}}}",
                escape_json(uri),
                lsp_range_for_span(src, sp)
            )
        })
        .collect();
    format!("[{}]", locs.join(","))
}

/// Returns an LSP `WorkspaceEdit` renaming all identifier occurrences in the current document.
pub(super) fn handle_rename(
    docs: &HashMap<String, String>,
    params: Option<&Json>,
) -> Option<String> {
    let uri = params
        .and_then(|p| p.get("textDocument"))
        .and_then(|t| t.get("uri"))
        .and_then(Json::as_str)?;
    let new_name = params
        .and_then(|p| p.get("newName"))
        .and_then(Json::as_str)?;
    let src = docs.get(uri)?;
    let old_name = ident_at_position(src, params)?;
    let edits: Vec<String> = find_ident_spans(src, &old_name)
        .into_iter()
        .map(|sp| {
            format!(
                "{{\"range\":{},\"newText\":\"{}\"}}",
                lsp_range_for_span(src, sp),
                escape_json(new_name)
            )
        })
        .collect();
    Some(format!(
        "{{\"changes\":{{\"{}\":[{}]}}}}",
        escape_json(uri),
        edits.join(",")
    ))
}
