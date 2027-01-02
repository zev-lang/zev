use crate::diag::{Diagnostic, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    // Keywords
    Pub,
    Fn,
    Struct,
    Enum,
    Trait,
    Impl,
    Let,
    Var,
    Ref,
    Mut,
    If,
    Else,
    While,
    For,
    In,
    Match,
    Break,
    Continue,
    Return,
    Region,
    Unsafe,
    Defer,
    Const,
    Requires,
    Ensures,
    Import,
    As,
    True,
    False,

    // Identifiers & literals
    Ident(String),
    Int(i64),
    FloatBits(u64),
    Str(String),
    StrInterp(Vec<StrPartTok>),

    // Punctuation & operators
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Colon,
    Comma,
    Dot,
    DotDot, // ..
    Semicolon,
    Arrow,    // ->
    FatArrow, // =>
    Question, // ?
    At,       // @
    Eq,       // =
    EqEq,     // ==
    NotEq,    // !=
    Lt,       // <
    LtEq,     // <=
    Gt,       // >
    GtEq,     // >=
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    Tilde,  // ~
    AndAnd, // &&
    OrOr,   // ||
    Amp,    // &
    Pipe,   // |
    Caret,  // ^
    Shl,    // <<
    Shr,    // >>
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    AmpEq,
    PipeEq,
    CaretEq,
    ShlEq,
    ShrEq,

    Eof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrPartTok {
    Lit(String),
    Ident(String),
    ExprSrc(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub fn lex(source: &str) -> Result<Vec<Token>, Vec<Diagnostic>> {
    let bytes = source.as_bytes();
    let mut pos = 0usize;
    let mut tokens = Vec::new();
    let mut diags = Vec::new();

    while pos < bytes.len() {
        let b = bytes[pos];

        // Skip whitespace
        if b.is_ascii_whitespace() {
            pos += 1;
            continue;
        }

        // Line comment
        if b == b'/' && pos + 1 < bytes.len() && bytes[pos + 1] == b'/' {
            pos += 2;
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }

        // Nestable block comment
        if b == b'/' && pos + 1 < bytes.len() && bytes[pos + 1] == b'*' {
            let start = pos;
            pos += 2;
            let mut depth = 1usize;
            while pos < bytes.len() && depth > 0 {
                if bytes[pos] == b'/' && pos + 1 < bytes.len() && bytes[pos + 1] == b'*' {
                    depth += 1;
                    pos += 2;
                } else if bytes[pos] == b'*' && pos + 1 < bytes.len() && bytes[pos + 1] == b'/' {
                    depth -= 1;
                    pos += 2;
                } else {
                    pos += 1;
                }
            }
            if depth > 0 {
                diags.push(Diagnostic::new(
                    "Z0001",
                    "unterminated block comment",
                    Span::new(start, pos),
                ));
            }
            continue;
        }

        let start = pos;

        // Identifier or keyword
        if b.is_ascii_alphabetic() || b == b'_' {
            pos += 1;
            while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                pos += 1;
            }
            let text = &source[start..pos];
            let kind = match text {
                "pub" => TokenKind::Pub,
                "fn" => TokenKind::Fn,
                "struct" => TokenKind::Struct,
                "enum" => TokenKind::Enum,
                "trait" => TokenKind::Trait,
                "impl" => TokenKind::Impl,
                "let" => TokenKind::Let,
                "var" => TokenKind::Var,
                "ref" => TokenKind::Ref,
                "mut" => TokenKind::Mut,
                "if" => TokenKind::If,
                "else" => TokenKind::Else,
                "while" => TokenKind::While,
                "for" => TokenKind::For,
                "in" => TokenKind::In,
                "match" => TokenKind::Match,
                "break" => TokenKind::Break,
                "continue" => TokenKind::Continue,
                "return" => TokenKind::Return,
                "region" => TokenKind::Region,
                "unsafe" => TokenKind::Unsafe,
                "defer" => TokenKind::Defer,
                "const" => TokenKind::Const,
                "requires" => TokenKind::Requires,
                "ensures" => TokenKind::Ensures,
                "import" => TokenKind::Import,
                "as" => TokenKind::As,
                "true" => TokenKind::True,
                "false" => TokenKind::False,
                _ => TokenKind::Ident(text.to_string()),
            };
            tokens.push(Token {
                kind,
                span: Span::new(start, pos),
            });
            continue;
        }

        // Integer or float literal (don't consume `..` range operator!)
        if b.is_ascii_digit() {
            let mut end = start;
            if bytes[end] == b'0'
                && end + 1 < bytes.len()
                && matches!(bytes[end + 1], b'x' | b'X' | b'b' | b'B')
            {
                let (value, new_end) = lex_int(source, start, &mut diags);
                pos = new_end;
                tokens.push(Token {
                    kind: TokenKind::Int(value),
                    span: Span::new(start, pos),
                });
                continue;
            }
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'_') {
                end += 1;
            }
            if end + 1 < bytes.len() && bytes[end] == b'.' && bytes[end + 1].is_ascii_digit() {
                end += 1; // skip '.'
                while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'_') {
                    end += 1;
                }
                let cleaned: String = source[start..end].chars().filter(|&c| c != '_').collect();
                match cleaned.parse::<f64>() {
                    Ok(v) => tokens.push(Token {
                        kind: TokenKind::FloatBits(v.to_bits()),
                        span: Span::new(start, end),
                    }),
                    Err(_) => diags.push(Diagnostic::new(
                        "Z0003",
                        format!("invalid float literal '{}'", &source[start..end]),
                        Span::new(start, end),
                    )),
                }
                pos = end;
                continue;
            }
            let (value, new_end) = lex_int(source, start, &mut diags);
            pos = new_end;
            tokens.push(Token {
                kind: TokenKind::Int(value),
                span: Span::new(start, pos),
            });
            continue;
        }

        // Three-char operators
        let next = bytes.get(pos + 1).copied();
        let next2 = bytes.get(pos + 2).copied();
        let three = match (b, next, next2) {
            (b'<', Some(b'<'), Some(b'=')) => Some(TokenKind::ShlEq),
            (b'>', Some(b'>'), Some(b'=')) => Some(TokenKind::ShrEq),
            _ => None,
        };
        if let Some(kind) = three {
            pos += 3;
            tokens.push(Token {
                kind,
                span: Span::new(start, pos),
            });
            continue;
        }

        // Two-char operators
        let two = match (b, next) {
            (b'-', Some(b'>')) => Some(TokenKind::Arrow),
            (b'=', Some(b'>')) => Some(TokenKind::FatArrow),
            (b'.', Some(b'.')) => Some(TokenKind::DotDot),
            (b'=', Some(b'=')) => Some(TokenKind::EqEq),
            (b'!', Some(b'=')) => Some(TokenKind::NotEq),
            (b'<', Some(b'=')) => Some(TokenKind::LtEq),
            (b'>', Some(b'=')) => Some(TokenKind::GtEq),
            (b'&', Some(b'&')) => Some(TokenKind::AndAnd),
            (b'|', Some(b'|')) => Some(TokenKind::OrOr),
            (b'<', Some(b'<')) => Some(TokenKind::Shl),
            (b'>', Some(b'>')) => Some(TokenKind::Shr),
            (b'+', Some(b'=')) => Some(TokenKind::PlusEq),
            (b'-', Some(b'=')) => Some(TokenKind::MinusEq),
            (b'*', Some(b'=')) => Some(TokenKind::StarEq),
            (b'/', Some(b'=')) => Some(TokenKind::SlashEq),
            (b'%', Some(b'=')) => Some(TokenKind::PercentEq),
            (b'&', Some(b'=')) => Some(TokenKind::AmpEq),
            (b'|', Some(b'=')) => Some(TokenKind::PipeEq),
            (b'^', Some(b'=')) => Some(TokenKind::CaretEq),
            _ => None,
        };
        if let Some(kind) = two {
            pos += 2;
            tokens.push(Token {
                kind,
                span: Span::new(start, pos),
            });
            continue;
        }

        // ASCII char/byte literal: `'a'`, `'\n'`, `'\''`, `'\x41'` -> `TokenKind::Int(byte)`
        if b == b'\'' {
            pos += 1;
            if pos >= bytes.len() {
                diags.push(Diagnostic::new(
                    "Z0002",
                    "unterminated char literal",
                    Span::new(start, pos),
                ));
                continue;
            }
            let val: Option<u8> = if bytes[pos] == b'\\' {
                pos += 1;
                if pos >= bytes.len() {
                    diags.push(Diagnostic::new(
                        "Z0002",
                        "unterminated char literal",
                        Span::new(start, pos),
                    ));
                    continue;
                }
                let esc = bytes[pos];
                pos += 1;
                match esc {
                    b'n' => Some(b'\n'),
                    b'r' => Some(b'\r'),
                    b't' => Some(b'\t'),
                    b'\\' => Some(b'\\'),
                    b'\'' => Some(b'\''),
                    b'"' => Some(b'"'),
                    b'0' => Some(0),
                    b'x' => {
                        if pos + 2 <= bytes.len() {
                            let h1 = (bytes[pos] as char).to_digit(16);
                            let h2 = (bytes[pos + 1] as char).to_digit(16);
                            if let (Some(a), Some(b2)) = (h1, h2) {
                                pos += 2;
                                Some((a * 16 + b2) as u8)
                            } else {
                                diags.push(Diagnostic::new(
                                    "Z0004",
                                    "invalid '\\x' hex escape (expected two hex digits)",
                                    Span::new(pos - 2, pos + 2),
                                ));
                                None
                            }
                        } else {
                            diags.push(Diagnostic::new(
                                "Z0004",
                                "incomplete '\\x' hex escape (expected two hex digits)",
                                Span::new(pos - 2, bytes.len()),
                            ));
                            None
                        }
                    }
                    other => {
                        diags.push(Diagnostic::new(
                            "Z0004",
                            format!("unknown escape sequence '\\{}'", other as char),
                            Span::new(pos - 2, pos),
                        ));
                        None
                    }
                }
            } else if bytes[pos] == b'\'' {
                diags.push(Diagnostic::new(
                    "Z0001",
                    "empty char literal",
                    Span::new(start, pos + 1),
                ));
                pos += 1;
                continue;
            } else if bytes[pos] < 0x80 {
                let ch = bytes[pos];
                pos += 1;
                Some(ch)
            } else {
                let ch = source[pos..].chars().next().unwrap_or('\0');
                pos += ch.len_utf8();
                diags.push(Diagnostic::new(
                    "Z0001",
                    "char literals must be a single ASCII byte",
                    Span::new(start, pos),
                ));
                None
            };
            if pos < bytes.len() && bytes[pos] == b'\'' {
                pos += 1;
                if let Some(byte) = val {
                    tokens.push(Token {
                        kind: TokenKind::Int(byte as i64),
                        span: Span::new(start, pos),
                    });
                }
            } else {
                diags.push(Diagnostic::new(
                    "Z0002",
                    "unterminated char literal (expected closing '\\'')",
                    Span::new(start, pos),
                ));
            }
            continue;
        }

        // String literal (with optional `$name` / `${expr}` interpolation)
        if b == b'"' {
            let (tok_kind, end) = lex_string(source, start, &mut diags);
            pos = end;
            tokens.push(Token {
                kind: tok_kind,
                span: Span::new(start, pos),
            });
            continue;
        }

        // Single-char tokens
        let one = match b {
            b'(' => Some(TokenKind::LParen),
            b')' => Some(TokenKind::RParen),
            b'{' => Some(TokenKind::LBrace),
            b'}' => Some(TokenKind::RBrace),
            b'[' => Some(TokenKind::LBracket),
            b']' => Some(TokenKind::RBracket),
            b':' => Some(TokenKind::Colon),
            b',' => Some(TokenKind::Comma),
            b'.' => Some(TokenKind::Dot),
            b'?' => Some(TokenKind::Question),
            b'@' => Some(TokenKind::At),
            b';' => Some(TokenKind::Semicolon),
            b'=' => Some(TokenKind::Eq),
            b'<' => Some(TokenKind::Lt),
            b'>' => Some(TokenKind::Gt),
            b'+' => Some(TokenKind::Plus),
            b'-' => Some(TokenKind::Minus),
            b'*' => Some(TokenKind::Star),
            b'/' => Some(TokenKind::Slash),
            b'%' => Some(TokenKind::Percent),
            b'!' => Some(TokenKind::Bang),
            b'~' => Some(TokenKind::Tilde),
            b'&' => Some(TokenKind::Amp),
            b'|' => Some(TokenKind::Pipe),
            b'^' => Some(TokenKind::Caret),
            _ => None,
        };
        if let Some(kind) = one {
            pos += 1;
            tokens.push(Token {
                kind,
                span: Span::new(start, pos),
            });
        } else {
            let ch = source[pos..].chars().next().unwrap_or('\0');
            pos += ch.len_utf8();
            diags.push(Diagnostic::new(
                "Z0002",
                format!("unexpected character '{}'", ch),
                Span::new(start, pos),
            ));
        }
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span::new(pos, pos),
    });

    if diags.is_empty() {
        Ok(tokens)
    } else {
        Err(diags)
    }
}

