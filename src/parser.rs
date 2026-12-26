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
    let mut structs = Vec::new();
    let mut enums = Vec::new();
    let mut functions = Vec::new();
    while !p.is_eof() {
        match p.peek_kind() {
            TokenKind::Import => match p.parse_import() {
                Ok(imp) => imports.push(imp),
                Err(()) => p.sync_to_top(),
            },
            TokenKind::Struct => match p.parse_struct() {
                Ok(s) => structs.push(s),
                Err(()) => p.sync_to_top(),
            },
            TokenKind::Enum => match p.parse_enum() {
                Ok(e) => enums.push(e),
                Err(()) => p.sync_to_top(),
            },
            TokenKind::Fn | TokenKind::At => match p.parse_func() {
                Ok(f) => functions.push(f),
                Err(()) => p.sync_to_top(),
            },
            _ => {
                let tok = p.peek().clone();
                p.error(
                    "Z0101",
                    format!("expected 'import', 'fn', '@test', 'enum', or 'struct', found {:?}", tok.kind),
                    tok.span,
                );
                p.advance();
            }
        }
    }
    if p.diags.is_empty() {
        Ok(Program {
            imports,
            structs,
            enums,
            functions,
        })
    } else {
        Err(p.diags)
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    diags: Vec<Diagnostic>,
}

impl Parser {
    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn peek_at(&self, offset: usize) -> Option<&TokenKind> {
        self.tokens.get(self.pos + offset).map(|t| &t.kind)
    }

