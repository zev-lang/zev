mod expr;
mod stmt;
mod ty;

use zev_diag::{codes, DiagCode, Diagnostic, Span};

use crate::ast::*;
use crate::token::{Keyword, Token, TokenKind};

pub struct Parser<'a> {
    file: &'a str,
    tokens: &'a [Token],
    pos: usize,
    pending_gt: bool,
    allow_struct_lit: bool,
    pub diagnostics: Vec<Diagnostic>,
}

impl<'a> Parser<'a> {
    pub fn new(file: &'a str, tokens: &'a [Token]) -> Self {
        Self {
            file,
            tokens,
            pos: 0,
            pending_gt: false,
            allow_struct_lit: true,
            diagnostics: Vec::new(),
        }
    }

    pub fn parse_program(mut self) -> (Program, Vec<Diagnostic>) {
        let mut module = None;
        let mut uses = Vec::new();
        let mut items = Vec::new();
        let comments: Vec<Comment> = self
            .tokens
            .iter()
            .filter_map(|t| match &t.kind {
                TokenKind::DocComment(text) => Some(Comment {
                    line: t.span.line,
                    col: t.span.col,
                    is_doc: true,
                    text: text.clone(),
                }),
                TokenKind::LineComment(text) => Some(Comment {
                    line: t.span.line,
                    col: t.span.col,
                    is_doc: false,
                    text: text.clone(),
                }),
                _ => None,
            })
            .collect();

        self.skip_trivia();

        if self.eat_kw(Keyword::Module) {
            if let Ok(path) = self.parse_dot_path() {
                module = Some(path);
            }
            self.skip_sep();
        }

        while self.check_kw(Keyword::Use) {
            let span = self.peek().span;
            self.advance();
            match self.parse_use_decl(span) {
                Ok(u) => uses.push(u),
                Err(_) => self.sync_to_newline(),
            }
            self.skip_sep();
        }

        while !self.is_eof() {
            self.skip_trivia();
            if self.is_eof() {
                break;
            }
            let start_pos = self.pos;
            match self.parse_item() {
                Ok(item) => items.push(item),
                Err(_) => {
                    self.sync_to_newline();
                    if self.pos == start_pos {
                        self.advance();
                    }
                }
            }
            self.skip_sep();
        }

        (
            Program {
                module,
                uses,
                items,
                comments,
            },
            self.diagnostics,
        )
    }

    fn parse_use_decl(&mut self, span: Span) -> Result<UseDecl, ()> {
        let mut path = vec![self.expect_ident()?];
        let mut group = None;

        while self.eat(TokenKind::Dot) {
            if self.eat(TokenKind::LBrace) {
                let mut names = Vec::new();
                while !self.check(TokenKind::RBrace) && !self.is_eof() {
                    names.push(self.expect_ident()?);
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RBrace)?;
                group = Some(names);
                break;
            } else {
                path.push(self.expect_ident()?);
            }
        }

        Ok(UseDecl { path, group, span })
    }

    fn parse_item(&mut self) -> Result<Item, ()> {
        let attrs = self.parse_attrs()?;
        let is_pub = self.eat_kw(Keyword::Pub);
        let span = self.peek().span;

        if self.check_kw(Keyword::Fn) {
            Ok(Item::Fn(self.parse_fn_decl(attrs, is_pub, true)?))
        } else if self.check_kw(Keyword::Struct) {
            Ok(Item::Struct(self.parse_struct_decl(attrs, is_pub)?))
        } else if self.check_kw(Keyword::Enum) {
            Ok(Item::Enum(self.parse_enum_decl(is_pub)?))
        } else if self.check_kw(Keyword::Trait) {
            Ok(Item::Trait(self.parse_trait_decl(is_pub)?))
        } else if self.check_kw(Keyword::Impl) {
            Ok(Item::Impl(self.parse_impl_decl()?))
        } else if self.eat_kw(Keyword::Extern) {
            let abi = match &self.peek().kind {
                TokenKind::StringLit(s) => {
                    let out = s.clone();
                    self.advance();
                    out
                }
                _ => {
                    self.error_here(
                        codes::SYNTAX_ERROR,
                        "expected ABI string literal after `extern`, e.g. `extern \"c\"`",
                    );
                    return Err(());
                }
            };
            self.expect(TokenKind::LBrace)?;
            self.skip_sep();
            let mut fns = Vec::new();
            while !self.check(TokenKind::RBrace) && !self.is_eof() {
                let m_attrs = self.parse_attrs()?;
                let m_pub = self.eat_kw(Keyword::Pub);
                fns.push(self.parse_fn_decl(m_attrs, m_pub, false)?);
                self.skip_sep();
            }
            self.expect(TokenKind::RBrace)?;
            Ok(Item::ExternBlock { abi, fns, span })
        } else if self.eat_kw(Keyword::Type) {
            let name = self.expect_ident()?;
            self.expect(TokenKind::Eq)?;
            let ty = self.parse_type()?;
            Ok(Item::TypeAlias {
                is_pub,
                name,
                ty,
                span,
            })
        } else if self.eat_kw(Keyword::Const) {
            if self.check_kw(Keyword::Fn) {
                let mut f = self.parse_fn_decl(attrs, is_pub, true)?;
                f.is_const = true;
                return Ok(Item::Fn(f));
            }
            let name = self.expect_ident()?;
            let ty = if self.eat(TokenKind::Colon) {
                Some(self.parse_type()?)
            } else {
                None
            };
            self.expect(TokenKind::Eq)?;
            let value = self.parse_expr()?;
            Ok(Item::Const {
                is_pub,
                name,
                ty,
                value,
                span,
            })
        } else {
            self.error_here(
                codes::EXPECTED_TOP_LEVEL_DECL,
                "expected top-level declaration (`fn`, `struct`, `enum`, `trait`, `impl`, `type`, `const`)",
            );
            Err(())
        }
    }

