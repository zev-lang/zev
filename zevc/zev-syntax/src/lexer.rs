use zev_diag::{Diagnostic, Span};

use crate::token::{Keyword, Token, TokenKind, lookup_keyword};

pub struct Lexer<'a> {
    file: &'a str,
    src: &'a str,
    pos: usize,
    line: usize,
    col: usize,
    paren_depth: usize,
    bracket_depth: usize,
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
            paren_depth: 0,
            bracket_depth: 0,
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
                if self.paren_depth == 0
                    && self.bracket_depth == 0
                    && !tokens.is_empty()
                    && !Self::suppresses_newline(&tokens.last().unwrap().kind)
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
                self.skip_block_comment();
                continue;
            }

            if ch == 'r' && self.peek_nth(1) == Some('"') {
                tokens.push(self.lex_raw_string());
                continue;
            }

            if is_ident_start(ch) {
                tokens.push(self.lex_ident_or_kw());
                continue;
            }

            if ch.is_ascii_digit() {
                tokens.push(self.lex_number());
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
                    TokenKind::LParen => self.paren_depth += 1,
                    TokenKind::RParen => self.paren_depth = self.paren_depth.saturating_sub(1),
                    TokenKind::LBracket => self.bracket_depth += 1,
                    TokenKind::RBracket => {
                        self.bracket_depth = self.bracket_depth.saturating_sub(1)
                    }
                    _ => {}
                }
                tokens.push(tok);
            } else {
                let start = self.pos;
                let line = self.line;
                let col = self.col;
                self.advance();
                self.diagnostics.push(Diagnostic::error(
                    "E0001",
                    "lexer_error",
                    self.file,
                    Span::new(line, col, start, self.pos),
                    format!("unexpected character '{ch}'"),
                ));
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
                | TokenKind::Caret
                | TokenKind::Shl
                | TokenKind::Shr
                | TokenKind::Kw(Keyword::And)
                | TokenKind::Kw(Keyword::Or)
                | TokenKind::Kw(Keyword::Not)
        )
    }

    fn skip_block_comment(&mut self) {
        let start_line = self.line;
        let start_col = self.col;
        let start = self.pos;
        self.advance();
        self.advance();
        let mut depth = 1usize;
        while !self.is_eof() && depth > 0 {
            if self.peek() == Some('/') && self.peek_nth(1) == Some('*') {
                self.advance();
                self.advance();
                depth += 1;
            } else if self.peek() == Some('*') && self.peek_nth(1) == Some('/') {
                self.advance();
                self.advance();
                depth -= 1;
            } else {
                self.advance();
            }
        }
        if depth > 0 {
            self.diagnostics.push(Diagnostic::error(
                "E0002",
                "lexer_error",
                self.file,
                Span::new(start_line, start_col, start, self.pos),
                "unterminated block comment",
            ));
        }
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

    fn lex_number(&mut self) -> Token {
        let line = self.line;
        let col = self.col;
        let start = self.pos;
        let mut is_float = false;

        if self.peek() == Some('0')
            && matches!(self.peek_nth(1), Some('x' | 'X' | 'b' | 'B' | 'o' | 'O'))
        {
            self.advance();
            self.advance();
            while let Some(c) = self.peek() {
                if c.is_ascii_hexdigit() || c == '_' {
                    self.advance();
                } else {
                    break;
                }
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
            if self.peek() == Some('.') && self.peek_nth(1).is_some_and(|c| c.is_ascii_digit()) {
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
            if matches!(self.peek(), Some('e' | 'E')) {
                is_float = true;
                self.advance();
                if matches!(self.peek(), Some('+' | '-')) {
                    self.advance();
                }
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
        if text.contains("_f16")
            || text.contains("_bf16")
            || text.contains("_f32")
            || text.contains("_f64")
        {
            is_float = true;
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
            self.diagnostics.push(Diagnostic::error(
                "E0003",
                "lexer_error",
                self.file,
                Span::new(line, col, start, self.pos),
                "unterminated string literal",
            ));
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
            self.diagnostics.push(Diagnostic::error(
                "E0003",
                "lexer_error",
                self.file,
                Span::new(line, col, start, self.pos),
                "unterminated raw string literal",
            ));
        }
        Token {
            kind: TokenKind::StringLit(val),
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
            self.diagnostics.push(Diagnostic::error(
                "E0004",
                "lexer_error",
                self.file,
                Span::new(line, col, start, self.pos),
                "unterminated character literal",
            ));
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
