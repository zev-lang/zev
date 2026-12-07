use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, Write};
use std::process;

use crate::inspect::{check_json, complete_json, definition_json, inspect_at, symbols_json};

pub fn run_inspect(args: &[String]) -> ! {
    if args.len() < 3 {
        eprintln!("Usage: zev inspect <file.zev>:<line>:<col> [--json]");
        process::exit(2);
    }
    let json = args.iter().any(|a| a == "--json");
    let loc_arg = match args[2..].iter().find(|a| *a != "--json") {
        Some(a) => a,
        None => {
            eprintln!("Usage: zev inspect <file.zev>:<line>:<col> [--json]");
            process::exit(2);
        }
    };
    let (file, line, col) = match parse_location(loc_arg) {
        Ok(loc) => loc,
        Err(e) => {
            eprintln!("zev: {e}");
            process::exit(2);
        }
    };
    let src = match fs::read_to_string(&file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("zev: failed to read `{file}`: {e}");
            process::exit(1);
        }
    };
    let report = inspect_at(&file, &src, line, col);
    if json {
        println!("{}", report.to_json());
    } else {
        match &report.symbol {
            Some(s) => println!(
                "{}: {} `{}` (mut={}, region={:?}, target={})",
                s.kind, s.ty, s.name, s.is_mut, s.region, s.target
            ),
            None => println!("no symbol at {file}:{line}:{col}"),
        }
        for d in &report.diagnostics {
            eprint!("{d}");
        }
    }
    process::exit(if report.diagnostics.is_empty() { 0 } else { 1 });
}

fn parse_location(arg: &str) -> Result<(String, usize, usize), String> {
    let mut parts = arg.rsplitn(3, ':');
    let col_s = parts.next().ok_or("missing :<line>:<col>")?;
    let line_s = parts.next().ok_or("missing :<line>:<col>")?;
    let file = parts.next().ok_or("missing <file>")?;
    let line: usize = line_s.parse().map_err(|_| "invalid line number")?;
    let col: usize = col_s.parse().map_err(|_| "invalid column number")?;
    Ok((file.to_string(), line, col))
}

pub fn run_stdio_server() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut cache: HashMap<String, String> = HashMap::new();

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((response, should_exit)) = handle_rpc_line(trimmed, &mut cache) else {
            continue;
        };
        let _ = writeln!(stdout, "{response}");
        let _ = stdout.flush();
        if should_exit {
            break;
        }
    }
}

fn handle_rpc_line(line: &str, cache: &mut HashMap<String, String>) -> Option<(String, bool)> {
    let id = extract_json_int(line, "id").unwrap_or(0);
    let method = extract_json_str(line, "method").unwrap_or_default();

    if method == "shutdown" {
        return Some((
            format!("{{\"id\":{id},\"result\":{{\"status\":\"bye\"}}}}"),
            true,
        ));
    }

    let file = extract_json_str(line, "file").unwrap_or_else(|| "untitled.zev".to_string());
    let src = if let Some(s) = extract_json_str(line, "source") {
        cache.insert(file.clone(), s.clone());
        s
    } else if file != "untitled.zev" {
        match fs::read_to_string(&file) {
            Ok(s) => {
                cache.insert(file.clone(), s.clone());
                s
            }
            Err(e) => {
                if let Some(cached) = cache.get(&file) {
                    cached.clone()
                } else {
                    let msg = zev_diag::escape_json(&format!("failed to read file: {e}"));
                    return Some((
                        format!("{{\"id\":{id},\"error\":{{\"message\":\"{msg}\"}}}}"),
                        false,
                    ));
                }
            }
        }
    } else if let Some(cached) = cache.get(&file) {
        cached.clone()
    } else {
        return Some((
            format!("{{\"id\":{id},\"error\":{{\"message\":\"no source provided\"}}}}"),
            false,
        ));
    };

    match method.as_str() {
        "check" => {
            let res = check_json(&file, &src);
            Some((format!("{{\"id\":{id},\"result\":{res}}}"), false))
        }
        "inspect" => {
            let l = extract_json_int(line, "line").unwrap_or(1) as usize;
            let c = extract_json_int(line, "col").unwrap_or(1) as usize;
            let res = inspect_at(&file, &src, l, c).to_json();
            Some((format!("{{\"id\":{id},\"result\":{res}}}"), false))
        }
        "definition" => {
            let l = extract_json_int(line, "line").unwrap_or(1) as usize;
            let c = extract_json_int(line, "col").unwrap_or(1) as usize;
            let res = definition_json(&file, &src, l, c);
            Some((format!("{{\"id\":{id},\"result\":{res}}}"), false))
        }
        "symbols" => {
            let res = symbols_json(&file, &src);
            Some((format!("{{\"id\":{id},\"result\":{res}}}"), false))
        }
        "complete" => {
            let l = extract_json_int(line, "line").unwrap_or(1) as usize;
            let c = extract_json_int(line, "col").unwrap_or(1) as usize;
            let res = complete_json(&file, &src, l, c);
            Some((format!("{{\"id\":{id},\"result\":{res}}}"), false))
        }
        _ => Some((
            format!("{{\"id\":{id},\"error\":{{\"message\":\"unknown method\"}}}}"),
            false,
        )),
    }
}

pub(crate) fn extract_json_str(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let pos = json.find(&pat)? + pat.len();
    let rest = json[pos..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next()? {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000C}'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(uc) = char::from_u32(code) {
                            out.push(uc);
                        }
                    }
                }
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                other => out.push(other),
            }
        } else if c == '"' {
            return Some(out);
        } else {
            out.push(c);
        }
    }
    None
}

