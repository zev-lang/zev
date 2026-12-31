mod decl;
mod expr;
mod stmt;

use crate::ast::*;
use crate::diag::{Diagnostic, Span};
use crate::lexer::{Token, TokenKind};

pub fn parse(tokens: Vec<Token>) -> Result<Program, Vec<Diagnostic>> {
    let mut p = Parser {
        tokens,
        pos: 0,
        diags: Vec::new(),
    };
    let mut imports = Vec::new();
    let mut consts = Vec::new();
    let mut structs = Vec::new();
    let mut enums = Vec::new();
    let mut traits = Vec::new();
    let mut trait_impls = Vec::new();
    let mut externs = Vec::new();
    let mut functions = Vec::new();
    while !p.is_eof() {
        let is_pub = if matches!(p.peek_kind(), TokenKind::Pub) {
            true
        } else {
            false
        };
        let next_kind = if is_pub {
            p.peek_at(1).cloned()
        } else {
            Some(p.peek_kind().clone())
        };
        match next_kind.as_ref() {
            Some(TokenKind::Import) if !is_pub => match p.parse_import() {
                Ok(imp) => imports.push(imp),
                Err(()) => p.sync_to_top(),
            },
            Some(TokenKind::Const) => match p.parse_const() {
                Ok(c) => consts.push(c),
                Err(()) => p.sync_to_top(),
            },
            Some(TokenKind::Struct) => match p.parse_struct() {
                Ok(s) => structs.push(s),
                Err(()) => p.sync_to_top(),
            },
            Some(TokenKind::At) => {
                // Distinguish `@derive(...) struct ...` from `@test fn ...`
                let look = if is_pub { 3 } else { 2 };
                let is_struct_attr = matches!(
                    p.peek_at(look - 1),
                    Some(TokenKind::Ident(name)) if matches!(name.as_str(), "derive" | "repr")
                );
                if is_struct_attr {
                    match p.parse_struct() {
                        Ok(s) => structs.push(s),
                        Err(()) => p.sync_to_top(),
                    }
                } else {
                    match p.parse_func() {
                        Ok(f) => functions.push(f),
                        Err(()) => p.sync_to_top(),
                    }
                }
            }
            Some(TokenKind::Enum) => match p.parse_enum() {
                Ok(e) => enums.push(e),
                Err(()) => p.sync_to_top(),
            },
            Some(TokenKind::Trait) => match p.parse_trait() {
                Ok(tr) => traits.push(tr),
                Err(()) => p.sync_to_top(),
            },
            Some(TokenKind::Impl) if !is_pub => match p.parse_impl() {
                Ok((ti, mut methods)) => {
                    if let Some(t) = ti {
                        trait_impls.push(t);
                    }
                    functions.append(&mut methods);
                }
                Err(()) => p.sync_to_top(),
            },
            Some(TokenKind::Ident(s)) if s == "extern" => match p.parse_extern_func() {
                Ok(ef) => externs.push(ef),
                Err(()) => p.sync_to_top(),
            },
            Some(TokenKind::Fn) => match p.parse_func() {
                Ok(f) => functions.push(f),
                Err(()) => p.sync_to_top(),
            },
            _ => {
                let tok = p.peek().clone();
                p.error(
                    "Z0101",
                    format!("expected 'import', 'pub', 'fn', 'extern', '@test', 'enum', 'struct', 'trait', or 'impl', found {:?}", tok.kind),
                    tok.span,
                );
                p.advance();
            }
        }
    }
    if p.diags.is_empty() {
        Ok(Program {
            imports,
            consts,
            structs,
            enums,
            traits,
            trait_impls,
            externs,
            functions,
        })
    } else {
        Err(p.diags)
    }
}

pub(super) struct Parser {
    pub(super) tokens: Vec<Token>,
    pub(super) pos: usize,
    pub(super) diags: Vec<Diagnostic>,
}

impl Parser {
    pub(super) fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    pub(super) fn peek_at(&self, offset: usize) -> Option<&TokenKind> {
        self.tokens.get(self.pos + offset).map(|t| &t.kind)
    }

    pub(super) fn peek_kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    pub(super) fn is_eof(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Eof)
    }

    pub(super) fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if !self.is_eof() {
            self.pos += 1;
        }
        tok
    }

    pub(super) fn error(&mut self, code: &'static str, msg: impl Into<String>, span: Span) {
        self.diags.push(Diagnostic::new(code, msg, span));
    }

    pub(super) fn expect(&mut self, expected: &TokenKind, what: &str) -> Result<Token, ()> {
        if self.peek_kind() == expected {
            Ok(self.advance())
        } else {
            let tok = self.peek().clone();
            self.error(
                "Z0101",
                format!("expected {}, found {:?}", what, tok.kind),
                tok.span,
            );
            Err(())
        }
    }

    pub(super) fn expect_ident(&mut self, what: &str) -> Result<(String, Span), ()> {
        let tok = self.peek().clone();
        if let TokenKind::Ident(name) = tok.kind {
            self.advance();
            Ok((name, tok.span))
        } else {
            self.error(
                "Z0102",
                format!("expected {}, found {:?}", what, tok.kind),
                tok.span,
            );
            Err(())
        }
    }

    pub(super) fn sync_to_top(&mut self) {
        while !self.is_eof() {
            if matches!(
                self.peek_kind(),
                TokenKind::Pub
                    | TokenKind::Const
                    | TokenKind::Fn
                    | TokenKind::Struct
                    | TokenKind::Enum
                    | TokenKind::Trait
                    | TokenKind::Impl
                    | TokenKind::Import
                    | TokenKind::At
            ) {
                return;
            }
            self.advance();
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    #[test]
    fn parse_precedence_and_if() {
        let src = r#"
        fn main() -> i64 {
            let x = 1 + 2 * 3
            if x == 7 {
                return 42
            } else {
                return 0
            }
        }
        "#;
        let prog = parse(lex(src).unwrap()).unwrap();
        assert_eq!(prog.functions.len(), 1);
        assert_eq!(prog.functions[0].name, "main");
        assert_eq!(prog.functions[0].body.stmts.len(), 2);
    }

    #[test]
    fn parse_struct_and_borrow() {
        let src = r#"
        struct Point { x: i64, y: i64 }
        fn get_x(p: ref Point) -> i64 { return p.x }
        fn main() -> i64 {
            var p = Point { x: 10, y: 20 }
            return get_x(ref p)
        }
        "#;
        let prog = parse(lex(src).unwrap()).unwrap();
        assert_eq!(prog.structs.len(), 1);
        assert_eq!(prog.functions.len(), 2);
    }
}
