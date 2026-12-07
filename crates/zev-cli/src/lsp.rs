use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, Write};

use zev_diag::escape_json;

use crate::inspect::{check_source, inspect_at};

pub fn run_lsp_server() {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();
    let mut cache: HashMap<String, String> = HashMap::new();

    while let Some(msg) = read_lsp_message(&mut reader) {
        let (responses, should_exit) = handle_lsp_message(&msg, &mut cache);
        for resp in responses {
            write_lsp_message(&mut stdout, &resp);
        }
        if should_exit {
            break;
        }
    }
}

fn read_lsp_message<R: BufRead>(reader: &mut R) -> Option<String> {
    let mut content_len: usize = 0;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).ok()?;
        if n == 0 {
            return None;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("Content-Length") {
                if let Ok(len) = v.trim().parse::<usize>() {
                    content_len = len;
                }
            }
        }
    }
    if content_len == 0 {
        return Some(String::new());
    }
    let mut buf = vec![0u8; content_len];
    reader.read_exact(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

fn write_lsp_message<W: Write>(writer: &mut W, body: &str) {
    let _ = write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body);
    let _ = writer.flush();
}

fn uri_to_path(uri: &str) -> String {
    let raw = uri.strip_prefix("file://").unwrap_or(uri);
    let mut out = Vec::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn scalar_col_to_utf16(src: &str, line_1: usize, col_1: usize) -> usize {
    let target_line = src.lines().nth(line_1.saturating_sub(1)).unwrap_or("");
    target_line
        .chars()
        .take(col_1.saturating_sub(1))
        .map(|c| c.len_utf16())
        .sum()
}

fn utf16_col_to_scalar(src: &str, line_1: usize, char_0: usize) -> usize {
    let target_line = src.lines().nth(line_1.saturating_sub(1)).unwrap_or("");
    let mut u16_acc = 0usize;
    let mut scalar_idx = 0usize;
    for c in target_line.chars() {
        if u16_acc >= char_0 {
            break;
        }
        u16_acc += c.len_utf16();
        scalar_idx += 1;
    }
    scalar_idx + 1
}

fn load_source(uri: &str, cache: &mut HashMap<String, String>) -> String {
    if let Some(s) = cache.get(uri) {
        return s.clone();
    }
    let path = uri_to_path(uri);
    if let Ok(s) = fs::read_to_string(&path) {
        cache.insert(uri.to_string(), s.clone());
        return s;
    }
    String::new()
}

fn publish_diagnostics_notification(uri: &str, src: &str) -> String {
    let path = uri_to_path(uri);
    let (_, diags, _) = check_source(&path, src);
    let items: Vec<String> = diags
        .iter()
        .map(|d| {
            let line = d.span.line.saturating_sub(1);
            let col = scalar_col_to_utf16(src, d.span.line, d.span.col);
            format!(
                "{{\"range\":{{\"start\":{{\"line\":{line},\"character\":{col}}},\"end\":{{\"line\":{line},\"character\":{}}}}},\"severity\":1,\"source\":\"zevd\",\"message\":\"{}\"}}",
                col + 1,
                escape_json(&d.message)
            )
        })
        .collect();
    format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":\"{}\",\"diagnostics\":[{}]}}}}",
        escape_json(uri),
        items.join(",")
    )
}

