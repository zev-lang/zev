use std::collections::{HashMap, HashSet};

use crate::ast::FuncDecl;
use crate::diag::{escape_json, Diagnostic};
use crate::lexer::TokenKind;
use crate::{fmt, lexer};

use super::json::Json;
use super::workspace::collect_module_scope;

const KEYWORDS: &[&str] = &[
    "fn", "struct", "enum", "let", "var", "ref", "mut", "if", "else", "while", "for", "in",
    "match", "break", "continue", "return", "region", "requires", "ensures", "import", "as",
    "true", "false",
];

const TYPES: &[&str] = &[
    "i64", "i32", "u64", "u8", "f64", "bool", "str", "StrBuf", "Vec", "Option", "Result",
];

const BUILTINS: &[(&str, &str)] = &[
    ("write_str", "fn write_str(s: str) -> i64"),
    ("eprint_str", "fn eprint_str(s: str) -> i64"),
    ("print_i64", "fn print_i64(n: i64) -> i64"),
    ("exit", "fn exit(code: i64) -> ()"),
    ("vec_new", "fn vec_new[T](r: region, cap: i64) -> Vec[T]"),
    ("vec_push", "fn vec_push[T](v: mut Vec[T], val: T) -> ()"),
    ("vec_get", "fn vec_get[T](v: ref Vec[T], idx: i64) -> T"),
    ("vec_set", "fn vec_set[T](v: mut Vec[T], idx: i64, val: T) -> ()"),
    ("vec_len", "fn vec_len[T](v: ref Vec[T]) -> i64"),
    ("vec_cap", "fn vec_cap[T](v: ref Vec[T]) -> i64"),
    ("vec_clear", "fn vec_clear[T](v: mut Vec[T]) -> ()"),
    ("vec_pop", "fn vec_pop[T](v: mut Vec[T]) -> T"),
    ("str_len", "fn str_len(s: str) -> i64"),
    ("str_eq", "fn str_eq(a: str, b: str) -> bool"),
    ("str_byte_at", "fn str_byte_at(s: str, idx: i64) -> u8"),
    ("str_slice", "fn str_slice(s: str, start: i64, end: i64) -> str"),
    ("argc", "fn argc() -> i64"),
    ("arg_at", "fn arg_at(i: i64) -> str"),
    ("sys_open_read", "fn sys_open_read(path: str) -> Result[i64, i64]"),
    ("sys_open_write", "fn sys_open_write(path: str) -> Result[i64, i64]"),
    ("sys_write_fd", "fn sys_write_fd(fd: i64, s: str) -> Result[i64, i64]"),
    ("sys_read_echo", "fn sys_read_echo(fd: i64) -> Result[i64, i64]"),
    ("sys_close", "fn sys_close(fd: i64) -> i64"),
    ("sys_tcp_listen", "fn sys_tcp_listen(port: i64) -> Result[i64, i64]"),
    ("sys_tcp_accept", "fn sys_tcp_accept(listen_fd: i64) -> Result[i64, i64]"),
    ("sys_tcp_connect", "fn sys_tcp_connect(port: i64) -> Result[i64, i64]"),
    ("sys_set_nonblock", "fn sys_set_nonblock(fd: i64) -> Result[i64, i64]"),
    ("sys_poll_read", "fn sys_poll_read(fd: i64, timeout_ms: i64) -> Result[i64, i64]"),
    ("sys_epoll_create", "fn sys_epoll_create() -> Result[i64, i64]"),
    ("sys_epoll_ctl", "fn sys_epoll_ctl(epfd: i64, op: i64, fd: i64) -> Result[i64, i64]"),
    ("sys_epoll_wait_one", "fn sys_epoll_wait_one(epfd: i64, timeout_ms: i64) -> Result[i64, i64]"),
    ("sys_ev_create", "fn sys_ev_create() -> Result[i64, i64]"),
    ("sys_ev_ctl", "fn sys_ev_ctl(evfd: i64, op: i64, fd: i64) -> Result[i64, i64]"),
    ("sys_ev_wait_one", "fn sys_ev_wait_one(evfd: i64, timeout_ms: i64) -> Result[i64, i64]"),
    ("sys_unlink", "fn sys_unlink(path: str) -> Result[i64, i64]"),
    ("sys_mkdir", "fn sys_mkdir(path: str) -> Result[i64, i64]"),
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

pub(super) fn handle_hover(docs: &HashMap<String, String>, params: Option<&Json>) -> Option<String> {
    let (uri, line, ch) = extract_uri_pos(params)?;
    let src = docs.get(uri)?;
    let word = word_at(src, line, ch)?;

    if let Some((_, sig)) = BUILTINS.iter().find(|(n, _)| *n == word) {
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
    format!("fn {}{}({}) -> {}", f.name, tp, ps.join(", "), f.ret_ty.name())
}

pub(super) fn handle_completion(docs: &HashMap<String, String>, params: Option<&Json>) -> String {
    let mut items: Vec<String> = Vec::new();
    for kw in KEYWORDS {
        items.push(format!(
            "{{\"label\":\"{}\",\"kind\":14}}",
            escape_json(kw)
        ));
    }
    for ty in TYPES {
        items.push(format!(
            "{{\"label\":\"{}\",\"kind\":25}}",
            escape_json(ty)
        ));
    }
    for (name, sig) in BUILTINS {
        items.push(format!(
            "{{\"label\":\"{}\",\"kind\":3,\"detail\":\"{}\"}}",
            escape_json(name),
            escape_json(sig)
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

pub(super) fn handle_definition(docs: &HashMap<String, String>, params: Option<&Json>) -> Option<String> {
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

pub(super) fn handle_signature_help(docs: &HashMap<String, String>, params: Option<&Json>) -> Option<String> {
    let (uri, line, ch) = extract_uri_pos(params)?;
    let src = docs.get(uri)?;
    let (callee, active_param) = find_call_context(src, line, ch)?;

    if let Some((_, sig)) = BUILTINS.iter().find(|(n, _)| *n == callee) {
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
pub(super) fn handle_semantic_tokens(docs: &HashMap<String, String>, params: Option<&Json>) -> String {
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
