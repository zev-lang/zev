//! Zero-dependency stdio JSON-RPC Language Server (`zev lsp`).
//!
//! Uses only Rust `std` and reuses Zev's in-memory `lexer`, `parser`, `check_source`,
//! and `fmt::format_source` for:
//! - Live unsaved-buffer diagnostics (`textDocument/publishDiagnostics`)
//! - Hover signatures (`textDocument/hover`)
//! - Autocomplete (`textDocument/completion`)
//! - Go-to-definition (`textDocument/definition`)
//! - Formatting (`textDocument/formatting`)

mod handlers;
mod json;
mod workspace;

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};

use crate::diag::escape_json;
use handlers::{
    handle_code_action, handle_completion, handle_definition, handle_document_symbol,
    handle_formatting, handle_hover, handle_references, handle_rename, handle_semantic_tokens,
    handle_signature_help,
};
use json::{Json, parse_json};
use workspace::publish_diagnostics;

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
                        "\"documentSymbolProvider\":true,",
                        "\"referencesProvider\":true,",
                        "\"renameProvider\":true,",
                        "\"codeActionProvider\":true,",
                        "\"documentFormattingProvider\":true,",
                        "\"signatureHelpProvider\":{\"triggerCharacters\":[\"(\",\",\"]},",
                        "\"semanticTokensProvider\":{",
                        "\"legend\":{\"tokenTypes\":[\"keyword\",\"type\",\"function\",\"number\",\"string\",\"comment\"],\"tokenModifiers\":[]},",
                        "\"full\":true",
                        "}",
                        "},",
                        "\"serverInfo\":{\"name\":\"zev-lsp\",\"version\":\"",
                        env!("CARGO_PKG_VERSION"),
                        "\"}",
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
                    )
                {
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
                    let res =
                        handle_definition(&docs, params).unwrap_or_else(|| "null".to_string());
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
            "textDocument/documentSymbol" => {
                if let Some(id) = id {
                    let res = handle_document_symbol(&docs, params);
                    write_response(&mut writer, id, &res)?;
                }
            }
            "textDocument/references" => {
                if let Some(id) = id {
                    let res = handle_references(&docs, params);
                    write_response(&mut writer, id, &res)?;
                }
            }
            "textDocument/rename" => {
                if let Some(id) = id {
                    let res = handle_rename(&docs, params).unwrap_or_else(|| "null".to_string());
                    write_response(&mut writer, id, &res)?;
                }
            }
            "textDocument/codeAction" => {
                if let Some(id) = id {
                    let res = handle_code_action(&docs, params);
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