pub(crate) fn extract_json_int(json: &str, key: &str) -> Option<i64> {
    let bytes = json.as_bytes();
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
            let start = i + 1;
            let mut j = start;
            let mut k_esc = false;
            while j < bytes.len() {
                if k_esc {
                    k_esc = false;
                } else if bytes[j] == b'\\' {
                    k_esc = true;
                } else if bytes[j] == b'"' {
                    break;
                }
                j += 1;
            }
            if j < bytes.len() && &json[start..j] == key {
                let after = json[j + 1..].trim_start();
                if let Some(rest) = after.strip_prefix(':') {
                    let num_str: String = rest
                        .trim_start()
                        .chars()
                        .take_while(|c| c.is_ascii_digit() || *c == '-')
                        .collect();
                    if let Ok(v) = num_str.parse::<i64>() {
                        return Some(v);
                    }
                }
            }
            i = j + 1;
            continue;
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_variable_inside_region_and_gpu_target() {
        let src = r#"@gpu
fn kernel(mut buf: DeviceSlice<f32>) {
    let idx = 0
}

fn host() {
    region scratch = Arena.new(1024) {
        var total: u32 = 42
        let x = total
    }
}
"#;
        let rep1 = inspect_at("app.zev", src, 3, 9);
        let sym1 = rep1.symbol.expect("expected `idx`");
        assert_eq!(sym1.name, "idx");
        assert_eq!(sym1.target, "gpu");
        assert!(!sym1.is_mut);

        let rep2 = inspect_at("app.zev", src, 9, 17);
        let sym2 = rep2.symbol.expect("expected `total`");
        assert_eq!(sym2.name, "total");
        assert_eq!(sym2.ty, "u32");
        assert!(sym2.is_mut);
        assert_eq!(sym2.region.as_deref(), Some("scratch"));
        assert_eq!(sym2.target, "cpu");
    }

    #[test]
    fn handles_rpc_check_inspect_and_shutdown() {
        let mut cache = HashMap::new();
        let req1 = r#"{"id":1,"method":"check","params":{"file":"a.zev","source":"fn main() { let x = 10 }"}}"#;
        let (resp1, exit1) = handle_rpc_line(req1, &mut cache).unwrap();
        assert!(!exit1);
        assert!(resp1.contains("\"status\":\"ok\""));

        let req2 = r#"{"id":2,"method":"inspect","params":{"file":"a.zev","line":1,"col":17}}"#;
        let (resp2, exit2) = handle_rpc_line(req2, &mut cache).unwrap();
        assert!(!exit2);
        assert!(resp2.contains("\"name\":\"x\""));

        let req3 = r#"{"id":3,"method":"shutdown"}"#;
        let (_, exit3) = handle_rpc_line(req3, &mut cache).unwrap();
        assert!(exit3);
    }

    #[test]
    fn resolves_imports_in_zevd_check() {
        let dir = std::env::temp_dir().join(format!("zevd_imp_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("helper.zev"),
            "pub fn helper_add(a: i32, b: i32) -> i32 {\n    return a + b\n}\n",
        )
        .unwrap();
        let main_path = dir.join("main.zev");
        let main_src = "use helper\n\nfn main() {\n    let v = helper_add(1, 2)\n}\n";
        let (_, diags, _) =
            crate::inspect::check_source(&main_path.display().to_string(), main_src);
        let _ = fs::remove_dir_all(&dir);
        assert!(diags.is_empty(), "expected no diagnostics, got {diags:?}");
    }

    #[test]
    fn rpc_definition_symbols_and_complete_work() {
        let mut cache = HashMap::new();
        let src = "struct Pt { x: i32 }\nfn helper() -> i32 { return 1 }\nfn main() {\n    let p = Pt { x: 2 }\n    let y = helper()\n}\n";
        let escaped = src.replace('\n', "\\n").replace('"', "\\\"");
        let check_req =
            format!(r#"{{"id":1,"method":"check","file":"lsp.zev","source":"{escaped}"}}"#);
        let _ = handle_rpc_line(&check_req, &mut cache).unwrap();

        let def_req = r#"{"id":2,"method":"definition","file":"lsp.zev","line":5,"col":14}"#;
        let (def_resp, _) = handle_rpc_line(def_req, &mut cache).unwrap();
        assert!(def_resp.contains("\"line\":2"), "def_resp: {def_resp}");

        let sym_req = r#"{"id":3,"method":"symbols","file":"lsp.zev"}"#;
        let (sym_resp, _) = handle_rpc_line(sym_req, &mut cache).unwrap();
        assert!(
            sym_resp.contains("\"Pt\"")
                && sym_resp.contains("\"helper\"")
                && sym_resp.contains("\"main\"")
        );

        let cmp_req = r#"{"id":4,"method":"complete","file":"lsp.zev","line":5,"col":12}"#;
        let (cmp_resp, _) = handle_rpc_line(cmp_req, &mut cache).unwrap();
        assert!(cmp_resp.contains("\"helper\"") && cmp_resp.contains("\"Pt\""));
    }

    #[test]
    fn extract_json_ignores_escaped_keys_inside_source_string() {
        let req =
            r#"{"method":"check","file":"a.zev","source":"let s = \"\\\"id\\\": 999\"","id":42}"#;
        assert_eq!(extract_json_int(req, "id"), Some(42));
    }
}
