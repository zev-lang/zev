use crate::ast::{GenericParam, TypeArg, TypeExpr};
use crate::parser::Parser;
use crate::token::{Keyword, TokenKind};

impl<'a> Parser<'a> {
    pub(super) fn parse_generic_params(&mut self) -> Result<Vec<GenericParam>, ()> {
        let mut params = Vec::new();
        if !self.eat(TokenKind::Lt) {
            return Ok(params);
        }
        while !self.check_gt() && !self.is_eof() {
            if self.eat_kw(Keyword::Region) {
                params.push(GenericParam::Region(self.expect_ident()?));
            } else {
                let name = self.expect_ident()?;
                if self.eat(TokenKind::Colon) {
                    let mut bounds = vec![self.expect_ident()?];
                    while self.eat(TokenKind::Plus) {
                        bounds.push(self.expect_ident()?);
                    }
                    params.push(GenericParam::Bounded { name, bounds });
                } else {
                    params.push(GenericParam::Type(name));
                }
            }
            if self.pending_gt || !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect_gt()?;
        Ok(params)
    }

    pub(super) fn parse_type(&mut self) -> Result<TypeExpr, ()> {
        let base = self.parse_base_type()?;
        if self.eat(TokenKind::Bang) {
            let err = self.parse_type()?;
            Ok(TypeExpr::ErrorUnion {
                ok: Box::new(base),
                err: Box::new(err),
            })
        } else {
            Ok(base)
        }
    }

    pub(super) fn parse_base_type(&mut self) -> Result<TypeExpr, ()> {
        if self.eat(TokenKind::Bang) {
            return Ok(TypeExpr::Never);
        }
        if self.eat_kw(Keyword::Fn) {
            self.expect(TokenKind::LParen)?;
            let mut params = Vec::new();
            while !self.check(TokenKind::RParen) && !self.is_eof() {
                params.push(self.parse_type()?);
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen)?;
            let ret = if self.eat(TokenKind::Arrow) {
                self.parse_type()?
            } else {
                TypeExpr::Unit
            };
            return Ok(TypeExpr::Fn {
                params,
                ret: Box::new(ret),
            });
        }
        if self.eat_kw(Keyword::SelfType) {
            return Ok(TypeExpr::SelfType);
        }
        if self.eat_kw(Keyword::View) {
            let region = if self.eat(TokenKind::Lt) {
                let r = self.expect_ident()?;
                self.expect(TokenKind::Gt)?;
                Some(r)
            } else {
                None
            };
            let inner = self.parse_base_type()?;
            return Ok(TypeExpr::View {
                region,
                inner: Box::new(inner),
            });
        }
        if self.eat(TokenKind::Star) {
            let is_mut = self.eat_kw(Keyword::Mut);
            let inner = self.parse_base_type()?;
            return Ok(TypeExpr::RawPtr {
                is_mut,
                inner: Box::new(inner),
            });
        }
        if self.eat(TokenKind::LParen) {
            if self.eat(TokenKind::RParen) {
                return Ok(TypeExpr::Unit);
            }
            let first = self.parse_type()?;
            if self.eat(TokenKind::Comma) {
                let mut items = vec![first];
                while !self.check(TokenKind::RParen) && !self.is_eof() {
                    items.push(self.parse_type()?);
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RParen)?;
                return Ok(TypeExpr::Tuple(items));
            }
            self.expect(TokenKind::RParen)?;
            return Ok(first);
        }
        if self.eat(TokenKind::LBracket) {
            let elem = self.parse_type()?;
            self.expect(TokenKind::Semi)?;
            let len = self.parse_expr()?;
            self.expect(TokenKind::RBracket)?;
            return Ok(TypeExpr::Array {
                elem: Box::new(elem),
                len: Box::new(len),
            });
        }

        let name = self.expect_ident()?;
        let args = if self.check(TokenKind::Lt) {
            self.parse_type_args()?
        } else {
            Vec::new()
        };
        Ok(TypeExpr::Named { name, args })
    }

    pub(super) fn parse_type_args(&mut self) -> Result<Vec<TypeArg>, ()> {
        self.expect(TokenKind::Lt)?;
        let mut args = Vec::new();
        while !self.check_gt() && !self.is_eof() {
            if let TokenKind::IntLit(n) = &self.peek().kind {
                args.push(TypeArg::Int(n.clone()));
                self.advance();
            } else {
                args.push(TypeArg::Type(self.parse_type()?));
            }
            if self.pending_gt || !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect_gt()?;
        Ok(args)
    }
}