    fn peek_kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    fn is_eof(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Eof)
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if !self.is_eof() {
            self.pos += 1;
        }
        tok
    }

    fn error(&mut self, code: &'static str, msg: impl Into<String>, span: Span) {
        self.diags.push(Diagnostic::new(code, msg, span));
    }

    fn expect(&mut self, expected: &TokenKind, what: &str) -> Result<Token, ()> {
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

    fn expect_ident(&mut self, what: &str) -> Result<(String, Span), ()> {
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

    fn sync_to_top(&mut self) {
        while !self.is_eof() {
            if matches!(
                self.peek_kind(),
                TokenKind::Fn | TokenKind::Struct | TokenKind::Enum | TokenKind::Import | TokenKind::At
            ) {
                return;
            }
            self.advance();
        }
    }

    fn parse_import(&mut self) -> Result<ImportDecl, ()> {
        let kw = self.expect(&TokenKind::Import, "'import'")?;
        let (first, mut end) = self.expect_ident("module path")?;
        let mut path = vec![first];
        while matches!(self.peek_kind(), TokenKind::Dot) {
            self.advance();
            let (seg, seg_span) = self.expect_ident("module segment")?;
            end = seg_span;
            path.push(seg);
        }
        Ok(ImportDecl {
            path,
            span: kw.span.merge(end),
        })
    }

    fn parse_type(&mut self) -> Result<Type, ()> {
        let tok = self.peek().clone();
        match &tok.kind {
            TokenKind::Ref => {
                self.advance();
                let inner = self.parse_type()?;
                Ok(Type::Ref(Box::new(inner)))
            }
            TokenKind::Mut => {
                self.advance();
                let inner = self.parse_type()?;
                Ok(Type::Mut(Box::new(inner)))
            }
            TokenKind::LParen => {
                self.advance();
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(Type::Unit)
            }
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.advance();
                match name.as_str() {
                    "i64" => Ok(Type::I64),
                    "i32" => Ok(Type::I32),
                    "u64" => Ok(Type::U64),
                    "u8" => Ok(Type::U8),
                    "f64" => Ok(Type::F64),
                    "bool" => Ok(Type::Bool),
                    "str" => Ok(Type::Str),
                    "StrBuf" => Ok(Type::StrBuf),
                    "Vec" => {
                        self.expect(&TokenKind::LBracket, "'['")?;
                        let elem = self.parse_type()?;
                        self.expect(&TokenKind::RBracket, "']'")?;
                        Ok(Type::Vec(Box::new(elem)))
                    }
                    "Option" => {
                        self.expect(&TokenKind::LBracket, "'['")?;
                        let inner = self.parse_type()?;
                        self.expect(&TokenKind::RBracket, "']'")?;
                        if !inner.is_word_scalar() {
                            self.error(
                                "Z0103",
                                format!("Option[T] currently supports 1-word types, found '{}'", inner.name()),
                                tok.span,
                            );
                            return Err(());
                        }
                        Ok(Type::Option(Box::new(inner)))
                    }
                    "Result" => {
                        self.expect(&TokenKind::LBracket, "'['")?;
                        let ok_t = self.parse_type()?;
                        self.expect(&TokenKind::Comma, "','")?;
                        let err_t = self.parse_type()?;
                        self.expect(&TokenKind::RBracket, "']'")?;
                        if !ok_t.is_word_scalar() || !err_t.is_word_scalar() {
                            self.error(
                                "Z0103",
                                format!(
                                    "Result[T, E] currently supports 1-word types, found 'Result[{}, {}]'",
                                    ok_t.name(),
                                    err_t.name()
                                ),
                                tok.span,
                            );
                            return Err(());
                        }
                        Ok(Type::Result(Box::new(ok_t), Box::new(err_t)))
                    }
                    other => {
                        if matches!(self.peek_kind(), TokenKind::LBracket) {
                            self.advance();
                            let mut type_args = Vec::new();
                            while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof) {
                                type_args.push(self.parse_type()?);
                                if matches!(self.peek_kind(), TokenKind::Comma) {
                                    self.advance();
                                } else {
                                    break;
                                }
                            }
                            self.expect(&TokenKind::RBracket, "']'")?;
                            let mangled_args: Vec<String> =
                                type_args.iter().map(|t| t.name().replace(' ', "_")).collect();
                            Ok(Type::Struct(format!("{}__{}", other, mangled_args.join("_"))))
                        } else {
                            Ok(Type::Struct(other.to_string()))
                        }
                    }
                }
            }
            _ => {
                self.error(
                    "Z0103",
                    format!("expected type, found {:?}", tok.kind),
                    tok.span,
                );
                Err(())
            }
        }
    }

    fn parse_enum(&mut self) -> Result<EnumDecl, ()> {
        let kw = self.expect(&TokenKind::Enum, "'enum'")?;
        let (name, _) = self.expect_ident("enum name")?;
        let mut type_params = Vec::new();
        if matches!(self.peek_kind(), TokenKind::LBracket) {
            self.advance();
            while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof) {
                let (tp, _) = self.expect_ident("type parameter")?;
                type_params.push(tp);
                if matches!(self.peek_kind(), TokenKind::Comma) {
                    self.advance();
                } else {
                    break;
                }
            }
            self.expect(&TokenKind::RBracket, "']'")?;
        }
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut variants = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            let (vname, vspan) = self.expect_ident("variant name")?;
            let payload = if matches!(self.peek_kind(), TokenKind::LParen) {
                self.advance();
                let ty = self.parse_type()?;
                self.expect(&TokenKind::RParen, "')'")?;
                Some(ty)
            } else {
                None
            };
            variants.push(VariantDecl {
                name: vname,
                payload,
                span: vspan,
            });
            if matches!(self.peek_kind(), TokenKind::Comma | TokenKind::Semicolon) {
                self.advance();
            }
        }
        let close = self.expect(&TokenKind::RBrace, "'}'")?;
        Ok(EnumDecl {
            name,
            type_params,
            variants,
            span: kw.span.merge(close.span),
        })
    }

    fn parse_struct(&mut self) -> Result<StructDecl, ()> {
        let kw = self.expect(&TokenKind::Struct, "'struct'")?;
        let (name, _) = self.expect_ident("struct name")?;
        let mut type_params = Vec::new();
        if matches!(self.peek_kind(), TokenKind::LBracket) {
            self.advance();
            while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof) {
                let (tp, _) = self.expect_ident("type parameter")?;
                type_params.push(tp);
                if matches!(self.peek_kind(), TokenKind::Comma) {
                    self.advance();
                } else {
                    break;
                }
            }
            self.expect(&TokenKind::RBracket, "']'")?;
        }
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut fields = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            let (fname, fspan) = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let fty = self.parse_type()?;
            fields.push(FieldDecl {
                name: fname,
                ty: fty,
                span: fspan,
            });
            if matches!(self.peek_kind(), TokenKind::Comma | TokenKind::Semicolon) {
                self.advance();
            }
        }
        let close = self.expect(&TokenKind::RBrace, "'}'")?;
        Ok(StructDecl {
            name,
            type_params,
            fields,
            span: kw.span.merge(close.span),
        })
    }

    fn parse_func(&mut self) -> Result<FuncDecl, ()> {
        let mut is_test = false;
        let mut attr_start: Option<Span> = None;
        while matches!(self.peek_kind(), TokenKind::At) {
            let at = self.advance();
            if attr_start.is_none() {
                attr_start = Some(at.span);
            }
            let (attr_name, attr_span) = self.expect_ident("attribute name")?;
            if attr_name == "test" {
                is_test = true;
            } else {
                self.error(
                    "Z0106",
                    format!("unknown attribute '@{}'", attr_name),
                    attr_span,
                );
                return Err(());
            }
        }
        let fn_tok = self.expect(&TokenKind::Fn, "'fn'")?;
        let start_span = attr_start.unwrap_or(fn_tok.span);
        let (name, _) = self.expect_ident("function name")?;
        let mut type_params = Vec::new();
        if matches!(self.peek_kind(), TokenKind::LBracket) {
            self.advance();
            while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof) {
                let (tp, _) = self.expect_ident("type parameter")?;
                type_params.push(tp);
                if matches!(self.peek_kind(), TokenKind::Comma) {
                    self.advance();
                } else {
                    break;
                }
            }
            self.expect(&TokenKind::RBracket, "']'")?;
        }
        self.expect(&TokenKind::LParen, "'('")?;
        let mut params = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
            let (pname, pspan) = self.expect_ident("parameter name")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let pty = self.parse_type()?;
            params.push(Param {
                name: pname,
                ty: pty,
                span: pspan,
            });
            if matches!(self.peek_kind(), TokenKind::Comma) {
                self.advance();
            } else {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "')'")?;
        let ret_ty = if matches!(self.peek_kind(), TokenKind::Arrow) {
            self.advance();
            self.parse_type()?
        } else {
            Type::Unit
        };
        let mut requires = Vec::new();
        let mut ensures = Vec::new();
        loop {
            match self.peek_kind() {
                TokenKind::Requires => {
                    self.advance();
                    requires.push(self.parse_expr(0)?);
                }
                TokenKind::Ensures => {
                    self.advance();
                    ensures.push(self.parse_expr(0)?);
                }
                _ => break,
            }
        }
        let body = self.parse_block()?;
        let span = start_span.merge(body.span);
        Ok(FuncDecl {
            name,
            type_params,
            params,
            ret_ty,
            requires,
            ensures,
            is_test,
            body,
            span,
        })
    }

    fn parse_block(&mut self) -> Result<Block, ()> {
        let open = self.expect(&TokenKind::LBrace, "'{'")?;
        let mut stmts = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            if matches!(self.peek_kind(), TokenKind::Semicolon) {
                self.advance();
                continue;
            }
            stmts.push(self.parse_stmt()?);
        }
        let close = self.expect(&TokenKind::RBrace, "'}'")?;
        Ok(Block {
            stmts,
            span: open.span.merge(close.span),
        })
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ()> {
        match self.peek_kind().clone() {
            TokenKind::Let | TokenKind::Var => self.parse_let(),
            TokenKind::If => self.parse_if(),
            TokenKind::While => self.parse_while(),
            TokenKind::For => self.parse_for(),
            TokenKind::Match => self.parse_match(),
            TokenKind::Region => self.parse_region(),
            TokenKind::Return => self.parse_return(),
            TokenKind::Break => {
                let tok = self.advance();
                Ok(Stmt::Break { span: tok.span })
            }
            TokenKind::Continue => {
                let tok = self.advance();
                Ok(Stmt::Continue { span: tok.span })
            }
            TokenKind::Ident(name) => {
                // `ident = expr`
                if self.peek_at(1) == Some(&TokenKind::Eq) {
                    let start = self.advance().span;
                    self.advance();
                    let value = self.parse_expr(0)?;
                    let span = start.merge(value.span);
                    Ok(Stmt::Assign {
                        target: AssignTarget::Var(name),
                        value,
                        span,
                    })
                } else if self.peek_at(1) == Some(&TokenKind::Dot)
                    && matches!(self.peek_at(2), Some(TokenKind::Ident(_)))
                    && self.peek_at(3) == Some(&TokenKind::Eq)
                {
                    // `ident.field = expr`
                    let start = self.advance().span;
                    self.advance(); // '.'
                    let (field, _) = self.expect_ident("field name")?;
                    self.advance(); // '='
                    let value = self.parse_expr(0)?;
                    let span = start.merge(value.span);
                    Ok(Stmt::Assign {
                        target: AssignTarget::Field { base: name, field },
                        value,
                        span,
                    })
                } else {
                    let expr = self.parse_expr(0)?;
                    let span = expr.span;
                    Ok(Stmt::Expr { expr, span })
                }
            }
            _ => {
                let expr = self.parse_expr(0)?;
                let span = expr.span;
                Ok(Stmt::Expr { expr, span })
            }
        }
    }

    fn parse_let(&mut self) -> Result<Stmt, ()> {
        let kw = self.advance();
        let mutable = matches!(kw.kind, TokenKind::Var);
        let (name, _) = self.expect_ident("variable name")?;
        let ty = if matches!(self.peek_kind(), TokenKind::Colon) {
            self.advance();
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "'='")?;
        let init = self.parse_expr(0)?;
        let span = kw.span.merge(init.span);
        Ok(Stmt::Let {
            name,
            mutable,
            ty,
            init,
            span,
        })
    }

    fn parse_if(&mut self) -> Result<Stmt, ()> {
        let kw = self.expect(&TokenKind::If, "'if'")?;
        let cond = self.parse_expr(0)?;
        let then_bb = self.parse_block()?;
        let else_bb = if matches!(self.peek_kind(), TokenKind::Else) {
            self.advance();
            if matches!(self.peek_kind(), TokenKind::If) {
                let nested = self.parse_if()?;
                let span = match &nested {
                    Stmt::If { span, .. } => *span,
                    _ => kw.span,
                };
                Some(Block {
                    stmts: vec![nested],
                    span,
                })
            } else {
                Some(self.parse_block()?)
            }
        } else {
            None
        };
        let end = else_bb.as_ref().map(|b| b.span).unwrap_or(then_bb.span);
        Ok(Stmt::If {
            cond,
            then_bb,
            else_bb,
            span: kw.span.merge(end),
        })
    }

    fn parse_while(&mut self) -> Result<Stmt, ()> {
        let kw = self.expect(&TokenKind::While, "'while'")?;
        let cond = self.parse_expr(0)?;
        let body = self.parse_block()?;
        Ok(Stmt::While {
            cond,
            body: body.clone(),
            span: kw.span.merge(body.span),
        })
    }

    fn parse_for(&mut self) -> Result<Stmt, ()> {
        let kw = self.expect(&TokenKind::For, "'for'")?;
        let (var, _) = self.expect_ident("loop variable name")?;
        self.expect(&TokenKind::In, "'in'")?;
        let start = self.parse_expr(0)?;
        self.expect(&TokenKind::DotDot, "'..'")?;
        let end = self.parse_expr(0)?;
        let body = self.parse_block()?;
        let span = kw.span.merge(body.span);
        Ok(Stmt::ForRange {
            var,
            start,
            end,
            body,
            span,
        })
    }

    fn parse_match(&mut self) -> Result<Stmt, ()> {
        let kw = self.expect(&TokenKind::Match, "'match'")?;
        let expr = self.parse_expr(0)?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut arms = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            let ptok = self.advance();
            let pattern = match ptok.kind {
                TokenKind::Int(v) => Pattern::Int(v),
                TokenKind::Minus => match self.advance().kind {
                    TokenKind::Int(v) => Pattern::Int(-v),
                    other => {
                        self.error("Z0105", format!("expected integer after '-', found {:?}", other), ptok.span);
                        return Err(());
                    }
                },
                TokenKind::True => Pattern::Bool(true),
                TokenKind::False => Pattern::Bool(false),
                TokenKind::Ident(ref s) if s == "_" => Pattern::Wildcard,
                TokenKind::Ident(enum_name) if matches!(self.peek_kind(), TokenKind::Dot) => {
                    self.advance(); // '.'
                    let (variant, _) = self.expect_ident("variant name")?;
                    let binding = if matches!(self.peek_kind(), TokenKind::LParen) {
                        self.advance();
                        let (bname, _) = self.expect_ident("binding name")?;
                        self.expect(&TokenKind::RParen, "')'")?;
                        Some(bname)
                    } else {
                        None
                    };
                    Pattern::Variant {
                        enum_name,
                        variant,
                        binding,
                    }
                }
                other => {
                    self.error("Z0105", format!("expected match pattern, found {:?}", other), ptok.span);
                    return Err(());
                }
            };
            self.expect(&TokenKind::FatArrow, "'=>'")?;
            let body = if matches!(self.peek_kind(), TokenKind::LBrace) {
                self.parse_block()?
            } else {
                let stmt = self.parse_stmt()?;
                let sspan = match &stmt {
                    Stmt::Return { span, .. }
                    | Stmt::Assign { span, .. }
                    | Stmt::Expr { span, .. }
                    | Stmt::Break { span }
                    | Stmt::Continue { span }
                    | Stmt::Let { span, .. }
                    | Stmt::If { span, .. }
                    | Stmt::While { span, .. }
                    | Stmt::ForRange { span, .. }
                    | Stmt::Match { span, .. }
                    | Stmt::Region { span, .. } => *span,
                };
                Block {
                    stmts: vec![stmt],
                    span: sspan,
                }
            };
            let arm_span = ptok.span.merge(body.span);
            arms.push(MatchArm {
                pattern,
                body,
                span: arm_span,
            });
            if matches!(self.peek_kind(), TokenKind::Comma) {
                self.advance();
            }
        }
        let close = self.expect(&TokenKind::RBrace, "'}'")?;
        Ok(Stmt::Match {
            expr,
            arms,
            span: kw.span.merge(close.span),
        })
    }

    fn parse_region(&mut self) -> Result<Stmt, ()> {
        let kw = self.expect(&TokenKind::Region, "'region'")?;
        let (name, _) = self.expect_ident("region name")?;
        let body = self.parse_block()?;
        Ok(Stmt::Region {
            name,
            body: body.clone(),
            span: kw.span.merge(body.span),
        })
    }

    fn parse_return(&mut self) -> Result<Stmt, ()> {
        let kw = self.expect(&TokenKind::Return, "'return'")?;
        if matches!(
            self.peek_kind(),
            TokenKind::RBrace | TokenKind::Semicolon | TokenKind::Eof
        ) {
            return Ok(Stmt::Return {
                value: None,
                span: kw.span,
            });
        }
        let expr = self.parse_expr(0)?;
        let span = kw.span.merge(expr.span);
        Ok(Stmt::Return {
            value: Some(expr),
            span,
        })
    }

    fn parse_expr(&mut self, min_prec: u8) -> Result<Expr, ()> {
        let mut lhs = self.parse_unary()?;

        loop {
            let (op, prec) = match self.peek_kind() {
                TokenKind::OrOr => (BinaryOp::Or, 1),
                TokenKind::AndAnd => (BinaryOp::And, 2),
                TokenKind::Pipe => (BinaryOp::BitOr, 3),
                TokenKind::Caret => (BinaryOp::BitXor, 4),
                TokenKind::Amp => (BinaryOp::BitAnd, 5),
                TokenKind::EqEq => (BinaryOp::Eq, 6),
                TokenKind::NotEq => (BinaryOp::NotEq, 6),
                TokenKind::Lt => (BinaryOp::Lt, 7),
                TokenKind::LtEq => (BinaryOp::LtEq, 7),
                TokenKind::Gt => (BinaryOp::Gt, 7),
                TokenKind::GtEq => (BinaryOp::GtEq, 7),
                TokenKind::Shl => (BinaryOp::Shl, 8),
                TokenKind::Shr => (BinaryOp::Shr, 8),
                TokenKind::Plus => (BinaryOp::Add, 9),
                TokenKind::Minus => (BinaryOp::Sub, 9),
                TokenKind::Star => (BinaryOp::Mul, 10),
                TokenKind::Slash => (BinaryOp::Div, 10),
                TokenKind::Percent => (BinaryOp::Rem, 10),
                _ => break,
            };
            if prec < min_prec {
                break;
            }
            self.advance();
            let rhs = self.parse_expr(prec + 1)?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }

        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, ()> {
        match self.peek_kind() {
            TokenKind::Minus => {
                let op_tok = self.advance();
                let expr = self.parse_unary()?;
                let span = op_tok.span.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            TokenKind::Bang => {
                let op_tok = self.advance();
                let expr = self.parse_unary()?;
                let span = op_tok.span.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            TokenKind::Ref | TokenKind::Mut => {
                let kw = self.advance();
                let mutable = matches!(kw.kind, TokenKind::Mut);
                let (name, nspan) = self.expect_ident("variable name to borrow")?;
                Ok(Expr {
                    kind: ExprKind::Borrow { mutable, name },
                    span: kw.span.merge(nspan),
                })
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, ()> {
        let mut expr = self.parse_primary()?;
        loop {
            if matches!(self.peek_kind(), TokenKind::Dot) {
                self.advance();
                let (field, fspan) = self.expect_ident("field name")?;
                let span = expr.span.merge(fspan);
                expr = Expr {
                    kind: ExprKind::Field {
                        base: Box::new(expr),
                        field,
                    },
                    span,
                };
            } else if matches!(self.peek_kind(), TokenKind::Question) {
                let q = self.advance();
                let span = expr.span.merge(q.span);
                expr = Expr {
                    kind: ExprKind::Try(Box::new(expr)),
                    span,
                };
            } else if matches!(self.peek_kind(), TokenKind::As) {
                self.advance();
                let target = self.parse_type()?;
                let span = expr.span;
                expr = Expr {
                    kind: ExprKind::Cast {
                        expr: Box::new(expr),
                        target,
                    },
                    span,
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn looks_like_struct_init(&self) -> bool {
        if self.peek_kind() != &TokenKind::LBrace {
            return false;
        }
        matches!(self.peek_at(1), Some(TokenKind::RBrace))
            || (matches!(self.peek_at(1), Some(TokenKind::Ident(_)))
                && self.peek_at(2) == Some(&TokenKind::Colon))
    }

    fn parse_primary(&mut self) -> Result<Expr, ()> {
        let tok = self.advance();
        match tok.kind {
            TokenKind::Int(v) => Ok(Expr {
                kind: ExprKind::Int(v),
                span: tok.span,
            }),
            TokenKind::FloatBits(bits) => Ok(Expr {
                kind: ExprKind::FloatBits(bits),
                span: tok.span,
            }),
            TokenKind::True => Ok(Expr {
                kind: ExprKind::Bool(true),
                span: tok.span,
            }),
            TokenKind::False => Ok(Expr {
                kind: ExprKind::Bool(false),
                span: tok.span,
            }),
            TokenKind::Str(s) => Ok(Expr {
                kind: ExprKind::Str(s),
                span: tok.span,
            }),
            TokenKind::LParen => {
                let expr = self.parse_expr(0)?;
                let close = self.expect(&TokenKind::RParen, "')'")?;
                Ok(Expr {
                    kind: expr.kind,
                    span: tok.span.merge(close.span),
                })
            }
            TokenKind::Ident(name) => {
                // Generic call `name[T, U](args...)` OR generic struct init `Name[T, U] { ... }`
                if matches!(self.peek_kind(), TokenKind::LBracket) {
                    self.advance();
                    let mut type_args = Vec::new();
                    while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof) {
                        type_args.push(self.parse_type()?);
                        if matches!(self.peek_kind(), TokenKind::Comma) {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RBracket, "']'")?;
                    if self.looks_like_struct_init() {
                        self.advance(); // '{'
                        let mut fields = Vec::new();
                        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
                            let (fname, _) = self.expect_ident("field name")?;
                            self.expect(&TokenKind::Colon, "':'")?;
                            let val = self.parse_expr(0)?;
                            fields.push((fname, val));
                            if matches!(self.peek_kind(), TokenKind::Comma) {
                                self.advance();
                            } else {
                                break;
                            }
                        }
                        let close = self.expect(&TokenKind::RBrace, "'}'")?;
                        Ok(Expr {
                            kind: ExprKind::StructInit {
                                name,
                                type_args,
                                fields,
                            },
                            span: tok.span.merge(close.span),
                        })
                    } else if matches!(self.peek_kind(), TokenKind::Dot) {
                        // Generic enum variant init: `Maybe[i64].Just(42)` or `Maybe[i64].Nothing`
                        self.advance(); // '.'
                        let (variant, mut end) = self.expect_ident("variant name")?;
                        let payload = if matches!(self.peek_kind(), TokenKind::LParen) {
                            self.advance();
                            let val = self.parse_expr(0)?;
                            end = self.expect(&TokenKind::RParen, "')'")?.span;
                            Some(Box::new(val))
                        } else {
                            None
                        };
                        Ok(Expr {
                            kind: ExprKind::VariantInit {
                                enum_name: name,
                                type_args,
                                variant,
                                payload,
                            },
                            span: tok.span.merge(end),
                        })
                    } else {
                        self.expect(&TokenKind::LParen, "'('")?;
                        let mut args = Vec::new();
                        while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
                            args.push(self.parse_expr(0)?);
                            if matches!(self.peek_kind(), TokenKind::Comma) {
                                self.advance();
                            } else {
                                break;
                            }
                        }
                        let close = self.expect(&TokenKind::RParen, "')'")?;
                        Ok(Expr {
                            kind: ExprKind::Call {
                                callee: name,
                                type_args,
                                args,
                            },
                            span: tok.span.merge(close.span),
                        })
                    }
                } else if matches!(self.peek_kind(), TokenKind::LParen) {
                    self.advance();
                    let mut args = Vec::new();
                    while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
                        args.push(self.parse_expr(0)?);
                        if matches!(self.peek_kind(), TokenKind::Comma) {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                    let close = self.expect(&TokenKind::RParen, "')'")?;
                    Ok(Expr {
                        kind: ExprKind::Call {
                            callee: name,
                            type_args: Vec::new(),
                            args,
                        },
                        span: tok.span.merge(close.span),
                    })
                } else if name
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_uppercase())
                    .unwrap_or(false)
                    && matches!(self.peek_kind(), TokenKind::Dot)
                {
                    // Enum variant construction: `Shape.Circle(10)` or `Color.Red`
                    self.advance(); // '.'
                    let (variant, mut end) = self.expect_ident("variant name")?;
                    let payload = if matches!(self.peek_kind(), TokenKind::LParen) {
                        self.advance();
                        let val = self.parse_expr(0)?;
                        end = self.expect(&TokenKind::RParen, "')'")?.span;
                        Some(Box::new(val))
                    } else {
                        None
                    };
                    Ok(Expr {
                        kind: ExprKind::VariantInit {
                            enum_name: name,
                            type_args: Vec::new(),
                            variant,
                            payload,
                        },
                        span: tok.span.merge(end),
                    })
                } else if self.looks_like_struct_init() {
                    self.advance(); // '{'
                    let mut fields = Vec::new();
                    while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
                        let (fname, _) = self.expect_ident("field name")?;
                        self.expect(&TokenKind::Colon, "':'")?;
                        let val = self.parse_expr(0)?;
                        fields.push((fname, val));
                        if matches!(self.peek_kind(), TokenKind::Comma) {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                    let close = self.expect(&TokenKind::RBrace, "'}'")?;
                    Ok(Expr {
                        kind: ExprKind::StructInit {
                            name,
                            type_args: Vec::new(),
                            fields,
                        },
                        span: tok.span.merge(close.span),
                    })
                } else {
                    Ok(Expr {
                        kind: ExprKind::Ident(name),
                        span: tok.span,
                    })
                }
            }
            other => {
                self.error(
                    "Z0104",
                    format!("expected expression, found {:?}", other),
                    tok.span,
                );
                Err(())
            }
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