    fn parse_attrs(&mut self) -> Result<Vec<Attr>, ()> {
        let mut attrs = Vec::new();
        while self.check(TokenKind::At) {
            let span = self.peek().span;
            self.advance();
            let name = self.expect_ident()?;
            let mut args = Vec::new();
            if self.eat(TokenKind::LParen) {
                while !self.check(TokenKind::RParen) && !self.is_eof() {
                    args.push(self.parse_expr()?);
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RParen)?;
            }
            attrs.push(Attr { name, args, span });
            self.skip_trivia();
        }
        Ok(attrs)
    }

    fn parse_fn_decl(
        &mut self,
        attrs: Vec<Attr>,
        is_pub: bool,
        require_body: bool,
    ) -> Result<FnDecl, ()> {
        let span = self.peek().span;
        self.expect_kw(Keyword::Fn)?;
        let name = self.expect_ident()?;
        let generics = self.parse_generic_params()?;

        self.expect(TokenKind::LParen)?;
        let mut params = Vec::new();
        while !self.check(TokenKind::RParen) && !self.is_eof() {
            params.push(self.parse_param()?);
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen)?;

        let ret_type = if self.eat(TokenKind::Arrow) {
            Some(self.parse_type()?)
        } else {
            None
        };

        self.skip_newlines();
        let mut contracts = Vec::new();
        while self.check_kw(Keyword::Requires) || self.check_kw(Keyword::Ensures) {
            let c_span = self.peek().span;
            let is_ensures = self.eat_kw(Keyword::Ensures);
            if !is_ensures {
                self.expect_kw(Keyword::Requires)?;
            }
            let expr = self.parse_expr_no_struct()?;
            contracts.push(Contract {
                is_ensures,
                expr,
                span: c_span,
            });
            self.skip_newlines();
        }

        let body = if self.check(TokenKind::LBrace) {
            Some(self.parse_block()?)
        } else if require_body {
            self.error_here(codes::EXPECTED_FN_BODY, "expected function body `{ ... }`");
            return Err(());
        } else {
            None
        };

        Ok(FnDecl {
            attrs,
            is_pub,
            is_const: false,
            module_name: None,
            name,
            generics,
            params,
            ret_type,
            contracts,
            body,
            span,
        })
    }

    fn parse_param(&mut self) -> Result<Param, ()> {
        let span = self.peek().span;
        let intent = if self.eat_kw(Keyword::Mut) {
            Intent::Mut
        } else if self.eat_kw(Keyword::Move) {
            Intent::Move
        } else {
            Intent::Borrow
        };

        if self.eat_kw(Keyword::SelfVal) {
            return Ok(Param {
                intent,
                name: "self".to_string(),
                ty: None,
                span,
            });
        }

        let name = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        let ty = self.parse_type()?;
        Ok(Param {
            intent,
            name,
            ty: Some(ty),
            span,
        })
    }

