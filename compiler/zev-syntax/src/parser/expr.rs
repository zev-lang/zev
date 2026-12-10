use zev_diag::codes;

use crate::ast::{Block, CallArg, Expr, Intent, Param, Stmt, TypeArg};
use crate::parser::Parser;
use crate::token::{Keyword, TokenKind};

impl<'a> Parser<'a> {
    pub(super) fn parse_expr_no_struct(&mut self) -> Result<Expr, ()> {
        let prev = self.allow_struct_lit;
        self.allow_struct_lit = false;
        let res = self.parse_expr();
        self.allow_struct_lit = prev;
        res
    }

    pub(super) fn parse_expr(&mut self) -> Result<Expr, ()> {
        self.parse_pipeline()
    }

    fn parse_pipeline(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_range()?;
        loop {
            let mut offset = 0usize;
            while matches!(self.peek_nth(offset).kind, TokenKind::Newline) {
                offset += 1;
            }
            if self.peek_nth(offset).kind != TokenKind::PipeGt {
                break;
            }
            for _ in 0..=offset {
                self.advance();
            }
            self.skip_newlines();
            let rhs = self.parse_range()?;
            left = Self::desugar_pipeline(left, rhs);
        }
        Ok(left)
    }

    fn desugar_pipeline(lhs: Expr, rhs: Expr) -> Expr {
        let arg = CallArg {
            intent: Intent::Borrow,
            label: None,
            value: lhs,
        };
        match rhs {
            Expr::Call {
                callee,
                type_args,
                mut args,
            } => {
                args.insert(0, arg);
                Expr::Call {
                    callee,
                    type_args,
                    args,
                }
            }
            Expr::Try(inner) => Expr::Try(Box::new(Self::desugar_pipeline(arg.value, *inner))),
            other => Expr::Call {
                callee: Box::new(other),
                type_args: Vec::new(),
                args: vec![arg],
            },
        }
    }

    fn parse_range(&mut self) -> Result<Expr, ()> {
        let left = self.parse_or()?;
        if self.eat(TokenKind::DotDotEq) {
            let right = self.parse_or()?;
            Ok(Expr::Range {
                start: Box::new(left),
                end: Box::new(right),
                inclusive: true,
            })
        } else if self.eat(TokenKind::DotDot) {
            let right = self.parse_or()?;
            Ok(Expr::Range {
                start: Box::new(left),
                end: Box::new(right),
                inclusive: false,
            })
        } else {
            Ok(left)
        }
    }

