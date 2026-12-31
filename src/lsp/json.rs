use crate::diag::escape_json;

// --- Minimal zero-dependency JSON parser for LSP payloads ---

#[derive(Debug, Clone)]
pub(super) enum Json {
    Null,
    Bool(bool),
    Num(i64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub(super) fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub(super) fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub(super) fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Num(n) if *n >= 0 => Some(*n as u64),
            _ => None,
        }
    }

    pub(super) fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    pub(super) fn to_json_string(&self) -> String {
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

pub(super) fn parse_json(s: &str) -> Option<Json> {
    let mut p = JsonParser {
        bytes: s.as_bytes(),
        pos: 0,
    };
    p.parse_value()
}

impl<'a> JsonParser<'a> {
    pub(super) fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    pub(super) fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    pub(super) fn parse_value(&mut self) -> Option<Json> {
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

    pub(super) fn expect_lit(&mut self, lit: &[u8]) -> Option<()> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Some(())
        } else {
            None
        }
    }

    pub(super) fn parse_string(&mut self) -> Option<String> {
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
                            if let Ok(hex) =
                                std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                                && let Ok(cp) = u32::from_str_radix(hex, 16)
                                && let Some(ch) = char::from_u32(cp)
                            {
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

    pub(super) fn parse_number(&mut self) -> Option<i64> {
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

    pub(super) fn parse_array(&mut self) -> Option<Json> {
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

    pub(super) fn parse_object(&mut self) -> Option<Json> {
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
    use super::super::handlers::{handle_definition, handle_hover};
    use super::{Json, parse_json};
    use std::collections::HashMap;

    #[test]
    fn json_roundtrip_and_lookup() {
        let j = parse_json(r#"{"id":1,"method":"initialize","params":{"text":"a\nb"}}"#).unwrap();
        assert_eq!(j.get("id").and_then(Json::as_u64), Some(1));
        assert_eq!(j.get("method").and_then(Json::as_str), Some("initialize"));
        assert_eq!(
            j.get("params")
                .and_then(|p| p.get("text"))
                .and_then(Json::as_str),
            Some("a\nb")
        );
    }

    #[test]
    fn hover_and_definition_resolve_function() {
        let mut docs = HashMap::new();
        let src =
            "fn add(a: i64, b: i64) -> i64 { return a + b }\nfn main() -> i64 { return add(1, 2) }";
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
