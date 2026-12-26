//! Zero-dependency stdio JSON-RPC Language Server (`zev lsp`).
//!
//! Uses only Rust `std` and reuses Zev's in-memory `lexer`, `parser`, `check_source`,
//! and `fmt::format_source` for:
//! - Live unsaved-buffer diagnostics (`textDocument/publishDiagnostics`)
//! - Hover signatures (`textDocument/hover`)
//! - Autocomplete (`textDocument/completion`)
//! - Go-to-definition (`textDocument/definition`)
//! - Formatting (`textDocument/formatting`)

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use crate::ast::{FuncDecl, Program};
use crate::diag::Diagnostic;
use crate::lexer::TokenKind;
use crate::{fmt, lexer, parser};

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
];

pub fn run_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    let mut docs: HashMap<String, String> = HashMap::new();
    let mut shutdown = false;

    while let Some(body) = read_message(&mut reader)? {
        let Some(msg) = parse_json(&body) else {
            continue;
        };
        let method = msg.get("method").and_then(Json::as_str).unwrap_or("");
        let id = msg.get("id");
        let params = msg.get("params");

        match method {
            "initialize" => {
                if let Some(id) = id {
                    let result = concat!(
                        "{",
                        "\"capabilities\":{",
                        "\"textDocumentSync\":1,",
                        "\"hoverProvider\":true,",
                        "\"completionProvider\":{\"triggerCharacters\":[\".\",\"@\"]},",
                        "\"definitionProvider\":true,",
                        "\"documentFormattingProvider\":true,",
                        "\"signatureHelpProvider\":{\"triggerCharacters\":[\"(\",\",\"]},",
                        "\"semanticTokensProvider\":{",
                        "\"legend\":{\"tokenTypes\":[\"keyword\",\"type\",\"function\",\"number\",\"string\",\"comment\"],\"tokenModifiers\":[]},",
                        "\"full\":true",
                        "}",
                        "},",
                        "\"serverInfo\":{\"name\":\"zev-lsp\",\"version\":\"0.1.0\"}",
                        "}"
                    );
                    write_response(&mut writer, id, result)?;
                }
            }
            "initialized" => {}
            "shutdown" => {
                shutdown = true;
                if let Some(id) = id {
                    write_response(&mut writer, id, "null")?;
                }
            }
            "exit" => {
                let _ = shutdown;
                break;
            }
            "textDocument/didOpen" => {
                if let Some(td) = params.and_then(|p| p.get("textDocument"))
                    && let (Some(uri), Some(text)) = (
                        td.get("uri").and_then(Json::as_str),
                        td.get("text").and_then(Json::as_str),
                    ) {
                        docs.insert(uri.to_string(), text.to_string());
                        publish_diagnostics(&mut writer, &docs, uri, text)?;
                    }
            }
            "textDocument/didChange" => {
                if let Some(p) = params {
                    let uri = p
                        .get("textDocument")
                        .and_then(|t| t.get("uri"))
                        .and_then(Json::as_str);
                    let text = p
                        .get("contentChanges")
                        .and_then(Json::as_array)
                        .and_then(|arr| arr.last())
                        .and_then(|c| c.get("text"))
                        .and_then(Json::as_str);
                    if let (Some(uri), Some(text)) = (uri, text) {
                        docs.insert(uri.to_string(), text.to_string());
                        publish_diagnostics(&mut writer, &docs, uri, text)?;
                    }
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get("uri"))
                    .and_then(Json::as_str)
                {
                    docs.remove(uri);
                    let notif = format!(
                        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":\"{}\",\"diagnostics\":[]}}}}",
                        escape_json(uri)
                    );
                    write_message(&mut writer, &notif)?;
                }
            }
            "textDocument/hover" => {
                if let Some(id) = id {
                    let res = handle_hover(&docs, params).unwrap_or_else(|| "null".to_string());
                    write_response(&mut writer, id, &res)?;
                }
            }
            "textDocument/completion" => {
                if let Some(id) = id {
                    let res = handle_completion(&docs, params);
                    write_response(&mut writer, id, &res)?;
                }
            }
            "textDocument/definition" => {
                if let Some(id) = id {
                    let res = handle_definition(&docs, params).unwrap_or_else(|| "null".to_string());
                    write_response(&mut writer, id, &res)?;
                }
            }
            "textDocument/formatting" => {
                if let Some(id) = id {
                    let res = handle_formatting(&docs, params);
                    write_response(&mut writer, id, &res)?;
                }
            }
            "textDocument/signatureHelp" => {
                if let Some(id) = id {
                    let res =
                        handle_signature_help(&docs, params).unwrap_or_else(|| "null".to_string());
                    write_response(&mut writer, id, &res)?;
                }
            }
            "textDocument/semanticTokens/full" => {
                if let Some(id) = id {
                    let res = handle_semantic_tokens(&docs, params);
                    write_response(&mut writer, id, &res)?;
                }
            }
            _ => {
                if let Some(id) = id {
                    write_response(&mut writer, id, "null")?;
                }
            }
        }
    }
    Ok(())
}