    fn parse_struct_decl(&mut self, attrs: Vec<Attr>, is_pub: bool) -> Result<StructDecl, ()> {
        let span = self.peek().span;
        self.expect_kw(Keyword::Struct)?;
        let name = self.expect_ident()?;
        let generics = self.parse_generic_params()?;

        let mut fields = Vec::new();
        let mut tuple_fields = Vec::new();

        if self.eat(TokenKind::LParen) {
            while !self.check(TokenKind::RParen) && !self.is_eof() {
                tuple_fields.push(self.parse_type()?);
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen)?;
        } else {
            self.expect(TokenKind::LBrace)?;
            self.skip_sep();
            while !self.check(TokenKind::RBrace) && !self.is_eof() {
                let f_span = self.peek().span;
                let f_pub = self.eat_kw(Keyword::Pub);
                let f_name = self.expect_ident()?;
                self.expect(TokenKind::Colon)?;
                let f_ty = self.parse_type()?;
                fields.push(StructField {
                    is_pub: f_pub,
                    name: f_name,
                    ty: f_ty,
                    span: f_span,
                });
                self.eat(TokenKind::Comma);
                self.skip_sep();
            }
            self.expect(TokenKind::RBrace)?;
        }

        Ok(StructDecl {
            attrs,
            is_pub,
            name,
            generics,
            fields,
            tuple_fields,
            span,
        })
    }

    fn parse_enum_decl(&mut self, is_pub: bool) -> Result<EnumDecl, ()> {
        let span = self.peek().span;
        self.expect_kw(Keyword::Enum)?;
        let name = self.expect_ident()?;
        let generics = self.parse_generic_params()?;

        self.expect(TokenKind::LBrace)?;
        self.skip_sep();
        let mut variants = Vec::new();
        while !self.check(TokenKind::RBrace) && !self.is_eof() {
            let v_span = self.peek().span;
            let v_name = self.expect_ident()?;
            let mut payload = Vec::new();
            if self.eat(TokenKind::LParen) {
                while !self.check(TokenKind::RParen) && !self.is_eof() {
                    if matches!(self.peek().kind, TokenKind::Ident(_))
                        && self.peek_nth(1).kind == TokenKind::Colon
                    {
                        let p_name = self.expect_ident()?;
                        self.advance();
                        let p_ty = self.parse_type()?;
                        payload.push((Some(p_name), p_ty));
                    } else {
                        payload.push((None, self.parse_type()?));
                    }
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RParen)?;
            }
            variants.push(EnumVariant {
                name: v_name,
                payload,
                span: v_span,
            });
            self.eat(TokenKind::Comma);
            self.skip_sep();
        }
        self.expect(TokenKind::RBrace)?;

        Ok(EnumDecl {
            is_pub,
            name,
            generics,
            variants,
            span,
        })
    }

    fn parse_trait_decl(&mut self, is_pub: bool) -> Result<TraitDecl, ()> {
        let span = self.peek().span;
        self.expect_kw(Keyword::Trait)?;
        let name = self.expect_ident()?;
        let generics = self.parse_generic_params()?;
        self.expect(TokenKind::LBrace)?;
        self.skip_sep();
        let mut methods = Vec::new();
        while !self.check(TokenKind::RBrace) && !self.is_eof() {
            let attrs = self.parse_attrs()?;
            let m_pub = self.eat_kw(Keyword::Pub);
            methods.push(self.parse_fn_decl(attrs, m_pub, false)?);
            self.skip_sep();
        }
        self.expect(TokenKind::RBrace)?;
        Ok(TraitDecl {
            is_pub,
            name,
            generics,
            methods,
            span,
        })
    }

    fn parse_impl_decl(&mut self) -> Result<ImplDecl, ()> {
        let span = self.peek().span;
        self.expect_kw(Keyword::Impl)?;
        let first = self.parse_type()?;
        let (trait_name, trait_args, target) = if self.eat_kw(Keyword::For) {
            let (name, args) = match first {
                TypeExpr::Named { name, args } => (name, args),
                _ => {
                    self.error_here(codes::EXPECTED_TRAIT_NAME, "expected trait name before `for`");
                    return Err(());
                }
            };
            (Some(name), args, self.parse_type()?)
        } else {
            (None, Vec::new(), first)
        };

        self.expect(TokenKind::LBrace)?;
        self.skip_sep();
        let mut methods = Vec::new();
        while !self.check(TokenKind::RBrace) && !self.is_eof() {
            let attrs = self.parse_attrs()?;
            let m_pub = self.eat_kw(Keyword::Pub);
            methods.push(self.parse_fn_decl(attrs, m_pub, true)?);
            self.skip_sep();
        }
        self.expect(TokenKind::RBrace)?;

        Ok(ImplDecl {
            trait_name,
            trait_args,
            target,
            methods,
            span,
        })
    }