pub fn handle_lsp_message(msg: &str, cache: &mut HashMap<String, String>) -> (Vec<String>, bool) {
    let id = crate::extract_json_int(msg, "id");
    let method = crate::extract_json_str(msg, "method").unwrap_or_default();

    match method.as_str() {
        "initialize" => {
            let rid = id.unwrap_or(0);
            let resp = format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{rid},\"result\":{{\"capabilities\":{{\"textDocumentSync\":1,\"hoverProvider\":true,\"definitionProvider\":true,\"completionProvider\":{{}}}},\"serverInfo\":{{\"name\":\"zevd\",\"version\":\"0.1.0\"}}}}}}"
            );
            (vec![resp], false)
        }
        "initialized" => (Vec::new(), false),
        "shutdown" => {
            let rid = id.unwrap_or(0);
            (vec![format!("{{\"jsonrpc\":\"2.0\",\"id\":{rid},\"result\":null}}")], false)
        }
        "exit" => (Vec::new(), true),
        "textDocument/didOpen" | "textDocument/didChange" => {
            if let Some(uri) = crate::extract_json_str(msg, "uri") {
                if let Some(text) = crate::extract_json_str(msg, "text") {
                    cache.insert(uri.clone(), text.clone());
                    let notif = publish_diagnostics_notification(&uri, &text);
                    return (vec![notif], false);
                }
            }
            (Vec::new(), false)
        }
        "textDocument/didClose" => {
            if let Some(uri) = crate::extract_json_str(msg, "uri") {
                cache.remove(&uri);
            }
            (Vec::new(), false)
        }
        "textDocument/hover" => {
            let rid = id.unwrap_or(0);
            let uri = crate::extract_json_str(msg, "uri").unwrap_or_default();
            let src = load_source(&uri, cache);
            let line = crate::extract_json_int(msg, "line").unwrap_or(0).max(0) as usize + 1;
            let char_0 = crate::extract_json_int(msg, "character").unwrap_or(0).max(0) as usize;
            let col = utf16_col_to_scalar(&src, line, char_0);
            let report = inspect_at(&uri_to_path(&uri), &src, line, col);
            let result = match report.symbol {
                Some(s) => format!(
                    "{{\"contents\":{{\"kind\":\"markdown\",\"value\":\"**{}** `{}: {}`\"}}}}",
                    escape_json(&s.kind),
                    escape_json(&s.name),
                    escape_json(&s.ty)
                ),
                None => "null".to_string(),
            };
            (vec![format!("{{\"jsonrpc\":\"2.0\",\"id\":{rid},\"result\":{result}}}")], false)
        }
        "textDocument/definition" => {
            let rid = id.unwrap_or(0);
            let uri = crate::extract_json_str(msg, "uri").unwrap_or_default();
            let src = load_source(&uri, cache);
            let line = crate::extract_json_int(msg, "line").unwrap_or(0).max(0) as usize + 1;
            let char_0 = crate::extract_json_int(msg, "character").unwrap_or(0).max(0) as usize;
            let col = utf16_col_to_scalar(&src, line, char_0);
            let def_json = crate::inspect::definition_json(&uri_to_path(&uri), &src, line, col);
            let result = if let Some(dline) = crate::extract_json_int(&def_json, "line") {
                let dcol = crate::extract_json_int(&def_json, "col").unwrap_or(1);
                let l0 = (dline - 1).max(0);
                let c0 = scalar_col_to_utf16(&src, dline.max(1) as usize, dcol.max(1) as usize);
                format!(
                    "{{\"uri\":\"{}\",\"range\":{{\"start\":{{\"line\":{l0},\"character\":{c0}}},\"end\":{{\"line\":{l0},\"character\":{}}}}}}}",
                    escape_json(&uri),
                    c0 + 1
                )
            } else {
                "null".to_string()
            };
            (vec![format!("{{\"jsonrpc\":\"2.0\",\"id\":{rid},\"result\":{result}}}")], false)
        }
        "textDocument/completion" => {
            let rid = id.unwrap_or(0);
            let uri = crate::extract_json_str(msg, "uri").unwrap_or_default();
            let src = load_source(&uri, cache);
            let line = crate::extract_json_int(msg, "line").unwrap_or(0).max(0) as usize + 1;
            let char_0 = crate::extract_json_int(msg, "character").unwrap_or(0).max(0) as usize;
            let col = utf16_col_to_scalar(&src, line, char_0);
            let comp = crate::inspect::complete_json(&uri_to_path(&uri), &src, line, col);
            let items = comp
                .strip_prefix("{\"items\":")
                .and_then(|s| s.strip_suffix('}'))
                .unwrap_or("[]");
            (vec![format!("{{\"jsonrpc\":\"2.0\",\"id\":{rid},\"result\":{items}}}")], false)
        }
        _ => {
            if let Some(rid) = id {
                (vec![format!("{{\"jsonrpc\":\"2.0\",\"id\":{rid},\"result\":null}}")], false)
            } else {
                (Vec::new(), false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lsp_initialize_did_open_hover_and_shutdown() {
        let mut cache = HashMap::new();
        let (init_res, exit0) =
            handle_lsp_message(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#, &mut cache);
        assert!(!exit0);
        assert!(init_res[0].contains("\"hoverProvider\":true"));

        let (diag_res, _) = handle_lsp_message(
            r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///tmp/demo.zev","text":"fn main() {\n    let x: i32 = 42\n}\n"}}}"#,
            &mut cache,
        );
        assert!(diag_res[0].contains("publishDiagnostics"));
        assert!(diag_res[0].contains("\"diagnostics\":[]"));

        let (hover_res, _) = handle_lsp_message(
            r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///tmp/demo.zev"},"position":{"line":1,"character":8}}}"#,
            &mut cache,
        );
        assert!(hover_res[0].contains("x: i32"), "hover_res: {}", hover_res[0]);

        let (shut_res, exit1) =
            handle_lsp_message(r#"{"jsonrpc":"2.0","id":3,"method":"shutdown"}"#, &mut cache);
        assert!(!exit1);
        assert!(shut_res[0].contains("\"result\":null"));

        let (_, exit2) = handle_lsp_message(r#"{"jsonrpc":"2.0","method":"exit"}"#, &mut cache);
        assert!(exit2);
    }

    #[test]
    fn lsp_did_change_diagnostics_and_definition() {
        let mut cache = HashMap::new();
        let (bad_diag, _) = handle_lsp_message(
            r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///tmp/chg.zev"},"contentChanges":[{"text":"fn helper() -> i32 { return 1 }\nfn main() {\n    let x: i32 = true\n    let y = helper()\n}\n"}]}}"#,
            &mut cache,
        );
        assert!(bad_diag[0].contains("publishDiagnostics"));
        assert!(!bad_diag[0].contains("\"diagnostics\":[]"), "expected type error diag: {}", bad_diag[0]);

        let (def_res, _) = handle_lsp_message(
            r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/definition","params":{"textDocument":{"uri":"file:///tmp/chg.zev"},"position":{"line":3,"character":14}}}"#,
            &mut cache,
        );
        assert!(def_res[0].contains("\"line\":0"), "def_res: {}", def_res[0]);

        let (fixed_diag, _) = handle_lsp_message(
            r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///tmp/chg.zev"},"contentChanges":[{"text":"fn helper() -> i32 { return 1 }\nfn main() {\n    let x: i32 = 1\n    let y = helper()\n}\n"}]}}"#,
            &mut cache,
        );
        assert!(fixed_diag[0].contains("\"diagnostics\":[]"), "expected cleared diags: {}", fixed_diag[0]);
    }

    #[test]
    fn lsp_did_close_evicts_cached_buffer() {
        let mut cache = HashMap::new();
        let uri = "file:///tmp/did_close_test.zev";
        let _ = handle_lsp_message(
            &format!(r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{uri}","text":"fn main() {{}}"}}}}}}"#),
            &mut cache,
        );
        assert!(cache.contains_key(uri));
        let _ = handle_lsp_message(
            &format!(r#"{{"jsonrpc":"2.0","method":"textDocument/didClose","params":{{"textDocument":{{"uri":"{uri}"}}}}}}"#),
            &mut cache,
        );
        assert!(
            !cache.contains_key(uri),
            "didClose should evict document from cache"
        );
    }

    #[test]
    fn lsp_negative_position_does_not_panic() {
        let mut cache = HashMap::new();
        let _ = handle_lsp_message(
            r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///tmp/neg.zev","text":"fn main() {}"}}}"#,
            &mut cache,
        );
        let (res, _) = handle_lsp_message(
            r#"{"jsonrpc":"2.0","id":99,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///tmp/neg.zev"},"position":{"line":-1,"character":-1}}}"#,
            &mut cache,
        );
        assert!(!res.is_empty());
    }
}
