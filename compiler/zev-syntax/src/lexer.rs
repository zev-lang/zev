use zev_diag::{codes, DiagCode, Diagnostic, Span};

use crate::token::{Keyword, Token, TokenKind, lookup_keyword};

pub struct Lexer<'a> {
    file: &'a str,
    src: &'a str,
    pos: usize,
    line: usize,
    col: usize,
    delim_stack: Vec<char>,
    pub diagnostics: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    pub fn new(file: &'a str, src: &'a str) -> Self {
        Self {
            file,
            src,
            pos: 0,
            line: 1,
            col: 1,
            delim_stack: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    pub fn tokenize(mut self) -> (Vec<Token>, Vec<Diagnostic>) {
        let mut tokens: Vec<Token> = Vec::new();

        while !self.is_eof() {
            let ch = self.peek().unwrap();

            if ch == ' ' || ch == '\t' || ch == '\r' {
                self.advance();
                continue;
            }

            if ch == '\n' {
                let span = Span::new(self.line, self.col, self.pos, self.pos + 1);
                self.advance();
                let in_paren_or_bracket = matches!(self.delim_stack.last(), Some('(' | '['));
                let last_non_comment = tokens
                    .iter()
                    .rev()
                    .find(|t| !matches!(t.kind, TokenKind::LineComment(_) | TokenKind::DocComment(_)));
                if !in_paren_or_bracket
                    && last_non_comment.is_some_and(|t| !Self::suppresses_newline(&t.kind))
                {
                    tokens.push(Token {
                        kind: TokenKind::Newline,
                        span,
                    });
                }
                continue;
            }

            if ch == '/' && self.peek_nth(1) == Some('/') {
                if self.peek_nth(2) == Some('/') {
                    let start_line = self.line;
                    let start_col = self.col;
                    let start = self.pos;
                    self.advance();
                    self.advance();
                    self.advance();
                    let mut text = String::new();
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        text.push(c);
                        self.advance();
                    }
                    tokens.push(Token {
                        kind: TokenKind::DocComment(text.trim().to_string()),
                        span: Span::new(start_line, start_col, start, self.pos),
                    });
                } else {
                    let start_line = self.line;
                    let start_col = self.col;
                    let start = self.pos;
                    self.advance();
                    self.advance();
                    let mut text = String::new();
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        text.push(c);
                        self.advance();
                    }
                    tokens.push(Token {
                        kind: TokenKind::LineComment(text.trim().to_string()),
                        span: Span::new(start_line, start_col, start, self.pos),
                    });
                }
                continue;
            }

            if ch == '/' && self.peek_nth(1) == Some('*') {
                if let Some(tok) = self.lex_block_comment() {
                    tokens.push(tok);
                }
                continue;
            }

            if ch == 'r' && self.peek_nth(1) == Some('"') {
                tokens.push(self.lex_raw_string());
                continue;
            }

            if ch == 'f' && self.peek_nth(1) == Some('"') {
                tokens.push(self.lex_f_string());
                continue;
            }

            if is_ident_start(ch) {
                tokens.push(self.lex_ident_or_kw());
                continue;
            }

            if ch.is_ascii_digit() {
                let after_dot = tokens
                    .last()
                    .is_some_and(|t| t.kind == TokenKind::Dot);
                tokens.push(self.lex_number(after_dot));
                continue;
            }

            if ch == '"' {
                tokens.push(self.lex_string());
                continue;
            }

            if ch == '\'' {
                tokens.push(self.lex_char());
                continue;
            }

            if let Some(tok) = self.lex_punct() {
                match tok.kind {
                    TokenKind::LParen => self.delim_stack.push('('),
                    TokenKind::LBracket => self.delim_stack.push('['),
                    TokenKind::LBrace => self.delim_stack.push('{'),
                    TokenKind::RParen => {
                        if self.delim_stack.last() == Some(&'(') {
                            self.delim_stack.pop();
                        }
                    }
                    TokenKind::RBracket => {
                        if self.delim_stack.last() == Some(&'[') {
                            self.delim_stack.pop();
                        }
                    }
                    TokenKind::RBrace
                        if self.delim_stack.last() == Some(&'{') => {
                            self.delim_stack.pop();
                        }
                    _ => {}
                }
                tokens.push(tok);
            } else {
                let start = self.pos;
                let line = self.line;
                let col = self.col;
                self.advance();
                self.error(
                    codes::UNEXPECTED_CHAR,
                    Span::new(line, col, start, self.pos),
                    format!("unexpected character '{ch}'"),
                );
            }
        }

        tokens.push(Token {
            kind: TokenKind::Eof,
            span: Span::new(self.line, self.col, self.pos, self.pos),
        });

        (tokens, self.diagnostics)
    }

    fn suppresses_newline(kind: &TokenKind) -> bool {
        matches!(
            kind,
            TokenKind::Newline
                | TokenKind::LBrace
                | TokenKind::LParen
                | TokenKind::LBracket
                | TokenKind::Comma
                | TokenKind::Colon
                | TokenKind::Dot
                | TokenKind::DotDot
                | TokenKind::DotDotEq
                | TokenKind::Arrow
                | TokenKind::FatArrow
                | TokenKind::Eq
                | TokenKind::EqEq
                | TokenKind::Bang
                | TokenKind::BangEq
                | TokenKind::Lt
                | TokenKind::LtEq
                | TokenKind::Gt
                | TokenKind::GtEq
                | TokenKind::Plus
                | TokenKind::PlusEq
                | TokenKind::Minus
                | TokenKind::MinusEq
                | TokenKind::Star
                | TokenKind::StarEq
                | TokenKind::Slash
                | TokenKind::SlashEq
                | TokenKind::Percent
                | TokenKind::PercentEq
                | TokenKind::Amp
                | TokenKind::Pipe
                | TokenKind::PipeGt
                | TokenKind::Caret
                | TokenKind::Shl
                | TokenKind::Shr
                | TokenKind::Kw(Keyword::And)
                | TokenKind::Kw(Keyword::Or)
                | TokenKind::Kw(Keyword::Not)
        )
    }

    fn lex_block_comment(&mut self) -> Option<Token> {
        let start_line = self.line;
        let start_col = self.col;
        let start = self.pos;
        self.advance();
        self.advance();
        let mut body = String::new();
        let mut depth = 1usize;
        while !self.is_eof() && depth > 0 {
            if self.peek() == Some('/') && self.peek_nth(1) == Some('*') {
                body.push('/');
                body.push('*');
                self.advance();
                self.advance();
                depth += 1;
            } else if self.peek() == Some('*') && self.peek_nth(1) == Some('/') {
                self.advance();
                self.advance();
                depth -= 1;
                if depth > 0 {
                    body.push('*');
                    body.push('/');
                }
            } else if let Some(ch) = self.peek() {
                body.push(ch);
                self.advance();
            }
        }
        if depth > 0 {
            self.error(
                codes::UNTERMINATED_BLOCK_COMMENT,
                Span::new(start_line, start_col, start, self.pos),
                "unterminated block comment",
            );
            None
        } else {
            Some(Token {
                kind: TokenKind::LineComment(format!("/*{body}*/")),
                span: Span::new(start_line, start_col, start, self.pos),
            })
        }
    }

    fn error(&mut self, dc: DiagCode, span: Span, message: impl Into<String>) {
        self.diagnostics
            .push(Diagnostic::from_code(dc, self.file, span, message));
    }

    fn lex_ident_or_kw(&mut self) -> Token {
        let line = self.line;
        let col = self.col;
        let start = self.pos;
        while let Some(c) = self.peek() {
            if is_ident_continue(c) {
                self.advance();
            } else {
                break;
            }
        }
        let text = &self.src[start..self.pos];
        let kind = match lookup_keyword(text) {
            Some(kw) => TokenKind::Kw(kw),
            None => TokenKind::Ident(text.to_string()),
        };
        Token {
            kind,
            span: Span::new(line, col, start, self.pos),
        }
    }

    fn lex_number(&mut self, after_dot: bool) -> Token {
        let line = self.line;
        let col = self.col;
        let start = self.pos;
        let mut is_float = false;
        let mut is_radix = false;

        if self.peek() == Some('0')
            && matches!(self.peek_nth(1), Some('x' | 'X' | 'b' | 'B' | 'o' | 'O'))
        {
            is_radix = true;
            let base = self.peek_nth(1).unwrap().to_ascii_lowercase();
            self.advance();
            self.advance();
            let mut digit_count = 0usize;
            while let Some(c) = self.peek() {
                let valid = match base {
                    'x' => c.is_ascii_hexdigit(),
                    'b' => c == '0' || c == '1',
                    'o' => ('0'..='7').contains(&c),
                    _ => false,
                };
                if valid {
                    digit_count += 1;
                    self.advance();
                } else if c == '_' {
                    let next_is_digit = self.peek_nth(1).is_some_and(|n| match base {
                        'x' => n.is_ascii_hexdigit(),
                        'b' => n == '0' || n == '1',
                        'o' => ('0'..='7').contains(&n),
                        _ => false,
                    });
                    if !next_is_digit && self.peek_nth(1).is_some_and(|n| n.is_ascii_alphabetic()) {
                        break;
                    }
                    self.advance();
                } else if c.is_ascii_alphanumeric() {
                    digit_count += 1;
                    self.advance();
                    self.error(
                        codes::UNEXPECTED_CHAR,
                        Span::new(line, col, start, self.pos),
                        format!("invalid digit '{c}' in base-{base} integer literal"),
                    );
                } else {
                    break;
                }
            }
            if digit_count == 0 {
                self.error(
                    codes::UNEXPECTED_CHAR,
                    Span::new(line, col, start, self.pos),
                    format!("expected digits after `0{base}`"),
                );
            }
        } else {
            while let Some(c) = self.peek() {
                if c.is_ascii_digit()
                    || (c == '_' && self.peek_nth(1).is_some_and(|n| n.is_ascii_digit() || n == '_'))
                {
                    self.advance();
                } else {
                    break;
                }
            }
            if !after_dot
                && self.peek() == Some('.')
                && self.peek_nth(1).is_some_and(|c| c.is_ascii_digit())
            {
                is_float = true;
                self.advance();
                while let Some(c) = self.peek() {
                    if c.is_ascii_digit()
                        || (c == '_'
                            && self.peek_nth(1).is_some_and(|n| n.is_ascii_digit() || n == '_'))
                    {
                        self.advance();
                    } else {
                        break;
                    }
                }
            }
            if !after_dot && matches!(self.peek(), Some('e' | 'E')) {
                is_float = true;
                self.advance();
                if matches!(self.peek(), Some('+' | '-')) {
                    self.advance();
                }
                let mut exp_digits = 0usize;
                while let Some(c) = self.peek() {
                    if c.is_ascii_digit() {
                        exp_digits += 1;
                        self.advance();
                    } else if c == '_'
                        && self.peek_nth(1).is_some_and(|n| n.is_ascii_digit() || n == '_')
                    {
                        self.advance();
                    } else {
                        break;
                    }
                }
                if exp_digits == 0 {
                    self.error(
                        codes::UNEXPECTED_CHAR,
                        Span::new(line, col, start, self.pos),
                        "expected exponent digits in float literal",
                    );
                }
            }
        }

        if self.peek() == Some('_') && self.peek_nth(1).is_some_and(|c| c.is_ascii_alphabetic()) {
            self.advance();
            while let Some(c) = self.peek() {
                if c.is_ascii_alphanumeric() {
                    self.advance();
                } else {
                    break;
                }
            }
        }

        let text = self.src[start..self.pos].to_string();
        if text.ends_with("_f16")
            || text.ends_with("_bf16")
            || text.ends_with("_f32")
            || text.ends_with("_f64")
        {
            if is_radix {
                self.error(
                    codes::UNEXPECTED_CHAR,
                    Span::new(line, col, start, self.pos),
                    "radix integer literal cannot have a float type suffix",
                );
            } else {
                is_float = true;
            }
        }
        Token {
            kind: if is_float {
                TokenKind::FloatLit(text)
            } else {
                TokenKind::IntLit(text)
            },
            span: Span::new(line, col, start, self.pos),
        }
    }

    fn lex_string(&mut self) -> Token {
        let line = self.line;
        let col = self.col;
        let start = self.pos;
        self.advance();
        let mut val = String::new();
        let mut closed = false;

        while let Some(c) = self.peek() {
            if c == '"' {
                self.advance();
                closed = true;
                break;
            } else if c == '\\' {
                self.advance();
                if let Some(esc) = self.peek() {
                    self.advance();
                    match esc {
                        'n' => val.push('\n'),
                        'r' => val.push('\r'),
                        't' => val.push('\t'),
                        '\\' => val.push('\\'),
                        '"' => val.push('"'),
                        '0' => val.push('\0'),
                        other => val.push(other),
                    }
                }
            } else {
                val.push(c);
                self.advance();
            }
        }

        if !closed {
            self.error(
                codes::UNTERMINATED_STRING,
                Span::new(line, col, start, self.pos),
                "unterminated string literal",
            );
        }

        Token {
            kind: TokenKind::StringLit(val),
            span: Span::new(line, col, start, self.pos),
        }
    }

    fn lex_raw_string(&mut self) -> Token {
        let line = self.line;
        let col = self.col;
        let start = self.pos;
        self.advance();
        self.advance();
        let mut val = String::new();
        let mut closed = false;
        while let Some(c) = self.peek() {
            if c == '"' {
                self.advance();
                closed = true;
                break;
            }
            val.push(c);
            self.advance();
        }
        if !closed {
            self.error(
                codes::UNTERMINATED_STRING,
                Span::new(line, col, start, self.pos),
                "unterminated raw string literal",
            );
        }
        Token {
            kind: TokenKind::StringLit(val),
            span: Span::new(line, col, start, self.pos),
        }
    }

    fn lex_f_string(&mut self) -> Token {
        let line = self.line;
        let col = self.col;
        let start = self.pos;
        self.advance(); // 'f'
        self.advance(); // '"'
        let mut val = String::new();
        let mut closed = false;
        let mut brace_depth = 0usize;
        let mut in_inner_str = false;
        let mut in_inner_char = false;
        while let Some(c) = self.peek() {
            if brace_depth > 0 {
                if in_inner_str {
                    val.push(c);
                    self.advance();
                    if c == '\\' {
                        if let Some(esc) = self.peek() {
                            val.push(esc);
                            self.advance();
                        }
                    } else if c == '"' {
                        in_inner_str = false;
                    }
                    continue;
                }
                if in_inner_char {
                    val.push(c);
                    self.advance();
                    if c == '\\' {
                        if let Some(esc) = self.peek() {
                            val.push(esc);
                            self.advance();
                        }
                    } else if c == '\'' {
                        in_inner_char = false;
                    }
                    continue;
                }
                if c == '"' {
                    in_inner_str = true;
                    val.push(c);
                    self.advance();
                    continue;
                }
                if c == '\'' {
                    in_inner_char = true;
                    val.push(c);
                    self.advance();
                    continue;
                }
                if c == '{' {
                    brace_depth += 1;
                } else if c == '}' {
                    brace_depth -= 1;
                }
                val.push(c);
                self.advance();
                continue;
            }
            if c == '"' {
                self.advance();
                closed = true;
                break;
            }
            if c == '{' {
                if self.peek_nth(1) == Some('{') {
                    val.push('{');
                    val.push('{');
                    self.advance();
                    self.advance();
                } else {
                    brace_depth = 1;
                    val.push('{');
                    self.advance();
                }
                continue;
            }
            if c == '}' && self.peek_nth(1) == Some('}') {
                val.push('}');
                val.push('}');
                self.advance();
                self.advance();
                continue;
            }
            if c == '\\' {
                self.advance();
                if let Some(esc) = self.peek() {
                    self.advance();
                    match esc {
                        'n' => val.push('\n'),
                        't' => val.push('\t'),
                        'r' => val.push('\r'),
                        '\\' => val.push('\\'),
                        '"' => val.push('"'),
                        '0' => val.push('\0'),
                        '{' => {
                            val.push('{');
                            val.push('{');
                        }
                        '}' => {
                            val.push('}');
                            val.push('}');
                        }
                        other => val.push(other),
                    }
                }
            } else {
                val.push(c);
                self.advance();
            }
        }
        if !closed {
            self.error(
                codes::UNTERMINATED_STRING,
                Span::new(line, col, start, self.pos),
                "unterminated f-string literal",
            );
        }
        Token {
            kind: TokenKind::FStringLit(val),
            span: Span::new(line, col, start, self.pos),
        }
    }

    fn lex_char(&mut self) -> Token {
        let line = self.line;
        let col = self.col;
        let start = self.pos;
        self.advance();
        let ch = match self.peek() {
            Some('\\') => {
                self.advance();
                let esc = self.peek().unwrap_or('\0');
                self.advance();
                match esc {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    '\\' => '\\',
                    '\'' => '\'',
                    '0' => '\0',
                    other => other,
                }
            }
            Some(c) => {
                self.advance();
                c
            }
            None => '\0',
        };
        if self.peek() == Some('\'') {
            self.advance();
        } else {
            while let Some(c) = self.peek() {
                if c == '\'' {
                    self.advance();
                    break;
                }
                if c == '\n' {
                    break;
                }
                self.advance();
            }
            self.error(
                codes::INVALID_CHAR_LITERAL,
                Span::new(line, col, start, self.pos),
                "invalid character literal",
            );
        }
        Token {
            kind: TokenKind::CharLit(ch),
            span: Span::new(line, col, start, self.pos),
        }
    }

    fn lex_punct(&mut self) -> Option<Token> {
        let line = self.line;
        let col = self.col;
        let start = self.pos;
        let c0 = self.peek()?;
        let c1 = self.peek_nth(1);
        let c2 = self.peek_nth(2);

        let (kind, len) = match (c0, c1, c2) {
            ('.', Some('.'), Some('=')) => (TokenKind::DotDotEq, 3),
            ('.', Some('.'), _) => (TokenKind::DotDot, 2),
            ('-', Some('>'), _) => (TokenKind::Arrow, 2),
            ('=', Some('>'), _) => (TokenKind::FatArrow, 2),
            ('=', Some('='), _) => (TokenKind::EqEq, 2),
            ('!', Some('='), _) => (TokenKind::BangEq, 2),
            ('<', Some('='), _) => (TokenKind::LtEq, 2),
            ('>', Some('='), _) => (TokenKind::GtEq, 2),
            ('<', Some('<'), _) => (TokenKind::Shl, 2),
            ('>', Some('>'), _) => (TokenKind::Shr, 2),
            ('+', Some('='), _) => (TokenKind::PlusEq, 2),
            ('-', Some('='), _) => (TokenKind::MinusEq, 2),
            ('*', Some('='), _) => (TokenKind::StarEq, 2),
            ('/', Some('='), _) => (TokenKind::SlashEq, 2),
            ('%', Some('='), _) => (TokenKind::PercentEq, 2),
            ('(', _, _) => (TokenKind::LParen, 1),
            (')', _, _) => (TokenKind::RParen, 1),
            ('{', _, _) => (TokenKind::LBrace, 1),
            ('}', _, _) => (TokenKind::RBrace, 1),
            ('[', _, _) => (TokenKind::LBracket, 1),
            (']', _, _) => (TokenKind::RBracket, 1),
            ('@', _, _) => (TokenKind::At, 1),
            (',', _, _) => (TokenKind::Comma, 1),
            (':', _, _) => (TokenKind::Colon, 1),
            (';', _, _) => (TokenKind::Semi, 1),
            ('.', _, _) => (TokenKind::Dot, 1),
            ('?', _, _) => (TokenKind::Question, 1),
            ('!', _, _) => (TokenKind::Bang, 1),
            ('=', _, _) => (TokenKind::Eq, 1),
            ('<', _, _) => (TokenKind::Lt, 1),
            ('>', _, _) => (TokenKind::Gt, 1),
            ('+', _, _) => (TokenKind::Plus, 1),
            ('-', _, _) => (TokenKind::Minus, 1),
            ('*', _, _) => (TokenKind::Star, 1),
            ('/', _, _) => (TokenKind::Slash, 1),
            ('%', _, _) => (TokenKind::Percent, 1),
            ('&', _, _) => (TokenKind::Amp, 1),
            ('|', Some('>'), _) => (TokenKind::PipeGt, 2),
            ('|', _, _) => (TokenKind::Pipe, 1),
            ('^', _, _) => (TokenKind::Caret, 1),
            ('~', _, _) => (TokenKind::Tilde, 1),
            _ => return None,
        };

        for _ in 0..len {
            self.advance();
        }
        Some(Token {
            kind,
            span: Span::new(line, col, start, self.pos),
        })
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn peek_nth(&self, n: usize) -> Option<char> {
        self.src[self.pos..].chars().nth(n)
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}