fn read_message(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
            content_length = rest.trim().parse::<usize>().ok();
        }
    }
    let Some(len) = content_length else {
        return Ok(None);
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn write_message(writer: &mut impl Write, json: &str) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n{}", json.len(), json)?;
    writer.flush()
}

fn write_response(writer: &mut impl Write, id: &Json, result_json: &str) -> io::Result<()> {
    let resp = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
        id.to_json_string(),
        result_json
    );
    write_message(writer, &resp)
}

fn check_buffer_with_imports(
    docs: &HashMap<String, String>,
    uri: &str,
    source: &str,
) -> Result<(), Vec<Diagnostic>> {
    let tokens = lexer::lex(source)?;
    let mut prog = parser::parse(tokens)?;

    // Merge declarations from transitively imported modules (skipping root, which uses unsaved `source`).
    if !prog.imports.is_empty() {
        let mut visited = HashSet::new();
        visited.insert(uri.to_string());
        let mut stack: Vec<String> = Vec::new();
        for imp in &prog.imports {
            if let Some(dep_path) = resolve_import_path(uri, &imp.path) {
                stack.push(path_to_uri(&dep_path));
            }
        }
        let mut dep_structs = Vec::new();
        let mut dep_enums = Vec::new();
        let mut dep_funcs = Vec::new();
        while let Some(dep_uri) = stack.pop() {
            if !visited.insert(dep_uri.clone()) {
                continue;
            }
            let dep_src = if let Some(open) = docs.get(&dep_uri) {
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
            dep_funcs.extend(dep_prog.functions);
        }
        dep_structs.extend(prog.structs);
        dep_enums.extend(prog.enums);
        dep_funcs.extend(prog.functions);
        prog.structs = dep_structs;
        prog.enums = dep_enums;
        prog.functions = dep_funcs;
        prog.imports.clear();
    }

    crate::mono::monomorphize(&mut prog)?;
    let _ = crate::sema::check(&prog)?;
    Ok(())
}

fn publish_diagnostics(
    writer: &mut impl Write,
    docs: &HashMap<String, String>,
    uri: &str,
    source: &str,
) -> io::Result<()> {
    let diags = match check_buffer_with_imports(docs, uri, source) {
        Ok(_) => Vec::new(),
        Err(d) => d,
    };
    let is_lib_path = uri.contains("/std/") || uri.ends_with("lex_core.zev");
    let items: Vec<String> = diags
        .iter()
        .filter(|d| !(is_lib_path && d.code == "Z1002"))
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
    format!(
        "{{\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"severity\":1,\"code\":\"{}\",\"source\":\"zev\",\"message\":\"{}\"}}",
        l0,
        c0,
        l0,
        c0 + span_len,
        escape_json(d.code),
        escape_json(&message)
    )
}

fn parse_program_best_effort(source: &str) -> Option<Program> {
    let tokens = lexer::lex(source).ok()?;
    parser::parse(tokens).ok()
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    uri.strip_prefix("file://").map(PathBuf::from)
}

fn path_to_uri(path: &Path) -> String {
    let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    format!("file://{}", abs.to_string_lossy())
}

fn resolve_import_path(base_uri: &str, segs: &[String]) -> Option<PathBuf> {
    let base_path = uri_to_path(base_uri)?;
    let base_dir = base_path.parent().unwrap_or_else(|| Path::new("."));
    let mut dep = base_dir.to_path_buf();
    for seg in segs {
        dep.push(seg);
    }
    dep.set_extension("zev");
    if dep.exists() {
        return Some(dep);
    }
    if segs.first().map(|s| s.as_str()) == Some("std") {
        // Fallback 1: walk ancestor directories of the importing file (finds repo/project `std/`)
        for anc in base_dir.ancestors() {
            let mut anc_dep = anc.to_path_buf();
            for seg in segs {
                anc_dep.push(seg);
            }
            anc_dep.set_extension("zev");
            if anc_dep.exists() {
                return Some(anc_dep);
            }
        }
        // Fallback 2: CWD/std/...
        let mut cwd_dep = PathBuf::new();
        for seg in segs {
            cwd_dep.push(seg);
        }
        cwd_dep.set_extension("zev");
        if cwd_dep.exists() {
            return Some(cwd_dep);
        }
        // Fallback 3: repo root relative to target/{debug,release}/zev
        if let Ok(exe) = std::env::current_exe() {
            let mut root = exe;
            for _ in 0..3 {
                root.pop();
            }
            let mut exe_dep = root;
            for seg in segs {
                exe_dep.push(seg);
            }
            exe_dep.set_extension("zev");
            if exe_dep.exists() {
                return Some(exe_dep);
            }
        }
    }
    None
}

/// Collect `(uri, source, Program)` for `root_uri` and all transitively imported modules.
fn collect_module_scope(docs: &HashMap<String, String>, root_uri: &str) -> Vec<(String, String, Program)> {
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

fn handle_hover(docs: &HashMap<String, String>, params: Option<&Json>) -> Option<String> {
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

fn handle_completion(docs: &HashMap<String, String>, params: Option<&Json>) -> String {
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

fn handle_definition(docs: &HashMap<String, String>, params: Option<&Json>) -> Option<String> {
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

fn handle_signature_help(docs: &HashMap<String, String>, params: Option<&Json>) -> Option<String> {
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
fn handle_semantic_tokens(docs: &HashMap<String, String>, params: Option<&Json>) -> String {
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

fn handle_formatting(docs: &HashMap<String, String>, params: Option<&Json>) -> String {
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

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

// --- Minimal zero-dependency JSON parser for LSP payloads ---

#[derive(Debug, Clone)]
enum Json {
    Null,
    Bool(bool),
    Num(i64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Num(n) if *n >= 0 => Some(*n as u64),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    fn to_json_string(&self) -> String {
        match self {
            Json::Null => "null".to_string(),
            Json::Bool(b) => b.to_string(),
            Json::Num(n) => n.to_string(),
            Json::Str(s) => format!("\"{}\"", escape_json(s)),
            Json::Arr(a) => {
                let items: Vec<String> = a.iter().map(Json::to_json_string).collect();
                format!("[{}]", items.join(","))
            }
            Json::Obj(p) => {
                let items: Vec<String> = p
                    .iter()
                    .map(|(k, v)| format!("\"{}\":{}", escape_json(k), v.to_json_string()))
                    .collect();
                format!("{{{}}}", items.join(","))
            }
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

fn parse_json(s: &str) -> Option<Json> {
    let mut p = JsonParser {
        bytes: s.as_bytes(),
        pos: 0,
    };
    p.parse_value()
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Option<Json> {
        match self.peek()? {
            b'"' => self.parse_string().map(Json::Str),
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b't' => self.expect_lit(b"true").map(|_| Json::Bool(true)),
            b'f' => self.expect_lit(b"false").map(|_| Json::Bool(false)),
            b'n' => self.expect_lit(b"null").map(|_| Json::Null),
            b'-' | b'0'..=b'9' => self.parse_number().map(Json::Num),
            _ => None,
        }
    }

    fn expect_lit(&mut self, lit: &[u8]) -> Option<()> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Some(())
        } else {
            None
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.bytes.get(self.pos)? != &b'"' {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return Some(out);
            }
            if b == b'\\' {
                let esc = *self.bytes.get(self.pos)?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        if self.pos + 4 <= self.bytes.len() {
                            if let Ok(hex) = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                                && let Ok(cp) = u32::from_str_radix(hex, 16)
                                    && let Some(ch) = char::from_u32(cp) {
                                        out.push(ch);
                                    }
                            self.pos += 4;
                        }
                    }
                    other => out.push(other as char),
                }
            } else {
                out.push(b as char);
            }
        }
        None
    }

    fn parse_number(&mut self) -> Option<i64> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        // Skip fractional/exponent parts if present
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        s.split('.').next()?.parse::<i64>().ok()
    }

    fn parse_array(&mut self) -> Option<Json> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        if self.peek()? == b']' {
            self.pos += 1;
            return Some(Json::Arr(items));
        }
        loop {
            items.push(self.parse_value()?);
            match self.peek()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Some(Json::Arr(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_object(&mut self) -> Option<Json> {
        self.pos += 1; // '{'
        let mut pairs = Vec::new();
        if self.peek()? == b'}' {
            self.pos += 1;
            return Some(Json::Obj(pairs));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            if self.peek()? != b':' {
                return None;
            }
            self.pos += 1;
            let val = self.parse_value()?;
            pairs.push((key, val));
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Some(Json::Obj(pairs));
                }
                _ => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_roundtrip_and_lookup() {
        let j = parse_json(r#"{"id":1,"method":"initialize","params":{"text":"a\nb"}}"#).unwrap();
        assert_eq!(j.get("id").and_then(Json::as_u64), Some(1));
        assert_eq!(j.get("method").and_then(Json::as_str), Some("initialize"));
        assert_eq!(
            j.get("params").and_then(|p| p.get("text")).and_then(Json::as_str),
            Some("a\nb")
        );
    }

    #[test]
    fn hover_and_definition_resolve_function() {
        let mut docs = HashMap::new();
        let src = "fn add(a: i64, b: i64) -> i64 { return a + b }\nfn main() -> i64 { return add(1, 2) }";
        docs.insert("file:///t.zev".to_string(), src.to_string());
        let params = parse_json(
            r#"{"textDocument":{"uri":"file:///t.zev"},"position":{"line":1,"character":27}}"#,
        )
        .unwrap();
        let hover = handle_hover(&docs, Some(&params)).unwrap();
        assert!(hover.contains("fn add(a: i64, b: i64) -> i64"));
        let def = handle_definition(&docs, Some(&params)).unwrap();
        assert!(def.contains("\"line\":0"));
    }
}