fn lex_string(source: &str, start: usize, diags: &mut Vec<Diagnostic>) -> (TokenKind, usize) {
    let bytes = source.as_bytes();
    let mut pos = start + 1; // skip opening '"'
    let mut out = String::new();
    let mut parts: Vec<StrPartTok> = Vec::new();
    let mut has_interp = false;
    while pos < bytes.len() {
        let b = bytes[pos];
        if b == b'"' {
            if has_interp {
                if !out.is_empty() {
                    parts.push(StrPartTok::Lit(out));
                }
                return (TokenKind::StrInterp(parts), pos + 1);
            }
            return (TokenKind::Str(out), pos + 1);
        }
        if b == b'$' && pos + 1 < bytes.len() {
            let next = bytes[pos + 1];
            if next == b'{' {
                has_interp = true;
                if !out.is_empty() {
                    parts.push(StrPartTok::Lit(std::mem::take(&mut out)));
                }
                let expr_start = pos + 2;
                let mut cur = expr_start;
                let mut depth = 1usize;
                let mut in_str = false;
                while cur < bytes.len() && depth > 0 {
                    let cb = bytes[cur];
                    if in_str {
                        if cb == b'\\' {
                            cur += 2;
                            continue;
                        }
                        if cb == b'"' {
                            in_str = false;
                        }
                    } else if cb == b'"' {
                        in_str = true;
                    } else if cb == b'{' {
                        depth += 1;
                    } else if cb == b'}' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    cur += 1;
                }
                if depth > 0 {
                    diags.push(Diagnostic::new(
                        "Z0005",
                        "unterminated '${...}' interpolation in string literal",
                        Span::new(pos, cur),
                    ));
                    return (TokenKind::StrInterp(parts), cur);
                }
                parts.push(StrPartTok::ExprSrc(source[expr_start..cur].to_string()));
                pos = cur + 1;
                continue;
            } else if next.is_ascii_alphabetic() || next == b'_' {
                has_interp = true;
                if !out.is_empty() {
                    parts.push(StrPartTok::Lit(std::mem::take(&mut out)));
                }
                let id_start = pos + 1;
                let mut id_end = id_start + 1;
                while id_end < bytes.len()
                    && (bytes[id_end].is_ascii_alphanumeric() || bytes[id_end] == b'_')
                {
                    id_end += 1;
                }
                parts.push(StrPartTok::Ident(source[id_start..id_end].to_string()));
                pos = id_end;
                continue;
            }
        }
        if b == b'\\' {
            pos += 1;
            if pos >= bytes.len() {
                break;
            }
            match bytes[pos] {
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'\\' => out.push('\\'),
                b'"' => out.push('"'),
                b'$' => out.push('$'),
                b'0' => out.push('\0'),
                b'x' => {
                    if pos + 2 < bytes.len() {
                        let h1 = (bytes[pos + 1] as char).to_digit(16);
                        let h2 = (bytes[pos + 2] as char).to_digit(16);
                        if let (Some(a), Some(b)) = (h1, h2) {
                            let val = (a * 16 + b) as u8;
                            if val <= 0x7f {
                                out.push(val as char);
                            } else {
                                diags.push(Diagnostic::new(
                                    "Z0004",
                                    format!("non-ASCII hex escape '\\x{:02x}'", val),
                                    Span::new(pos - 1, pos + 3),
                                ));
                            }
                            pos += 2;
                        } else {
                            diags.push(Diagnostic::new(
                                "Z0004",
                                "invalid '\\x' hex escape (expected two hex digits)",
                                Span::new(pos - 1, pos + 3),
                            ));
                            // Only advance past ASCII bytes so we never split a UTF-8 char.
                            if bytes[pos + 1] < 0x80 {
                                pos += 1;
                                if bytes[pos + 1] < 0x80 {
                                    pos += 1;
                                }
                            }
                        }
                    } else {
                        diags.push(Diagnostic::new(
                            "Z0004",
                            "incomplete '\\x' hex escape (expected two hex digits)",
                            Span::new(pos - 1, bytes.len()),
                        ));
                    }
                }
                _ => {
                    let ch = source[pos..].chars().next().unwrap_or('\0');
                    diags.push(Diagnostic::new(
                        "Z0004",
                        format!("unknown escape sequence '\\{}'", ch),
                        Span::new(pos - 1, pos + ch.len_utf8()),
                    ));
                    pos += ch.len_utf8();
                    continue;
                }
            }
            pos += 1;
        } else {
            let ch = source[pos..].chars().next().unwrap_or('\0');
            out.push(ch);
            pos += ch.len_utf8();
        }
    }
    diags.push(Diagnostic::new(
        "Z0005",
        "unterminated string literal",
        Span::new(start, pos),
    ));
    if has_interp {
        (TokenKind::StrInterp(parts), pos)
    } else {
        (TokenKind::Str(out), pos)
    }
}