    fn parse_or(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_and()?;
        while self.eat_kw(Keyword::Or) {
            let right = self.parse_and()?;
            left = Expr::Binary {
                left: Box::new(left),
                op: "or".to_string(),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_eq()?;
        while self.eat_kw(Keyword::And) {
            let right = self.parse_eq()?;
            left = Expr::Binary {
                left: Box::new(left),
                op: "and".to_string(),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_eq(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_cmp()?;
        loop {
            let op = if self.eat(TokenKind::EqEq) {
                "=="
            } else if self.eat(TokenKind::BangEq) {
                "!="
            } else {
                break;
            };
            let right = self.parse_cmp()?;
            left = Expr::Binary {
                left: Box::new(left),
                op: op.to_string(),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_cmp(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_bitor()?;
        loop {
            let op = if self.eat(TokenKind::Lt) {
                "<"
            } else if self.eat(TokenKind::LtEq) {
                "<="
            } else if self.eat(TokenKind::Gt) {
                ">"
            } else if self.eat(TokenKind::GtEq) {
                ">="
            } else {
                break;
            };
            let right = self.parse_bitor()?;
            left = Expr::Binary {
                left: Box::new(left),
                op: op.to_string(),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_bitor(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_bitxor()?;
        while self.eat(TokenKind::Pipe) {
            let right = self.parse_bitxor()?;
            left = Expr::Binary {
                left: Box::new(left),
                op: "|".to_string(),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_bitxor(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_bitand()?;
        while self.eat(TokenKind::Caret) {
            let right = self.parse_bitand()?;
            left = Expr::Binary {
                left: Box::new(left),
                op: "^".to_string(),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_bitand(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_shift()?;
        while self.eat(TokenKind::Amp) {
            let right = self.parse_shift()?;
            left = Expr::Binary {
                left: Box::new(left),
                op: "&".to_string(),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_shift(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_add()?;
        loop {
            let op = if self.eat(TokenKind::Shl) {
                "<<"
            } else if self.eat(TokenKind::Shr) {
                ">>"
            } else {
                break;
            };
            let right = self.parse_add()?;
            left = Expr::Binary {
                left: Box::new(left),
                op: op.to_string(),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_mul()?;
        loop {
            let op = if self.eat(TokenKind::Plus) {
                "+"
            } else if self.eat(TokenKind::Minus) {
                "-"
            } else {
                break;
            };
            let right = self.parse_mul()?;
            left = Expr::Binary {
                left: Box::new(left),
                op: op.to_string(),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_cast()?;
        loop {
            let op = if self.eat(TokenKind::Star) {
                "*"
            } else if self.eat(TokenKind::Slash) {
                "/"
            } else if self.eat(TokenKind::Percent) {
                "%"
            } else {
                break;
            };
            let right = self.parse_cast()?;
            left = Expr::Binary {
                left: Box::new(left),
                op: op.to_string(),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_cast(&mut self) -> Result<Expr, ()> {
        let mut expr = self.parse_unary()?;
        while self.eat_kw(Keyword::As) {
            let ty = self.parse_base_type()?;
            expr = Expr::Cast {
                expr: Box::new(expr),
                ty,
            };
        }
        Ok(expr)
    }

    fn parse_unary(&mut self) -> Result<Expr, ()> {
        while matches!(self.peek().kind, TokenKind::LineComment(_)) {
            self.advance();
        }
        if self.eat(TokenKind::Minus) {
            return Ok(Expr::Unary {
                op: "-".to_string(),
                expr: Box::new(self.parse_unary()?),
            });
        }
        if self.eat_kw(Keyword::Not) {
            return Ok(Expr::Unary {
                op: "not".to_string(),
                expr: Box::new(self.parse_unary()?),
            });
        }
        if self.eat(TokenKind::Tilde) {
            return Ok(Expr::Unary {
                op: "~".to_string(),
                expr: Box::new(self.parse_unary()?),
            });
        }
        if self.eat(TokenKind::Star) {
            return Ok(Expr::Unary {
                op: "*".to_string(),
                expr: Box::new(self.parse_unary()?),
            });
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr, ()> {
        let mut expr = self.parse_primary()?;

        loop {
            if self.eat(TokenKind::Question) {
                expr = Expr::Try(Box::new(expr));
            } else if self.eat(TokenKind::Dot) {
                let name = if let TokenKind::IntLit(n) = self.peek().kind.clone() {
                    self.advance();
                    n
                } else {
                    self.expect_ident()?
                };
                expr = Expr::Field {
                    obj: Box::new(expr),
                    name,
                };
            } else if self.eat(TokenKind::LBracket) {
                let index = self.parse_expr()?;
                self.expect(TokenKind::RBracket)?;
                expr = Expr::Index {
                    obj: Box::new(expr),
                    index: Box::new(index),
                };
            } else if self.check(TokenKind::Lt) {
                if let Some(args) = self.try_parse_expr_type_args() {
                    if self.eat(TokenKind::LParen) {
                        let call_args = self.parse_call_args()?;
                        self.expect(TokenKind::RParen)?;
                        expr = Expr::Call {
                            callee: Box::new(expr),
                            type_args: args,
                            args: call_args,
                        };
                    } else if let Expr::Ident(name) = expr {
                        expr = Expr::GenericRef { obj: None, name, args };
                    } else if let Expr::Field { obj, name } = expr {
                        expr = Expr::GenericRef { obj: Some(obj), name, args };
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            } else if self.eat(TokenKind::LParen) {
                let args = self.parse_call_args()?;
                self.expect(TokenKind::RParen)?;
                expr = Expr::Call {
                    callee: Box::new(expr),
                    type_args: Vec::new(),
                    args,
                };
            } else {
                break;
            }
        }

        Ok(expr)
    }

    fn try_parse_expr_type_args(&mut self) -> Option<Vec<TypeArg>> {
        let saved_pos = self.pos;
        let saved_gt = self.pending_gt;
        let saved_diags = self.diagnostics.len();
        if let Ok(args) = self.parse_type_args()
            && !self.pending_gt
                && matches!(
                    self.peek().kind,
                    TokenKind::LParen | TokenKind::Dot | TokenKind::LBrace
                )
            {
                return Some(args);
            }
        self.pos = saved_pos;
        self.pending_gt = saved_gt;
        self.diagnostics.truncate(saved_diags);
        None
    }

    fn parse_call_args(&mut self) -> Result<Vec<CallArg>, ()> {
        let prev_struct = self.allow_struct_lit;
        self.allow_struct_lit = true;
        let res = self.parse_call_args_inner();
        self.allow_struct_lit = prev_struct;
        res
    }

    fn parse_call_args_inner(&mut self) -> Result<Vec<CallArg>, ()> {
        let mut args = Vec::new();
        while !self.check(TokenKind::RParen) && !self.is_eof() {
            let intent = if self.eat_kw(Keyword::Mut) {
                Intent::Mut
            } else if self.eat_kw(Keyword::Move) {
                Intent::Move
            } else {
                Intent::Borrow
            };

            let label = if intent == Intent::Borrow
                && matches!(self.peek().kind, TokenKind::Ident(_))
                && self.peek_nth(1).kind == TokenKind::Colon
            {
                let lbl = self.expect_ident()?;
                self.advance();
                Some(lbl)
            } else {
                None
            };

            let value = self.parse_expr()?;
            args.push(CallArg {
                label,
                intent,
                value,
            });
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        Ok(args)
    }

    fn parse_primary(&mut self) -> Result<Expr, ()> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::IntLit(n) => {
                self.advance();
                Ok(Expr::Int(n))
            }
            TokenKind::FloatLit(f) => {
                self.advance();
                Ok(Expr::Float(f))
            }
            TokenKind::StringLit(s) => {
                self.advance();
                Ok(Expr::String(s))
            }
            TokenKind::FStringLit(raw) => {
                let span = tok.span;
                self.advance();
                self.parse_f_string_parts(&raw, span)
            }
            TokenKind::CharLit(c) => {
                self.advance();
                Ok(Expr::Char(c))
            }
            TokenKind::Kw(Keyword::True) => {
                self.advance();
                Ok(Expr::Bool(true))
            }
            TokenKind::Kw(Keyword::False) => {
                self.advance();
                Ok(Expr::Bool(false))
            }
            TokenKind::Kw(Keyword::SelfVal) => {
                self.advance();
                Ok(Expr::SelfVal)
            }
            TokenKind::Kw(Keyword::SelfType) => {
                self.advance();
                Ok(Expr::SelfType)
            }
            TokenKind::Kw(Keyword::Match) => {
                self.advance();
                let scrutinee = self.parse_expr_no_struct()?;
                let arms = self.parse_match_arms()?;
                Ok(Expr::Match {
                    scrutinee: Box::new(scrutinee),
                    arms,
                })
            }
            TokenKind::Kw(Keyword::If) => self.parse_if_expr(),
            TokenKind::LBrace => Ok(Expr::Block(self.parse_block()?)),
            TokenKind::Pipe => self.parse_closure(),
            TokenKind::LParen => {
                self.advance();
                if self.eat(TokenKind::RParen) {
                    return Ok(Expr::Tuple(Vec::new()));
                }
                let prev_struct = self.allow_struct_lit;
                self.allow_struct_lit = true;
                let first = self.parse_tuple_elem()?;
                let res = if self.eat(TokenKind::Comma) {
                    let mut items = vec![first];
                    while !self.check(TokenKind::RParen) && !self.is_eof() {
                        items.push(self.parse_tuple_elem()?);
                        if !self.eat(TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(TokenKind::RParen)?;
                    Ok(Expr::Tuple(items))
                } else {
                    self.expect(TokenKind::RParen)?;
                    Ok(first)
                };
                self.allow_struct_lit = prev_struct;
                res
            }
            TokenKind::LBracket => {
                self.advance();
                let prev_struct = self.allow_struct_lit;
                self.allow_struct_lit = true;
                let mut items = Vec::new();
                while !self.check(TokenKind::RBracket) && !self.is_eof() {
                    items.push(self.parse_expr()?);
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RBracket)?;
                self.allow_struct_lit = prev_struct;
                Ok(Expr::Array(items))
            }
            TokenKind::Ident(name) => {
                self.advance();
                let mut args = Vec::new();
                if self.check(TokenKind::Lt)
                    && let Some(parsed_args) = self.try_parse_expr_type_args() {
                        args = parsed_args;
                    }
                if self.allow_struct_lit && self.check(TokenKind::LBrace) {
                    self.advance();
                    self.skip_sep();
                    let mut fields = Vec::new();
                    while !self.check(TokenKind::RBrace) && !self.is_eof() {
                        let fname = self.expect_ident()?;
                        self.expect(TokenKind::Colon)?;
                        let fval = self.parse_expr()?;
                        fields.push((fname, fval));
                        self.eat(TokenKind::Comma);
                        self.skip_sep();
                    }
                    self.expect(TokenKind::RBrace)?;
                    Ok(Expr::StructLit { name, args, fields })
                } else if !args.is_empty() {
                    Ok(Expr::GenericRef { obj: None, name, args })
                } else {
                    Ok(Expr::Ident(name))
                }
            }
            _ => {
                self.error_here(codes::UNEXPECTED_TOKEN, format!("unexpected token {:?}", tok.kind));
                Err(())
            }
        }
    }

    fn parse_tuple_elem(&mut self) -> Result<Expr, ()> {
        if self.eat_kw(Keyword::Mut) {
            Ok(Expr::Unary {
                op: "mut".to_string(),
                expr: Box::new(self.parse_expr()?),
            })
        } else if self.eat_kw(Keyword::Move) {
            Ok(Expr::Unary {
                op: "move".to_string(),
                expr: Box::new(self.parse_expr()?),
            })
        } else {
            self.parse_expr()
        }
    }

    fn parse_closure(&mut self) -> Result<Expr, ()> {
        let mut params = Vec::new();
        if self.eat(TokenKind::Pipe)
            && !self.eat(TokenKind::Pipe) {
                while !self.check(TokenKind::Pipe) && !self.is_eof() {
                    let span = self.peek().span;
                    let intent = if self.eat_kw(Keyword::Mut) {
                        Intent::Mut
                    } else if self.eat_kw(Keyword::Move) {
                        Intent::Move
                    } else {
                        Intent::Borrow
                    };
                    let name = self.expect_ident()?;
                    let ty = if self.eat(TokenKind::Colon) {
                        Some(self.parse_type()?)
                    } else {
                        None
                    };
                    params.push(Param {
                        intent,
                        name,
                        ty,
                        span,
                    });
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::Pipe)?;
            }

        let ret = if self.eat(TokenKind::Arrow) {
            Some(self.parse_type()?)
        } else {
            None
        };

        let body = if self.check(TokenKind::LBrace) {
            self.parse_block()?
        } else {
            let span = self.peek().span;
            let expr = self.parse_expr()?;
            Block {
                stmts: vec![Stmt::Return(Some(expr), span)],
                span,
            }
        };

        Ok(Expr::Closure { params, ret, body })
    }

    fn parse_if_expr(&mut self) -> Result<Expr, ()> {
        self.expect_kw(Keyword::If)?;
        let cond = self.parse_expr_no_struct()?;
        let then_block = self.parse_block()?;
        let else_expr = if self.eat_kw(Keyword::Else) {
            if self.check_kw(Keyword::If) {
                Some(Box::new(self.parse_if_expr()?))
            } else {
                Some(Box::new(Expr::Block(self.parse_block()?)))
            }
        } else {
            None
        };
        Ok(Expr::If {
            cond: Box::new(cond),
            then_block,
            else_expr,
        })
    }

    fn parse_f_string_parts(&mut self, raw: &str, span: zev_diag::Span) -> Result<Expr, ()> {
        let mut parts = Vec::new();
        let mut lit = String::new();
        let chars: Vec<char> = raw.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '{' {
                if i + 1 < chars.len() && chars[i + 1] == '{' {
                    lit.push('{');
                    i += 2;
                    continue;
                }
                if !lit.is_empty() {
                    parts.push(crate::ast::FStringPart::Literal(std::mem::take(&mut lit)));
                }
                i += 1;
                let mut depth = 1usize;
                let mut in_str = false;
                let mut in_char = false;
                let mut expr_src = String::new();
                while i < chars.len() && depth > 0 {
                    let ec = chars[i];
                    if in_str {
                        expr_src.push(ec);
                        if ec == '\\' && i + 1 < chars.len() {
                            i += 1;
                            expr_src.push(chars[i]);
                        } else if ec == '"' {
                            in_str = false;
                        }
                    } else if in_char {
                        expr_src.push(ec);
                        if ec == '\\' && i + 1 < chars.len() {
                            i += 1;
                            expr_src.push(chars[i]);
                        } else if ec == '\'' {
                            in_char = false;
                        }
                    } else if ec == '"' {
                        in_str = true;
                        expr_src.push(ec);
                    } else if ec == '\'' {
                        in_char = true;
                        expr_src.push(ec);
                    } else if ec == '{' {
                        depth += 1;
                        expr_src.push(ec);
                    } else if ec == '}' {
                        depth -= 1;
                        if depth > 0 {
                            expr_src.push(ec);
                        }
                    } else {
                        expr_src.push(ec);
                    }
                    i += 1;
                }
                if depth > 0 || expr_src.trim().is_empty() {
                    self.diagnostics.push(zev_diag::Diagnostic::from_code(
                        codes::UNEXPECTED_TOKEN,
                        self.file,
                        span,
                        "invalid interpolation expression inside f-string",
                    ));
                    return Err(());
                }
                let sub_lex = crate::lexer::Lexer::new(self.file, &expr_src);
                let (sub_toks, sub_lex_diags) = sub_lex.tokenize();
                if !sub_lex_diags.is_empty() {
                    self.diagnostics.extend(sub_lex_diags);
                    return Err(());
                }
                let mut sub_parser = super::Parser::new(self.file, &sub_toks);
                let sub_expr = sub_parser.parse_expr()?;
                sub_parser.skip_sep();
                if !sub_parser.is_eof() {
                    self.diagnostics.push(zev_diag::Diagnostic::from_code(
                        codes::UNEXPECTED_TOKEN,
                        self.file,
                        span,
                        "unexpected trailing tokens inside f-string interpolation",
                    ));
                    return Err(());
                }
                if !sub_parser.diagnostics.is_empty() {
                    self.diagnostics.extend(sub_parser.diagnostics);
                    return Err(());
                }
                parts.push(crate::ast::FStringPart::Expr(sub_expr));
                continue;
            }
            if c == '}' && i + 1 < chars.len() && chars[i + 1] == '}' {
                lit.push('}');
                i += 2;
                continue;
            }
            lit.push(c);
            i += 1;
        }
        if !lit.is_empty() {
            parts.push(crate::ast::FStringPart::Literal(lit));
        }
        Ok(Expr::FString(parts))
    }
}