    fn parse_dot_path(&mut self) -> Result<Vec<String>, ()> {
        let mut path = vec![self.expect_ident()?];
        while self.eat(TokenKind::Dot) {
            path.push(self.expect_ident()?);
        }
        Ok(path)
    }

    fn at_stmt_end(&self) -> bool {
        matches!(
            self.peek().kind,
            TokenKind::Newline | TokenKind::Semi | TokenKind::RBrace | TokenKind::Eof
        )
    }

    fn skip_newlines(&mut self) {
        while matches!(
            self.peek().kind,
            TokenKind::Newline | TokenKind::DocComment(_) | TokenKind::LineComment(_)
        ) {
            self.advance();
        }
    }

    fn skip_trivia(&mut self) {
        self.skip_newlines();
    }

    fn skip_sep(&mut self) {
        while matches!(
            self.peek().kind,
            TokenKind::Newline
                | TokenKind::Semi
                | TokenKind::DocComment(_)
                | TokenKind::LineComment(_)
        ) {
            self.advance();
        }
    }

    fn sync_to_newline(&mut self) {
        while !self.is_eof()
            && !matches!(
                self.peek().kind,
                TokenKind::Newline | TokenKind::Semi | TokenKind::RBrace
            )
        {
            self.advance();
        }
    }

    fn is_eof(&self) -> bool {
        self.peek().kind == TokenKind::Eof
    }

    fn peek(&self) -> &Token {
        static EOF_TOKEN: Token = Token {
            kind: TokenKind::Eof,
            span: Span {
                line: 1,
                col: 1,
                start: 0,
                end: 0,
            },
        };
        self.tokens
            .get(self.pos)
            .or_else(|| self.tokens.last())
            .unwrap_or(&EOF_TOKEN)
    }

    fn peek_nth(&self, n: usize) -> &Token {
        static EOF_TOKEN: Token = Token {
            kind: TokenKind::Eof,
            span: Span {
                line: 1,
                col: 1,
                start: 0,
                end: 0,
            },
        };
        self.tokens
            .get(self.pos + n)
            .or_else(|| self.tokens.last())
            .unwrap_or(&EOF_TOKEN)
    }

    fn advance(&mut self) {
        if !self.is_eof() {
            self.pos += 1;
        }
    }

    fn check(&self, kind: TokenKind) -> bool {
        self.peek().kind == kind
    }

    fn check_kw(&self, kw: Keyword) -> bool {
        self.peek().kind == TokenKind::Kw(kw)
    }

    fn check_gt(&self) -> bool {
        self.pending_gt || matches!(self.peek().kind, TokenKind::Gt | TokenKind::Shr)
    }

    fn expect_gt(&mut self) -> Result<(), ()> {
        if self.pending_gt {
            self.pending_gt = false;
            return Ok(());
        }
        if self.eat(TokenKind::Gt) {
            return Ok(());
        }
        if self.eat(TokenKind::Shr) {
            self.pending_gt = true;
            return Ok(());
        }
        self.error_here(
            codes::SYNTAX_ERROR,
            format!("expected `Gt`, found `{:?}`", self.peek().kind),
        );
        Err(())
    }

    fn eat(&mut self, kind: TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn eat_kw(&mut self, kw: Keyword) -> bool {
        if self.check_kw(kw) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: TokenKind) -> Result<(), ()> {
        if self.eat(kind.clone()) {
            Ok(())
        } else {
            self.error_here(
                codes::SYNTAX_ERROR,
                format!("expected `{:?}`, found `{:?}`", kind, self.peek().kind),
            );
            Err(())
        }
    }

    fn expect_kw(&mut self, kw: Keyword) -> Result<(), ()> {
        if self.eat_kw(kw.clone()) {
            Ok(())
        } else {
            self.error_here(
                codes::SYNTAX_ERROR,
                format!("expected keyword `{:?}`, found `{:?}`", kw, self.peek().kind),
            );
            Err(())
        }
    }

    fn expect_ident(&mut self) -> Result<String, ()> {
        match &self.peek().kind {
            TokenKind::Ident(s) => {
                let out = s.clone();
                self.advance();
                Ok(out)
            }
            other => {
                self.error_here(
                    codes::EXPECTED_IDENT,
                    format!("expected identifier, found `{other:?}`"),
                );
                Err(())
            }
        }
    }

    fn error_here(&mut self, dc: DiagCode, message: impl Into<String>) {
        let span = self.peek().span;
        self.diagnostics
            .push(Diagnostic::from_code(dc, self.file, span, message));
    }
}
