use crate::ast::*;
use crate::lexer::TokenKind;

use super::Parser;

fn compound_assign_op(tok: &TokenKind) -> Option<BinaryOp> {
    Some(match tok {
        TokenKind::PlusEq => BinaryOp::Add,
        TokenKind::MinusEq => BinaryOp::Sub,
        TokenKind::StarEq => BinaryOp::Mul,
        TokenKind::SlashEq => BinaryOp::Div,
        TokenKind::PercentEq => BinaryOp::Rem,
        TokenKind::AmpEq => BinaryOp::BitAnd,
        TokenKind::PipeEq => BinaryOp::BitOr,
        TokenKind::CaretEq => BinaryOp::BitXor,
        TokenKind::ShlEq => BinaryOp::Shl,
        TokenKind::ShrEq => BinaryOp::Shr,
        _ => return None,
    })
}

impl Parser {
    fn find_index_assign_offset(&self, start_offset: usize) -> Option<usize> {
        let mut depth = 0usize;
        let mut offset = start_offset;
        while let Some(tok) = self.peek_at(offset) {
            match tok {
                TokenKind::LBracket => depth += 1,
                TokenKind::RBracket => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        let next = offset + 1;
                        return if self.peek_at(next) == Some(&TokenKind::Eq)
                            || self.peek_at(next).and_then(compound_assign_op).is_some()
                        {
                            Some(next)
                        } else {
                            None
                        };
                    }
                }
                TokenKind::Eof => return None,
                _ => {}
            }
            offset += 1;
        }
        None
    }

    pub(super) fn parse_block(&mut self) -> Result<Block, ()> {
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

    pub(super) fn parse_stmt(&mut self) -> Result<Stmt, ()> {
        match self.peek_kind().clone() {
            TokenKind::Let | TokenKind::Var => self.parse_let(),
            TokenKind::If => self.parse_if(),
            TokenKind::While => self.parse_while(),
            TokenKind::For => self.parse_for(),
            TokenKind::Match => self.parse_match(),
            TokenKind::Region => self.parse_region(),
            TokenKind::Unsafe => self.parse_unsafe(),
            TokenKind::Defer => self.parse_defer(),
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
                // `ident = expr` or `ident op= expr`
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
                } else if let Some(bop) = self.peek_at(1).and_then(compound_assign_op) {
                    let start = self.advance().span;
                    self.advance();
                    let rhs = self.parse_expr(0)?;
                    let span = start.merge(rhs.span);
                    let lhs = Expr {
                        kind: ExprKind::Ident(name.clone()),
                        span: start,
                    };
                    Ok(Stmt::Assign {
                        target: AssignTarget::Var(name),
                        value: Expr {
                            kind: ExprKind::Binary {
                                op: bop,
                                lhs: Box::new(lhs),
                                rhs: Box::new(rhs),
                            },
                            span,
                        },
                        span,
                    })
                } else if self.peek_at(1) == Some(&TokenKind::LBracket)
                    && let Some(after_idx) = self.find_index_assign_offset(1)
                {
                    // `ident[idx] = val` or `ident[idx] op= val` -> `vec_set(mut ident, idx, ...)`
                    let is_eq = self.peek_at(after_idx) == Some(&TokenKind::Eq);
                    let bop_opt = self.peek_at(after_idx).and_then(compound_assign_op);
                    if is_eq || bop_opt.is_some() {
                        let start = self.advance().span; // ident
                        self.advance(); // '['
                        let idx_expr = self.parse_expr(0)?;
                        self.expect(&TokenKind::RBracket, "']'")?;
                        self.advance(); // '=' or 'op='
                        let rhs = self.parse_expr(0)?;
                        let span = start.merge(rhs.span);
                        let val_expr = if let Some(bop) = bop_opt {
                            let get_call = Expr {
                                kind: ExprKind::Call {
                                    callee: "vec_get".to_string(),
                                    type_args: Vec::new(),
                                    args: vec![
                                        Expr {
                                            kind: ExprKind::Borrow {
                                                mutable: false,
                                                name: name.clone(),
                                            },
                                            span: start,
                                        },
                                        idx_expr.clone(),
                                    ],
                                },
                                span,
                            };
                            Expr {
                                kind: ExprKind::Binary {
                                    op: bop,
                                    lhs: Box::new(get_call),
                                    rhs: Box::new(rhs),
                                },
                                span,
                            }
                        } else {
                            rhs
                        };
                        let call = Expr {
                            kind: ExprKind::Call {
                                callee: "vec_set".to_string(),
                                type_args: Vec::new(),
                                args: vec![
                                    Expr {
                                        kind: ExprKind::Borrow {
                                            mutable: true,
                                            name,
                                        },
                                        span: start,
                                    },
                                    idx_expr,
                                    val_expr,
                                ],
                            },
                            span,
                        };
                        return Ok(Stmt::Expr { expr: call, span });
                    }
                    let expr = self.parse_expr(0)?;
                    let span = expr.span;
                    Ok(Stmt::Expr { expr, span })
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
                } else if self.peek_at(1) == Some(&TokenKind::Dot)
                    && matches!(self.peek_at(2), Some(TokenKind::Ident(_)))
                    && let Some(bop) = self.peek_at(3).and_then(compound_assign_op)
                {
                    // `ident.field op= expr`
                    let start = self.advance().span;
                    self.advance(); // '.'
                    let (field, fspan) = self.expect_ident("field name")?;
                    self.advance(); // 'op='
                    let rhs = self.parse_expr(0)?;
                    let span = start.merge(rhs.span);
                    let lhs = Expr {
                        kind: ExprKind::Field {
                            base: Box::new(Expr {
                                kind: ExprKind::Ident(name.clone()),
                                span: start,
                            }),
                            field: field.clone(),
                        },
                        span: start.merge(fspan),
                    };
                    Ok(Stmt::Assign {
                        target: AssignTarget::Field { base: name, field },
                        value: Expr {
                            kind: ExprKind::Binary {
                                op: bop,
                                lhs: Box::new(lhs),
                                rhs: Box::new(rhs),
                            },
                            span,
                        },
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
        if matches!(self.peek_kind(), TokenKind::Let) {
            self.advance();
            let (pattern, pspan) = self.parse_pattern()?;
            self.expect(&TokenKind::Eq, "'='")?;
            let expr = self.parse_expr(0)?;
            let then_bb = self.parse_block()?;
            let else_bb = if matches!(self.peek_kind(), TokenKind::Else) {
                self.advance();
                if matches!(self.peek_kind(), TokenKind::If) {
                    let nested = self.parse_if()?;
                    let span = match &nested {
                        Stmt::If { span, .. } | Stmt::Match { span, .. } => *span,
                        _ => kw.span,
                    };
                    Block {
                        stmts: vec![nested],
                        span,
                    }
                } else {
                    self.parse_block()?
                }
            } else {
                Block {
                    stmts: Vec::new(),
                    span: then_bb.span,
                }
            };
            let end = else_bb.span;
            return Ok(Stmt::Match {
                expr,
                arms: vec![
                    MatchArm {
                        pattern,
                        body: then_bb.clone(),
                        span: pspan.merge(then_bb.span),
                    },
                    MatchArm {
                        pattern: Pattern::Wildcard,
                        body: else_bb.clone(),
                        span: else_bb.span,
                    },
                ],
                span: kw.span.merge(end),
            });
        }
        let cond = self.parse_expr(0)?;
        let then_bb = self.parse_block()?;
        let else_bb = if matches!(self.peek_kind(), TokenKind::Else) {
            self.advance();
            if matches!(self.peek_kind(), TokenKind::If) {
                let nested = self.parse_if()?;
                let span = match &nested {
                    Stmt::If { span, .. } | Stmt::Match { span, .. } => *span,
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
        let (var, var_span) = self.expect_ident("loop variable name")?;
        self.expect(&TokenKind::In, "'in'")?;
        let start = self.parse_expr(0)?;
        if matches!(self.peek_kind(), TokenKind::DotDot) {
            self.advance();
            let end = self.parse_expr(0)?;
            let body = self.parse_block()?;
            let span = kw.span.merge(body.span);
            return Ok(Stmt::ForRange {
                var,
                start,
                end,
                body,
                span,
            });
        }

        // Desugar `for x in v { body }` into:
        //   for __zev_idx in 0..vec_len(ref v) { let x = vec_get(ref v, __zev_idx); body... }
        let iter_expr = match &start.kind {
            ExprKind::Ident(name) => Expr {
                kind: ExprKind::Borrow {
                    mutable: false,
                    name: name.clone(),
                },
                span: start.span,
            },
            _ => start,
        };
        let mut body = self.parse_block()?;
        let span = kw.span.merge(body.span);
        let idx_name = "__zev_for_idx".to_string();
        let len_call = Expr {
            kind: ExprKind::Call {
                callee: "vec_len".to_string(),
                type_args: Vec::new(),
                args: vec![iter_expr.clone()],
            },
            span: iter_expr.span,
        };
        let get_call = Expr {
            kind: ExprKind::Call {
                callee: "vec_get".to_string(),
                type_args: Vec::new(),
                args: vec![
                    iter_expr,
                    Expr {
                        kind: ExprKind::Ident(idx_name.clone()),
                        span: var_span,
                    },
                ],
            },
            span: var_span,
        };
        body.stmts.insert(
            0,
            Stmt::Let {
                name: var,
                mutable: false,
                ty: None,
                init: get_call,
                span: var_span,
            },
        );
        Ok(Stmt::ForRange {
            var: idx_name,
            start: Expr {
                kind: ExprKind::Int(0),
                span: kw.span,
            },
            end: len_call,
            body,
            span,
        })
    }

    fn parse_pattern(&mut self) -> Result<(Pattern, crate::diag::Span), ()> {
        let ptok = self.advance();
        let pattern = match ptok.kind {
            TokenKind::Int(v) => Pattern::Int(v),
            TokenKind::Minus => match self.advance().kind {
                TokenKind::Int(v) => Pattern::Int(-v),
                other => {
                    self.error(
                        "Z0105",
                        format!("expected integer after '-', found {:?}", other),
                        ptok.span,
                    );
                    return Err(());
                }
            },
            TokenKind::True => Pattern::Bool(true),
            TokenKind::False => Pattern::Bool(false),
            TokenKind::Str(s) => Pattern::Str(s),
            TokenKind::Ident(ref s) if s == "_" => Pattern::Wildcard,
            TokenKind::Ident(variant)
                if matches!(variant.as_str(), "Ok" | "Err" | "Some" | "None")
                    && !matches!(self.peek_kind(), TokenKind::Dot) =>
            {
                let enum_name = if variant == "Ok" || variant == "Err" {
                    "Result".to_string()
                } else {
                    "Option".to_string()
                };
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
                self.error(
                    "Z0105",
                    format!("expected match pattern, found {:?}", other),
                    ptok.span,
                );
                return Err(());
            }
        };
        Ok((pattern, ptok.span))
    }

    fn parse_match(&mut self) -> Result<Stmt, ()> {
        let kw = self.expect(&TokenKind::Match, "'match'")?;
        let expr = self.parse_expr(0)?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut arms = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            let (pattern, pspan) = self.parse_pattern()?;
            let ptok = crate::lexer::Token {
                kind: TokenKind::Eof,
                span: pspan,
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
                    | Stmt::Region { span, .. }
                    | Stmt::Unsafe { span, .. }
                    | Stmt::Defer { span, .. } => *span,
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

    fn parse_unsafe(&mut self) -> Result<Stmt, ()> {
        let kw = self.expect(&TokenKind::Unsafe, "'unsafe'")?;
        let body = self.parse_block()?;
        Ok(Stmt::Unsafe {
            body: body.clone(),
            span: kw.span.merge(body.span),
        })
    }

    fn parse_defer(&mut self) -> Result<Stmt, ()> {
        let kw = self.expect(&TokenKind::Defer, "'defer'")?;
        let body = self.parse_block()?;
        Ok(Stmt::Defer {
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
}
