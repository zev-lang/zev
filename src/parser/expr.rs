use crate::ast::*;
use crate::lexer::TokenKind;

use super::Parser;

impl Parser {
    pub(super) fn parse_expr(&mut self, min_prec: u8) -> Result<Expr, ()> {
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
            TokenKind::Tilde => {
                // Bitwise NOT `~x` desugars cleanly to `x ^ -1`.
                let op_tok = self.advance();
                let expr = self.parse_unary()?;
                let span = op_tok.span.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Binary {
                        op: BinaryOp::BitXor,
                        lhs: Box::new(expr),
                        rhs: Box::new(Expr {
                            kind: ExprKind::Int(-1),
                            span: op_tok.span,
                        }),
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
                if matches!(self.peek_kind(), TokenKind::LParen) {
                    // UFCS method-call syntax: `recv.foo(a, b)` -> `foo(recv, a, b)`.
                    self.advance(); // '('
                    let mut args = vec![expr];
                    while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
                        args.push(self.parse_expr(0)?);
                        if matches!(self.peek_kind(), TokenKind::Comma) {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                    let close = self.expect(&TokenKind::RParen, "')'")?;
                    let span = args[0].span.merge(close.span);
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: field,
                            type_args: Vec::new(),
                            args,
                        },
                        span,
                    };
                } else {
                    let span = expr.span.merge(fspan);
                    expr = Expr {
                        kind: ExprKind::Field {
                            base: Box::new(expr),
                            field,
                        },
                        span,
                    };
                }
            } else if matches!(self.peek_kind(), TokenKind::LBracket) {
                // Index syntax: `expr[idx]` -> `vec_get(ref expr, idx)` (borrows if `expr` is an Ident).
                self.advance(); // '['
                let idx = self.parse_expr(0)?;
                let close = self.expect(&TokenKind::RBracket, "']'")?;
                let span = expr.span.merge(close.span);
                let vec_arg = match expr.kind {
                    ExprKind::Ident(name) => Expr {
                        kind: ExprKind::Borrow {
                            mutable: false,
                            name,
                        },
                        span: expr.span,
                    },
                    _ => expr,
                };
                expr = Expr {
                    kind: ExprKind::Call {
                        callee: "vec_get".to_string(),
                        type_args: Vec::new(),
                        args: vec![vec_arg, idx],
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

    pub(super) fn looks_like_generic_args(&self, allow_dot: bool) -> bool {
        if self.peek_kind() != &TokenKind::LBracket {
            return false;
        }
        let mut depth = 0usize;
        let mut offset = 0usize;
        while let Some(tok) = self.peek_at(offset) {
            match tok {
                TokenKind::LBracket => depth += 1,
                TokenKind::RBracket => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return match self.peek_at(offset + 1) {
                            Some(TokenKind::LParen) => true,
                            Some(TokenKind::Dot) => allow_dot,
                            Some(TokenKind::LBrace) => {
                                matches!(self.peek_at(offset + 2), Some(TokenKind::RBrace))
                                    || (matches!(
                                        self.peek_at(offset + 2),
                                        Some(TokenKind::Ident(_))
                                    ) && self.peek_at(offset + 3) == Some(&TokenKind::Colon))
                            }
                            _ => false,
                        };
                    }
                }
                TokenKind::Ident(_) | TokenKind::Comma | TokenKind::Ref | TokenKind::Mut => {}
                TokenKind::Eof => return false,
                _ => return false,
            }
            offset += 1;
        }
        false
    }

    fn default_expr_for_type(ty: &Type, span: crate::Span) -> Option<Expr> {
        let kind = match ty {
            Type::Str => ExprKind::Str(String::new()),
            Type::Bool => ExprKind::Bool(false),
            Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::Isize
            | Type::Usize => ExprKind::Int(0),
            Type::F32 | Type::F64 => ExprKind::FloatBits(0.0f64.to_bits()),
            _ => return None,
        };
        Some(Expr { kind, span })
    }

    pub(super) fn looks_like_struct_init(&self) -> bool {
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
            TokenKind::StrInterp(raw_parts) => {
                let mut parts = Vec::with_capacity(raw_parts.len());
                for p in raw_parts {
                    match p {
                        crate::lexer::StrPartTok::Lit(s) => parts.push(StrPart::Lit(s)),
                        crate::lexer::StrPartTok::Ident(name) => {
                            parts.push(StrPart::Expr(Expr {
                                kind: ExprKind::Ident(name),
                                span: tok.span,
                            }));
                        }
                        crate::lexer::StrPartTok::ExprSrc(src) => {
                            let mut sub_toks = match crate::lexer::lex(&src) {
                                Ok(t) => t,
                                Err(mut ds) => {
                                    for d in &mut ds {
                                        d.span = tok.span;
                                    }
                                    self.diags.extend(ds);
                                    return Err(());
                                }
                            };
                            for st in &mut sub_toks {
                                st.span = tok.span;
                            }
                            let mut sub_parser = Parser {
                                tokens: sub_toks,
                                pos: 0,
                                diags: Vec::new(),
                            };
                            let e = match sub_parser.parse_expr(0) {
                                Ok(expr) => expr,
                                Err(()) => {
                                    for mut d in sub_parser.diags {
                                        d.span = tok.span;
                                        self.diags.push(d);
                                    }
                                    return Err(());
                                }
                            };
                            parts.push(StrPart::Expr(e));
                        }
                    }
                }
                Ok(Expr {
                    kind: ExprKind::StrInterp(parts),
                    span: tok.span,
                })
            }
            TokenKind::If => self.parse_if_expr(tok.span),
            TokenKind::Pipe => self.parse_closure_expr(tok.span, false),
            TokenKind::OrOr => self.parse_closure_expr(tok.span, true),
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
                // Only treat `name[T].member` as generic args when `name` is a type name (starts uppercase);
                // otherwise `xs[i].method()` / `xs[i].field` is index postfix access.
                let is_type_name = name.starts_with(|c: char| c.is_ascii_uppercase());
                if self.looks_like_generic_args(is_type_name) {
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
                        // Collection constructor sugar: `Vec[T].new(r)` / `Vec[T].with_cap(r, cap)`
                        // Generic enum variant init: `Maybe[i64].Just(42)` or `Maybe[i64].Nothing`
                        self.advance(); // '.'
                        let (variant, mut end) = self.expect_ident("variant name")?;
                        if name == "Vec"
                            && matches!(variant.as_str(), "new" | "with_cap" | "filled" | "from")
                        {
                            self.expect(&TokenKind::LParen, "'('")?;
                            if variant == "from" {
                                let region_arg = self.parse_expr(0)?;
                                self.expect(&TokenKind::Comma, "','")?;
                                self.expect(&TokenKind::LBracket, "'['")?;
                                let mut args = vec![region_arg];
                                while !matches!(
                                    self.peek_kind(),
                                    TokenKind::RBracket | TokenKind::Eof
                                ) {
                                    args.push(self.parse_expr(0)?);
                                    if matches!(self.peek_kind(), TokenKind::Comma) {
                                        self.advance();
                                    } else {
                                        break;
                                    }
                                }
                                self.expect(&TokenKind::RBracket, "']'")?;
                                if matches!(self.peek_kind(), TokenKind::Comma) {
                                    self.advance();
                                }
                                let close = self.expect(&TokenKind::RParen, "')'")?;
                                return Ok(Expr {
                                    kind: ExprKind::Call {
                                        callee: "vec_from".to_string(),
                                        type_args,
                                        args,
                                    },
                                    span: tok.span.merge(close.span),
                                });
                            }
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
                            if variant == "new" && args.len() == 1 {
                                args.push(Expr {
                                    kind: ExprKind::Int(16),
                                    span: close.span,
                                });
                            }
                            let callee = if variant == "filled" {
                                "vec_filled"
                            } else {
                                "vec_new"
                            };
                            return Ok(Expr {
                                kind: ExprKind::Call {
                                    callee: callee.to_string(),
                                    type_args,
                                    args,
                                },
                                span: tok.span.merge(close.span),
                            });
                        }
                        if name == "Map" && variant == "with_cap" && type_args.len() == 2 {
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
                            let span = tok.span.merge(close.span);
                            let (k_def, v_def) = if args.len() == 4 {
                                (Some(args[2].clone()), Some(args[3].clone()))
                            } else if args.len() == 2 {
                                (
                                    Self::default_expr_for_type(&type_args[0], span),
                                    Self::default_expr_for_type(&type_args[1], span),
                                )
                            } else {
                                (None, None)
                            };
                            if let (Some(kd), Some(vd)) = (k_def, v_def) {
                                let r = args[0].clone();
                                let cap = args[1].clone();
                                let keys = Expr {
                                    kind: ExprKind::Call {
                                        callee: "vec_filled".to_string(),
                                        type_args: vec![type_args[0].clone()],
                                        args: vec![r.clone(), cap.clone(), kd],
                                    },
                                    span,
                                };
                                let vals = Expr {
                                    kind: ExprKind::Call {
                                        callee: "vec_filled".to_string(),
                                        type_args: vec![type_args[1].clone()],
                                        args: vec![r.clone(), cap.clone(), vd],
                                    },
                                    span,
                                };
                                let states = Expr {
                                    kind: ExprKind::Call {
                                        callee: "vec_filled".to_string(),
                                        type_args: vec![Type::I64],
                                        args: vec![
                                            r,
                                            cap,
                                            Expr {
                                                kind: ExprKind::Int(0),
                                                span,
                                            },
                                        ],
                                    },
                                    span,
                                };
                                return Ok(Expr {
                                    kind: ExprKind::StructInit {
                                        name,
                                        type_args,
                                        fields: vec![
                                            ("keys".to_string(), keys),
                                            ("vals".to_string(), vals),
                                            ("states".to_string(), states),
                                        ],
                                    },
                                    span,
                                });
                            }
                            self.error(
                                "Z0105",
                                "Map.with_cap(r, cap) requires primitive/str key and value types; pass explicit defaults Map[K, V].with_cap(r, cap, empty_k, empty_v)",
                                span,
                            );
                            return Err(());
                        }
                        if name == "Set" && variant == "with_cap" && type_args.len() == 1 {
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
                            let span = tok.span.merge(close.span);
                            let k_def = if args.len() == 3 {
                                Some(args[2].clone())
                            } else if args.len() == 2 {
                                Self::default_expr_for_type(&type_args[0], span)
                            } else {
                                None
                            };
                            if let Some(kd) = k_def {
                                let r = args[0].clone();
                                let cap = args[1].clone();
                                let keys = Expr {
                                    kind: ExprKind::Call {
                                        callee: "vec_filled".to_string(),
                                        type_args: vec![type_args[0].clone()],
                                        args: vec![r.clone(), cap.clone(), kd],
                                    },
                                    span,
                                };
                                let states = Expr {
                                    kind: ExprKind::Call {
                                        callee: "vec_filled".to_string(),
                                        type_args: vec![Type::I64],
                                        args: vec![
                                            r,
                                            cap,
                                            Expr {
                                                kind: ExprKind::Int(0),
                                                span,
                                            },
                                        ],
                                    },
                                    span,
                                };
                                return Ok(Expr {
                                    kind: ExprKind::StructInit {
                                        name,
                                        type_args,
                                        fields: vec![
                                            ("keys".to_string(), keys),
                                            ("states".to_string(), states),
                                        ],
                                    },
                                    span,
                                });
                            }
                            self.error(
                                "Z0105",
                                "Set.with_cap(r, cap) requires a primitive/str element type; pass an explicit default Set[T].with_cap(r, cap, empty_t)",
                                span,
                            );
                            return Err(());
                        }
                        // User-defined associated function: `Point.new(3, 4)` (lowercase member name + '(')
                        if variant
                            .chars()
                            .next()
                            .map(|c| c.is_ascii_lowercase() || c == '_')
                            .unwrap_or(false)
                            && matches!(self.peek_kind(), TokenKind::LParen)
                        {
                            self.advance(); // '('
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
                            let mangled_args: Vec<String> = type_args
                                .iter()
                                .map(|t| t.name().replace(' ', "_"))
                                .collect();
                            let full_name = if mangled_args.is_empty() {
                                format!("{}__{}", name, variant)
                            } else {
                                format!("{}__{}__{}", name, mangled_args.join("_"), variant)
                            };
                            return Ok(Expr {
                                kind: ExprKind::Call {
                                    callee: full_name,
                                    type_args: Vec::new(),
                                    args,
                                },
                                span: tok.span.merge(close.span),
                            });
                        }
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
                    // Collection constructor sugar: `StrBuf.new(r)` / `StrBuf.with_cap(r, cap)`
                    // Enum variant construction: `Shape.Circle(10)` or `Color.Red`
                    self.advance(); // '.'
                    let (variant, mut end) = self.expect_ident("variant name")?;
                    if name == "StrBuf" && matches!(variant.as_str(), "new" | "with_cap") {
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
                        if variant == "new" && args.len() == 1 {
                            args.push(Expr {
                                kind: ExprKind::Int(64),
                                span: close.span,
                            });
                        }
                        return Ok(Expr {
                            kind: ExprKind::Call {
                                callee: "sbuf_new".to_string(),
                                type_args: Vec::new(),
                                args,
                            },
                            span: tok.span.merge(close.span),
                        });
                    }
                    // User-defined associated function: `Point.new(3, 4)` (lowercase member name + '(')
                    if variant
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_lowercase() || c == '_')
                        .unwrap_or(false)
                        && matches!(self.peek_kind(), TokenKind::LParen)
                    {
                        self.advance(); // '('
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
                        return Ok(Expr {
                            kind: ExprKind::Call {
                                callee: format!("{}__{}", name, variant),
                                type_args: Vec::new(),
                                args,
                            },
                            span: tok.span.merge(close.span),
                        });
                    }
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

    fn parse_if_expr(&mut self, if_span: crate::diag::Span) -> Result<Expr, ()> {
        let cond = self.parse_expr(0)?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let then_expr = self.parse_expr(0)?;
        self.expect(&TokenKind::RBrace, "'}'")?;
        self.expect(&TokenKind::Else, "'else' in if expression")?;
        let else_expr = if matches!(self.peek_kind(), TokenKind::If) {
            let else_if_tok = self.advance();
            self.parse_if_expr(else_if_tok.span)?
        } else {
            self.expect(&TokenKind::LBrace, "'{'")?;
            let e = self.parse_expr(0)?;
            self.expect(&TokenKind::RBrace, "'}'")?;
            e
        };
        let end_span = else_expr.span;
        Ok(Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
            span: if_span.merge(end_span),
        })
    }

    fn parse_closure_expr(
        &mut self,
        start_span: crate::diag::Span,
        empty: bool,
    ) -> Result<Expr, ()> {
        let mut params = Vec::new();
        if !empty {
            while !matches!(self.peek_kind(), TokenKind::Pipe | TokenKind::Eof) {
                let (pname, pspan) = self.expect_ident("closure parameter name")?;
                self.expect(&TokenKind::Colon, "':' in closure parameter")?;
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
            self.expect(&TokenKind::Pipe, "'|'")?;
        }
        let ret_ty = if matches!(self.peek_kind(), TokenKind::Arrow) {
            self.advance();
            Some(self.parse_type()?)
        } else {
            None
        };
        let (body, end_span) = if matches!(self.peek_kind(), TokenKind::LBrace) {
            let b = self.parse_block()?;
            let e = b.span;
            (b, e)
        } else {
            let expr = self.parse_expr(0)?;
            let e = expr.span;
            let b = Block {
                stmts: vec![Stmt::Return {
                    value: Some(expr),
                    span: e,
                }],
                span: e,
            };
            (b, e)
        };
        Ok(Expr {
            kind: ExprKind::Closure {
                params,
                ret_ty,
                body,
            },
            span: start_span.merge(end_span),
        })
    }
}