fn lex_int(source: &str, start: usize, diags: &mut Vec<Diagnostic>) -> (i64, usize) {
    let bytes = source.as_bytes();
    let mut pos = start;
    let radix = if bytes[pos] == b'0' && pos + 1 < bytes.len() {
        match bytes[pos + 1] {
            b'x' | b'X' => {
                pos += 2;
                16
            }
            b'b' | b'B' => {
                pos += 2;
                2
            }
            _ => 10,
        }
    } else {
        10
    };

    let digits_start = pos;
    while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
        pos += 1;
    }

    let cleaned: String = source[digits_start..pos]
        .chars()
        .filter(|&c| c != '_')
        .collect();

    match i64::from_str_radix(&cleaned, radix) {
        Ok(v) => (v, pos),
        Err(_) => {
            diags.push(Diagnostic::new(
                "Z0003",
                format!("invalid integer literal '{}'", &source[start..pos]),
                Span::new(start, pos),
            ));
            (0, pos)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lex_simple_main() {
        let src = "fn main() -> i64 { return 42 // comment\n}";
        let toks = lex(src).unwrap();
        let kinds: Vec<_> = toks.into_iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                TokenKind::Fn,
                TokenKind::Ident("main".into()),
                TokenKind::LParen,
                TokenKind::RParen,
                TokenKind::Arrow,
                TokenKind::Ident("i64".into()),
                TokenKind::LBrace,
                TokenKind::Return,
                TokenKind::Int(42),
                TokenKind::RBrace,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lex_nested_block_comment_and_hex() {
        let src = "/* outer /* inner */ still */ 0x2A";
        let toks = lex(src).unwrap();
        assert_eq!(toks[0].kind, TokenKind::Int(42));
    }
}
