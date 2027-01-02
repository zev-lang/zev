use crate::ast::*;
use crate::diag::Span;
use crate::lexer::TokenKind;

use super::Parser;

impl Parser {
    pub(super) fn parse_pub(&mut self) -> (bool, Option<Span>) {
        if matches!(self.peek_kind(), TokenKind::Pub) {
            let tok = self.advance();
            (true, Some(tok.span))
        } else {
            (false, None)
        }
    }

    pub(super) fn parse_const(&mut self) -> Result<ConstDecl, ()> {
        let (is_pub, pub_span) = self.parse_pub();
        let kw = self.expect(&TokenKind::Const, "'const'")?;
        let start_span = pub_span.unwrap_or(kw.span);
        let (name, _) = self.expect_ident("constant name")?;
        self.expect(&TokenKind::Colon, "':'")?;
        let ty = self.parse_type()?;
        self.expect(&TokenKind::Eq, "'='")?;
        let value = self.parse_expr(0)?;
        let end_span = value.span;
        Ok(ConstDecl {
            is_pub,
            name,
            ty,
            value,
            span: start_span.merge(end_span),
            file: None,
        })
    }

    pub(super) fn parse_trait(&mut self) -> Result<TraitDecl, ()> {
        let (is_pub, pub_span) = self.parse_pub();
        let kw = self.expect(&TokenKind::Trait, "'trait'")?;
        let start_span = pub_span.unwrap_or(kw.span);
        let (name, _) = self.expect_ident("trait name")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut methods = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            let fn_tok = self.expect(&TokenKind::Fn, "'fn'")?;
            let (mname, mspan) = self.expect_ident("method name")?;
            self.expect(&TokenKind::LParen, "'('")?;
            let mut params = Vec::new();
            while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
                let pty = if matches!(self.peek_kind(), TokenKind::Ref)
                    && matches!(self.peek_at(1), Some(TokenKind::Ident(n)) if n == "self")
                {
                    self.advance();
                    self.advance();
                    Type::Ref(Box::new(Type::Struct("Self".to_string())))
                } else if matches!(self.peek_kind(), TokenKind::Mut)
                    && matches!(self.peek_at(1), Some(TokenKind::Ident(n)) if n == "self")
                {
                    self.advance();
                    self.advance();
                    Type::Mut(Box::new(Type::Struct("Self".to_string())))
                } else if matches!(self.peek_kind(), TokenKind::Ident(n) if n == "self")
                    && matches!(self.peek_at(1), Some(TokenKind::Comma | TokenKind::RParen))
                {
                    self.advance();
                    Type::Struct("Self".to_string())
                } else {
                    let _ = self.expect_ident("parameter name")?;
                    self.expect(&TokenKind::Colon, "':'")?;
                    self.parse_type()?
                };
                params.push(pty);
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
            if matches!(self.peek_kind(), TokenKind::Semicolon) {
                self.advance();
            }
            methods.push(TraitMethodSig {
                name: mname,
                params,
                ret_ty,
                span: fn_tok.span.merge(mspan),
            });
        }
        let close = self.expect(&TokenKind::RBrace, "'}'")?;
        Ok(TraitDecl {
            is_pub,
            name,
            methods,
            span: start_span.merge(close.span),
            file: None,
        })
    }

    pub(super) fn parse_impl(&mut self) -> Result<(Option<TraitImpl>, Vec<FuncDecl>), ()> {
        let kw = self.expect(&TokenKind::Impl, "'impl'")?;
        let mut impl_type_params = Vec::new();
        let mut impl_type_bounds = Vec::new();
        if matches!(self.peek_kind(), TokenKind::LBracket) {
            self.advance();
            while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof) {
                let (tp, _) = self.expect_ident("type parameter")?;
                if matches!(self.peek_kind(), TokenKind::Colon) {
                    self.advance();
                    loop {
                        let (tb, _) = self.expect_ident("trait bound name")?;
                        impl_type_bounds.push((tp.clone(), tb));
                        if !matches!(self.peek_kind(), TokenKind::Plus) {
                            break;
                        }
                        self.advance();
                    }
                }
                impl_type_params.push(tp);
                if matches!(self.peek_kind(), TokenKind::Comma) {
                    self.advance();
                } else {
                    break;
                }
            }
            self.expect(&TokenKind::RBracket, "']'")?;
        }
        let (first, first_span) = self.expect_ident("type or trait name")?;
        let (trait_impl, type_name) = if matches!(self.peek_kind(), TokenKind::For) {
            self.advance();
            let (ty_name, ty_span) = self.expect_ident("type name after 'for'")?;
            if matches!(self.peek_kind(), TokenKind::LBracket) {
                self.advance();
                let mut depth = 1usize;
                while depth > 0 && !matches!(self.peek_kind(), TokenKind::Eof) {
                    match self.peek_kind() {
                        TokenKind::LBracket => depth += 1,
                        TokenKind::RBracket => depth -= 1,
                        _ => {}
                    }
                    self.advance();
                }
            }
            (
                Some(TraitImpl {
                    trait_name: first,
                    type_name: ty_name.clone(),
                    span: kw.span.merge(ty_span),
                }),
                ty_name,
            )
        } else {
            let _ = first_span;
            if matches!(self.peek_kind(), TokenKind::LBracket) {
                self.advance();
                let mut depth = 1usize;
                while depth > 0 && !matches!(self.peek_kind(), TokenKind::Eof) {
                    match self.peek_kind() {
                        TokenKind::LBracket => depth += 1,
                        TokenKind::RBracket => depth -= 1,
                        _ => {}
                    }
                    self.advance();
                }
            }
            (None, first)
        };
        self.expect(&TokenKind::LBrace, "'{'")?;
        let self_ty = if !impl_type_params.is_empty() {
            Type::Struct(format!("{}__{}", type_name, impl_type_params.join("_")))
        } else {
            match type_name.as_str() {
                "i64" => Type::I64,
                "isize" => Type::Isize,
                "i32" => Type::I32,
                "i16" => Type::I16,
                "i8" => Type::I8,
                "u64" => Type::U64,
                "usize" => Type::Usize,
                "u32" => Type::U32,
                "u16" => Type::U16,
                "u8" => Type::U8,
                "f64" => Type::F64,
                "f32" => Type::F32,
                "bool" => Type::Bool,
                "str" => Type::Str,
                "StrBuf" => Type::StrBuf,
                other => Type::Struct(other.to_string()),
            }
        };
        let mut methods = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            let mut f = self.parse_func()?;
            f.name = format!("{}__{}", type_name, f.name);
            for p in &mut f.params {
                p.ty = subst_self_type(&p.ty, &self_ty);
            }
            f.ret_ty = subst_self_type(&f.ret_ty, &self_ty);
            if !impl_type_params.is_empty() {
                let mut combined_params = impl_type_params.clone();
                combined_params.extend(f.type_params);
                f.type_params = combined_params;
                let mut combined_bounds = impl_type_bounds.clone();
                combined_bounds.extend(f.type_bounds);
                f.type_bounds = combined_bounds;
            }
            methods.push(f);
        }
        self.expect(&TokenKind::RBrace, "'}'")?;
        Ok((trait_impl, methods))
    }

    pub(super) fn parse_import(&mut self) -> Result<ImportDecl, ()> {
        let kw = self.expect(&TokenKind::Import, "'import'")?;
        let mut path = Vec::new();
        let relative = if matches!(self.peek_kind(), TokenKind::Dot) {
            self.advance();
            self.expect(&TokenKind::Slash, "'/'")?;
            true
        } else if matches!(self.peek_kind(), TokenKind::DotDot) {
            while matches!(self.peek_kind(), TokenKind::DotDot) {
                self.advance();
                self.expect(&TokenKind::Slash, "'/'")?;
                path.push("..".to_string());
            }
            true
        } else {
            false
        };
        let (first, mut end) = self.expect_ident("module path")?;
        path.push(first);
        while matches!(self.peek_kind(), TokenKind::Dot | TokenKind::Slash) {
            let sep = self.advance();
            if matches!(sep.kind, TokenKind::Slash) && !relative {
                self.error(
                    "Z0101",
                    "slash-separated imports must be relative (start with './' or '../')",
                    sep.span,
                );
                return Err(());
            }
            let (seg, seg_span) = self.expect_ident("module segment")?;
            end = seg_span;
            path.push(seg);
        }
        let alias = if matches!(self.peek_kind(), TokenKind::As) {
            self.advance();
            let (a, a_span) = self.expect_ident("import alias")?;
            end = a_span;
            Some(a)
        } else {
            None
        };
        Ok(ImportDecl {
            path,
            relative,
            alias,
            span: kw.span.merge(end),
        })
    }

    pub(super) fn parse_type(&mut self) -> Result<Type, ()> {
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
            TokenKind::Fn => {
                self.advance();
                self.expect(&TokenKind::LParen, "'('")?;
                let mut params = Vec::new();
                while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
                    params.push(self.parse_type()?);
                    if matches!(self.peek_kind(), TokenKind::Comma) {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "')'")?;
                let ret = if matches!(self.peek_kind(), TokenKind::Arrow) {
                    self.advance();
                    self.parse_type()?
                } else {
                    Type::Unit
                };
                Ok(Type::Fn(params, Box::new(ret)))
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
                    "isize" => Ok(Type::Isize),
                    "i32" => Ok(Type::I32),
                    "i16" => Ok(Type::I16),
                    "i8" => Ok(Type::I8),
                    "u64" => Ok(Type::U64),
                    "usize" => Ok(Type::Usize),
                    "u32" => Ok(Type::U32),
                    "u16" => Ok(Type::U16),
                    "u8" => Ok(Type::U8),
                    "f64" => Ok(Type::F64),
                    "f32" => Ok(Type::F32),
                    "bool" => Ok(Type::Bool),
                    "str" => Ok(Type::Str),
                    "StrBuf" => Ok(Type::StrBuf),
                    "Vec" => {
                        self.expect(&TokenKind::LBracket, "'['")?;
                        let elem = self.parse_type()?;
                        self.expect(&TokenKind::RBracket, "']'")?;
                        Ok(Type::Vec(Box::new(elem)))
                    }
                    "Slice" => {
                        self.expect(&TokenKind::LBracket, "'['")?;
                        let elem = self.parse_type()?;
                        self.expect(&TokenKind::RBracket, "']'")?;
                        Ok(Type::Slice(Box::new(elem)))
                    }
                    "Option" => {
                        self.expect(&TokenKind::LBracket, "'['")?;
                        let inner = self.parse_type()?;
                        self.expect(&TokenKind::RBracket, "']'")?;
                        if !inner.is_option_result_payload() {
                            self.error(
                                "Z0103",
                                format!("Option[T] currently supports 1-word types, str, enums, and structs, found '{}'", inner.name()),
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
                        if !ok_t.is_option_result_payload() || !err_t.is_option_result_payload() {
                            self.error(
                                "Z0103",
                                format!(
                                    "Result[T, E] currently supports 1-word types, str, enums, and structs, found 'Result[{}, {}]'",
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
                            while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof)
                            {
                                type_args.push(self.parse_type()?);
                                if matches!(self.peek_kind(), TokenKind::Comma) {
                                    self.advance();
                                } else {
                                    break;
                                }
                            }
                            self.expect(&TokenKind::RBracket, "']'")?;
                            let mangled_args: Vec<String> = type_args
                                .iter()
                                .map(|t| t.name().replace(' ', "_"))
                                .collect();
                            Ok(Type::Struct(format!(
                                "{}__{}",
                                other,
                                mangled_args.join("_")
                            )))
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

    pub(super) fn parse_extern_func(&mut self) -> Result<ExternFuncDecl, ()> {
        let (is_pub, pub_span) = self.parse_pub();
        let ext_start = self.advance().span; // consume `extern`
        let start = pub_span.unwrap_or(ext_start);
        let mut abi = "C".to_string();
        if let TokenKind::Str(raw_abi) = self.peek_kind().clone() {
            if raw_abi.is_empty() {
                let sp = self.peek().span;
                self.error(
                    "Z0105",
                    "extern ABI/module name cannot be empty (use \"C\" or a Wasm module name like \"zevos\")",
                    sp,
                );
                return Err(());
            }
            abi = raw_abi;
            self.advance();
        }
        self.expect(&TokenKind::Fn, "'fn'")?;
        let (name, _) = self.expect_ident("extern function name")?;
        self.expect(&TokenKind::LParen, "'('")?;
        let mut params = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
            let (pname, pspan) = self.expect_ident("parameter name")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let ty = self.parse_type()?;
            params.push(Param {
                name: pname,
                ty,
                span: pspan,
            });
            if matches!(self.peek_kind(), TokenKind::Comma) {
                self.advance();
            } else {
                break;
            }
        }
        let end = self.expect(&TokenKind::RParen, "')'")?.span;
        let ret_ty = if matches!(self.peek_kind(), TokenKind::Arrow) {
            self.advance();
            self.parse_type()?
        } else {
            Type::Unit
        };
        Ok(ExternFuncDecl {
            is_pub,
            abi,
            name,
            params,
            ret_ty,
            span: Span::new(start.start as usize, end.end as usize),
            file: None,
        })
    }

    pub(super) fn parse_enum(&mut self) -> Result<EnumDecl, ()> {
        let (is_pub, pub_span) = self.parse_pub();
        let kw = self.expect(&TokenKind::Enum, "'enum'")?;
        let start_span = pub_span.unwrap_or(kw.span);
        let (name, _) = self.expect_ident("enum name")?;
        let mut type_params = Vec::new();
        if matches!(self.peek_kind(), TokenKind::LBracket) {
            self.advance();
            while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof) {
                let (tp, _) = self.expect_ident("type parameter")?;
                // Optional static trait bound: `fn f[T: Ord](...)`
                if matches!(self.peek_kind(), TokenKind::Colon) {
                    self.advance();
                    let _ = self.expect_ident("trait bound name")?;
                }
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
            is_pub,
            name,
            type_params,
            variants,
            span: start_span.merge(close.span),
            file: None,
        })
    }

    pub(super) fn parse_struct(&mut self) -> Result<StructDecl, ()> {
        let mut is_pub = false;
        let mut pub_span: Option<Span> = None;
        let mut derives = Vec::new();
        let mut repr = StructRepr::Zev;
        let mut attr_start: Option<Span> = None;
        if matches!(self.peek_kind(), TokenKind::Pub) {
            let tok = self.advance();
            is_pub = true;
            pub_span = Some(tok.span);
        }
        while matches!(self.peek_kind(), TokenKind::At) {
            let at = self.advance();
            if attr_start.is_none() {
                attr_start = Some(at.span);
            }
            let (attr_name, attr_span) = self.expect_ident("attribute name")?;
            if attr_name == "derive" {
                self.expect(&TokenKind::LParen, "'('")?;
                while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
                    let (trait_name, tspan) = self.expect_ident("trait name in @derive")?;
                    if !matches!(trait_name.as_str(), "Eq" | "Hash" | "Show") {
                        self.error(
                            "Z0106",
                            format!(
                                "unsupported derive trait '{}'; expected 'Eq', 'Hash', or 'Show'",
                                trait_name
                            ),
                            tspan,
                        );
                        return Err(());
                    }
                    derives.push(trait_name);
                    if matches!(self.peek_kind(), TokenKind::Comma) {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "')'")?;
            } else if attr_name == "repr" {
                self.expect(&TokenKind::LParen, "'('")?;
                let (mode, mspan) = self.expect_ident("repr mode ('C' or 'packed')")?;
                repr = match mode.as_str() {
                    "C" => StructRepr::C,
                    "packed" => StructRepr::Packed,
                    _ => {
                        self.error(
                            "Z0106",
                            format!(
                                "unsupported @repr mode '{}'; expected 'C' or 'packed'",
                                mode
                            ),
                            mspan,
                        );
                        return Err(());
                    }
                };
                self.expect(&TokenKind::RParen, "')'")?;
            } else {
                self.error(
                    "Z0106",
                    format!("unknown attribute '@{}'", attr_name),
                    attr_span,
                );
                return Err(());
            }
        }
        if !is_pub && matches!(self.peek_kind(), TokenKind::Pub) {
            let tok = self.advance();
            is_pub = true;
            pub_span = Some(tok.span);
        }
        let kw = self.expect(&TokenKind::Struct, "'struct'")?;
        let start_span = attr_start.or(pub_span).unwrap_or(kw.span);
        let (name, _) = self.expect_ident("struct name")?;
        let mut type_params = Vec::new();
        if matches!(self.peek_kind(), TokenKind::LBracket) {
            self.advance();
            while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof) {
                let (tp, _) = self.expect_ident("type parameter")?;
                // Optional static trait bound: `fn f[T: Ord](...)`
                if matches!(self.peek_kind(), TokenKind::Colon) {
                    self.advance();
                    let _ = self.expect_ident("trait bound name")?;
                }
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
            let (field_pub, _) = self.parse_pub();
            let (fname, fspan) = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let fty = self.parse_type()?;
            fields.push(FieldDecl {
                is_pub: field_pub,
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
            is_pub,
            name,
            type_params,
            fields,
            derives,
            repr,
            span: start_span.merge(close.span),
            file: None,
        })
    }

    pub(super) fn parse_func(&mut self) -> Result<FuncDecl, ()> {
        let mut is_test = false;
        let mut is_pub = false;
        let mut export_name: Option<String> = None;
        let mut attr_start: Option<Span> = None;
        if matches!(self.peek_kind(), TokenKind::Pub) {
            let p = self.advance();
            is_pub = true;
            attr_start = Some(p.span);
        }
        while matches!(self.peek_kind(), TokenKind::At) {
            let at = self.advance();
            if attr_start.is_none() {
                attr_start = Some(at.span);
            }
            let (attr_name, attr_span) = self.expect_ident("attribute name")?;
            if attr_name == "test" {
                is_test = true;
            } else if attr_name == "export" {
                self.expect(&TokenKind::LParen, "'('")?;
                let tok = self.peek().clone();
                if let TokenKind::Str(sym) = tok.kind {
                    self.advance();
                    export_name = Some(sym);
                } else {
                    self.error(
                        "Z0106",
                        "expected string symbol name in @export(\"...\")",
                        tok.span,
                    );
                    return Err(());
                }
                self.expect(&TokenKind::RParen, "')'")?;
            } else {
                self.error(
                    "Z0106",
                    format!("unknown attribute '@{}'", attr_name),
                    attr_span,
                );
                return Err(());
            }
        }
        if !is_pub && matches!(self.peek_kind(), TokenKind::Pub) {
            let _ = self.advance();
            is_pub = true;
        }
        let fn_tok = self.expect(&TokenKind::Fn, "'fn'")?;
        let start_span = attr_start.unwrap_or(fn_tok.span);
        let (name, _) = self.expect_ident("function name")?;
        let mut type_params = Vec::new();
        let mut type_bounds = Vec::new();
        if matches!(self.peek_kind(), TokenKind::LBracket) {
            self.advance();
            while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof) {
                let (tp, _) = self.expect_ident("type parameter")?;
                // Optional static trait bound(s): `fn f[T: Ord + Eq](...)`
                if matches!(self.peek_kind(), TokenKind::Colon) {
                    self.advance();
                    loop {
                        let (tb, _) = self.expect_ident("trait bound name")?;
                        type_bounds.push((tp.clone(), tb));
                        if !matches!(self.peek_kind(), TokenKind::Plus) {
                            break;
                        }
                        self.advance();
                    }
                }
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
            // Shorthand receivers inside `impl` blocks: `ref self`, `mut self`, `self`
            if matches!(self.peek_kind(), TokenKind::Ref)
                && matches!(self.peek_at(1), Some(TokenKind::Ident(n)) if n == "self")
            {
                let rtok = self.advance();
                let stok = self.advance();
                params.push(Param {
                    name: "self".to_string(),
                    ty: Type::Ref(Box::new(Type::Struct("Self".to_string()))),
                    span: rtok.span.merge(stok.span),
                });
            } else if matches!(self.peek_kind(), TokenKind::Mut)
                && matches!(self.peek_at(1), Some(TokenKind::Ident(n)) if n == "self")
            {
                let mtok = self.advance();
                let stok = self.advance();
                params.push(Param {
                    name: "self".to_string(),
                    ty: Type::Mut(Box::new(Type::Struct("Self".to_string()))),
                    span: mtok.span.merge(stok.span),
                });
            } else if matches!(self.peek_kind(), TokenKind::Ident(n) if n == "self")
                && matches!(self.peek_at(1), Some(TokenKind::Comma | TokenKind::RParen))
            {
                let stok = self.advance();
                params.push(Param {
                    name: "self".to_string(),
                    ty: Type::Struct("Self".to_string()),
                    span: stok.span,
                });
            } else {
                let (pname, pspan) = self.expect_ident("parameter name")?;
                self.expect(&TokenKind::Colon, "':'")?;
                let pty = self.parse_type()?;
                params.push(Param {
                    name: pname,
                    ty: pty,
                    span: pspan,
                });
            }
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
        let mut body = self.parse_block()?;
        if ret_ty != Type::Unit
            && let Some(Stmt::Expr { expr, span }) = body.stmts.last().cloned()
            && let Some(last) = body.stmts.last_mut()
        {
            *last = Stmt::Return {
                value: Some(expr),
                span,
            };
        }
        let span = start_span.merge(body.span);
        Ok(FuncDecl {
            is_pub,
            name,
            type_params,
            type_bounds,
            params,
            ret_ty,
            requires,
            ensures,
            is_test,
            export_name,
            body,
            span,
            line: 0,
            file: None,
        })
    }
}

fn subst_self_type(ty: &Type, self_ty: &Type) -> Type {
    match ty {
        Type::Struct(n) if n == "Self" => self_ty.clone(),
        Type::Ref(inner) => Type::Ref(Box::new(subst_self_type(inner, self_ty))),
        Type::Mut(inner) => Type::Mut(Box::new(subst_self_type(inner, self_ty))),
        Type::Vec(inner) => Type::Vec(Box::new(subst_self_type(inner, self_ty))),
        Type::Slice(inner) => Type::Slice(Box::new(subst_self_type(inner, self_ty))),
        Type::Option(inner) => Type::Option(Box::new(subst_self_type(inner, self_ty))),
        Type::Result(ok, err) => Type::Result(
            Box::new(subst_self_type(ok, self_ty)),
            Box::new(subst_self_type(err, self_ty)),
        ),
        Type::Fn(ps, r) => Type::Fn(
            ps.iter().map(|p| subst_self_type(p, self_ty)).collect(),
            Box::new(subst_self_type(r, self_ty)),
        ),
        other => other.clone(),
    }
}
