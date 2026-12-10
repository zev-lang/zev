use crate::ast::{Block, Expr, MatchArm, MatchBody, Pattern, Stmt};
use crate::parser::Parser;
use crate::token::{Keyword, TokenKind};

impl<'a> Parser<'a> {
    pub(super) fn parse_block(&mut self) -> Result<Block, ()> {
        let span = self.peek().span;
        self.expect(TokenKind::LBrace)?;
        self.skip_sep();
        let mut stmts = Vec::new();
        while !self.check(TokenKind::RBrace) && !self.is_eof() {
            let start_pos = self.pos;
            match self.parse_stmt() {
                Ok(s) => stmts.push(s),
                Err(_) => {
                    self.sync_to_newline();
                    if self.pos == start_pos {
                        self.advance();
                    }
                }
            }
            self.skip_sep();
        }
        self.expect(TokenKind::RBrace)?;
        Ok(Block { stmts, span })
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ()> {
        let span = self.peek().span;

        if self.check_kw(Keyword::Let)
            || self.check_kw(Keyword::Var)
            || self.check_kw(Keyword::Const)
        {
            let is_var = self.eat_kw(Keyword::Var);
            let is_const = if !is_var {
                self.eat_kw(Keyword::Const)
            } else {
                false
            };
            if !is_var && !is_const {
                self.expect_kw(Keyword::Let)?;
            }
            let pattern = self.parse_pattern()?;
            let ty = if self.eat(TokenKind::Colon) {
                Some(self.parse_type()?)
            } else {
                None
            };
            self.expect(TokenKind::Eq)?;
            let value = self.parse_expr()?;
            return Ok(Stmt::Binding {
                is_var,
                is_const,
                pattern,
                ty,
                value,
                span,
            });
        }

        if self.eat_kw(Keyword::Return) {
            let val = if self.at_stmt_end() {
                None
            } else {
                Some(self.parse_expr()?)
            };
            return Ok(Stmt::Return(val, span));
        }

        if self.eat_kw(Keyword::Defer) {
            let expr = self.parse_expr()?;
            return Ok(Stmt::Defer(expr, span));
        }

        if self.eat_kw(Keyword::Break) {
            return Ok(Stmt::Break(span));
        }

        if self.eat_kw(Keyword::Continue) {
            return Ok(Stmt::Continue(span));
        }

        if self.check_kw(Keyword::If) {
            return self.parse_if_stmt();
        }

        if self.eat_kw(Keyword::For) {
            let var_name = self.expect_ident()?;
            self.expect_kw(Keyword::In)?;
            let iter = self.parse_expr_no_struct()?;
            let body = self.parse_block()?;
            return Ok(Stmt::For {
                var_name,
                iter,
                body,
                span,
            });
        }

        if self.eat_kw(Keyword::While) {
            let cond = self.parse_expr_no_struct()?;
            let body = self.parse_block()?;
            return Ok(Stmt::While { cond, body, span });
        }

        if self.eat_kw(Keyword::Loop) {
            let body = self.parse_block()?;
            return Ok(Stmt::Loop { body, span });
        }

        if self.eat_kw(Keyword::Match) {
            let scrutinee = self.parse_expr_no_struct()?;
            let arms = self.parse_match_arms()?;
            return Ok(Stmt::Match {
                scrutinee,
                arms,
                span,
            });
        }

        if self.eat_kw(Keyword::Region) {
            let name = self.expect_ident()?;
            self.expect(TokenKind::Eq)?;
            let init = self.parse_expr_no_struct()?;
            let body = self.parse_block()?;
            return Ok(Stmt::Region {
                name,
                init,
                body,
                span,
            });
        }

        if self.eat_kw(Keyword::Unsafe) {
            let body = self.parse_block()?;
            return Ok(Stmt::Unsafe { body, span });
        }

        let expr = self.parse_expr()?;
        if let Some(op) = self.eat_assign_op() {
            let value = self.parse_expr()?;
            return Ok(Stmt::Assign {
                target: expr,
                op,
                value,
                span,
            });
        }

        Ok(Stmt::Expr(expr, span))
    }

    fn parse_if_stmt(&mut self) -> Result<Stmt, ()> {
        let span = self.peek().span;
        self.expect_kw(Keyword::If)?;
        let cond = self.parse_expr_no_struct()?;
        let then_block = self.parse_block()?;
        let else_branch = if self.eat_kw(Keyword::Else) {
            if self.check_kw(Keyword::If) {
                Some(Box::new(self.parse_if_stmt()?))
            } else {
                let b_span = self.peek().span;
                let b = self.parse_block()?;
                Some(Box::new(Stmt::If {
                    cond: Expr::Bool(true),
                    then_block: b,
                    else_branch: None,
                    span: zev_diag::Span::new(b_span.line, 0, b_span.start, b_span.end),
                }))
            }
        } else {
            None
        };
        Ok(Stmt::If {
            cond,
            then_block,
            else_branch,
            span,
        })
    }

    pub(super) fn parse_match_arms(&mut self) -> Result<Vec<MatchArm>, ()> {
        self.expect(TokenKind::LBrace)?;
        self.skip_sep();
        let mut arms = Vec::new();
        while !self.check(TokenKind::RBrace) && !self.is_eof() {
            let span = self.peek().span;
            let pattern = self.parse_pattern()?;
            self.expect(TokenKind::FatArrow)?;
            let body = if self.check(TokenKind::LBrace) {
                MatchBody::Block(self.parse_block()?)
            } else if self.eat_kw(Keyword::Return) {
                let val = if self.at_stmt_end() || self.check(TokenKind::Comma) {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                MatchBody::Block(Block {
                    stmts: vec![Stmt::Return(val, span)],
                    span,
                })
            } else if self.eat_kw(Keyword::Break) {
                MatchBody::Block(Block {
                    stmts: vec![Stmt::Break(span)],
                    span,
                })
            } else if self.eat_kw(Keyword::Continue) {
                MatchBody::Block(Block {
                    stmts: vec![Stmt::Continue(span)],
                    span,
                })
            } else {
                MatchBody::Expr(self.parse_expr()?)
            };
            arms.push(MatchArm {
                pattern,
                body,
                span,
            });
            self.eat(TokenKind::Comma);
            self.skip_sep();
        }
        self.expect(TokenKind::RBrace)?;
        Ok(arms)
    }

    fn parse_pattern(&mut self) -> Result<Pattern, ()> {
        if self.eat(TokenKind::LParen) {
            let mut pats = Vec::new();
            while !self.check(TokenKind::RParen) && !self.is_eof() {
                pats.push(self.parse_pattern()?);
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen)?;
            return Ok(Pattern::Tuple(pats));
        }

        let first = self.expect_ident()?;
        if first == "_" {
            return Ok(Pattern::Wildcard);
        }
        let mut path = vec![first];
        while self.eat(TokenKind::Dot) {
            path.push(self.expect_ident()?);
        }
        if self.eat(TokenKind::LParen) {
            let mut args = Vec::new();
            while !self.check(TokenKind::RParen) && !self.is_eof() {
                args.push(self.parse_pattern()?);
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen)?;
            Ok(Pattern::Variant { path, args })
        } else if path.len() > 1 {
            Ok(Pattern::Variant {
                path,
                args: Vec::new(),
            })
        } else {
            Ok(Pattern::Ident(path.into_iter().next().unwrap()))
        }
    }

    fn eat_assign_op(&mut self) -> Option<String> {
        let op = match self.peek().kind {
            TokenKind::Eq => "=",
            TokenKind::PlusEq => "+=",
            TokenKind::MinusEq => "-=",
            TokenKind::StarEq => "*=",
            TokenKind::SlashEq => "/=",
            TokenKind::PercentEq => "%=",
            _ => return None,
        };
        self.advance();
        Some(op.to_string())
    }
}
