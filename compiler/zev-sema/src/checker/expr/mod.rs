pub(in crate::checker) mod calls;
mod moves;

pub(in crate::checker) use moves::collect_free_idents_block;

use zev_diag::{codes, Span};
use zev_syntax::ast::*;

use crate::checker::Checker;
use crate::types::{FloatKind, IntKind, Target, Type};

impl<'a> Checker<'a> {
    pub(super) fn check_expr(&mut self, expr: &Expr, span: Span) -> Type {
        let ty = self.check_expr_inner(expr, span);
        self.expr_types.insert((expr as *const Expr) as usize, ty.clone());
        ty
    }

    fn check_expr_inner(&mut self, expr: &Expr, span: Span) -> Type {
        match expr {
            Expr::Int(raw) => {
                if raw.ends_with("_u8") {
                    Type::Int(IntKind::U8)
                } else if raw.ends_with("_u16") {
                    Type::Int(IntKind::U16)
                } else if raw.ends_with("_u32") {
                    Type::Int(IntKind::U32)
                } else if raw.ends_with("_u64") {
                    Type::Int(IntKind::U64)
                } else if raw.ends_with("_u128") {
                    Type::Int(IntKind::U128)
                } else if raw.ends_with("_usize") {
                    Type::Int(IntKind::Usize)
                } else if raw.ends_with("_i8") {
                    Type::Int(IntKind::I8)
                } else if raw.ends_with("_i16") {
                    Type::Int(IntKind::I16)
                } else if raw.ends_with("_i32") {
                    Type::Int(IntKind::I32)
                } else if raw.ends_with("_i64") {
                    Type::Int(IntKind::I64)
                } else if raw.ends_with("_i128") {
                    Type::Int(IntKind::I128)
                } else if raw.ends_with("_isize") {
                    Type::Int(IntKind::Isize)
                } else {
                    Type::IntLit
                }
            }
            Expr::Float(raw) => {
                if raw.ends_with("_f16") {
                    Type::Float(FloatKind::F16)
                } else if raw.ends_with("_bf16") {
                    Type::Float(FloatKind::Bf16)
                } else if raw.ends_with("_f32") {
                    Type::Float(FloatKind::F32)
                } else if raw.ends_with("_f64") {
                    Type::Float(FloatKind::F64)
                } else {
                    Type::FloatLit
                }
            }
            Expr::String(_) => Type::Str,
            Expr::FString(parts) => {
                for p in parts {
                    if let FStringPart::Expr(e) = p {
                        self.check_expr(e, span);
                    }
                }
                Type::Str
            }
            Expr::Char(_) => Type::Char,
            Expr::Bool(_) => Type::Bool,
            Expr::SelfVal => {
                if let Some(info) = self.env.lookup_var("self").cloned() {
                    if info.moved || !info.moved_places.is_empty() {
                        self.error(
                            codes::USE_AFTER_MOVE,
                            span,
                            "use of moved value `self`",
                        );
                    }
                    info.ty
                } else {
                    self.resolve_impl_self_type()
                }
            }
            Expr::SelfType => self.resolve_impl_self_type(),
            Expr::Ident(name) => {
                if name == "_" {
                    return Type::Unknown;
                }
                if name == "None" || name == "none" {
                    return Type::Option(Box::new(Type::Unknown));
                }
                if let Some(info) = self.env.lookup_var(name).cloned() {
                    if info.moved || !info.moved_places.is_empty() {
                        let diag = self
                            .diag(
                                codes::USE_AFTER_MOVE,
                                span,
                                format!("use of moved value `{name}`"),
                            )
                            .with_hint(format!(
                                "`{name}` was previously transferred with `move`; borrow it instead if you still need it"
                            ));
                        self.diagnostics.push(diag);
                    }
                    info.ty
                } else if let Some(cty) = self.env.consts.get(name) {
                    cty.clone()
                } else if let Some(fsig) = self.env.functions.get(name).cloned() {
                    if fsig.is_extern && !self.in_unsafe {
                        self.error(
                            codes::UNSAFE_REQUIRED,
                            span,
                            format!("referencing `extern \"c\"` function `{name}` requires an `unsafe` block"),
                        );
                    }
                    Type::Fn {
                        params: fsig.params.into_iter().map(|p| p.ty).collect(),
                        ret: Box::new(fsig.ret),
                        is_unsafe: fsig.is_extern,
                    }
                } else if self.env.structs.contains_key(name)
                    || self.env.enums.contains_key(name)
                    || self.env.imported_modules.contains(name)
                    || matches!(
                        name.as_str(),
                        "Arena"
                            | "bytes"
                            | "math"
                            | "str"
                            | "gpu"
                            | "io"
                            | "fs"
                            | "net"
                            | "task"
                            | "env"
                            | "pkg"
                            | "path"
                            | "os"
                            | "process"
                            | "console"
                            | "ffi"
                            | "File"
                            | "Channel"
                            | "TcpListener"
                            | "TcpStream"
                            | "Simd"
                            | "GpuDevice"
                            | "Option"
                            | "ok"
                            | "err"
                            | "some"
                            | "none"
                    )
                {
                    Type::Unknown
                } else {
                    self.error(
                        codes::UNDEFINED_IDENT,
                        span,
                        format!("undefined identifier `{name}`"),
                    );
                    Type::Unknown
                }
            }
            Expr::Tuple(items) => {
                if items.is_empty() {
                    Type::Unit
                } else {
                    Type::Tuple(items.iter().map(|e| self.check_expr(e, span)).collect())
                }
            }
            Expr::Array(items) => {
                let elem = items
                    .first()
                    .map(|e| self.check_expr(e, span))
                    .unwrap_or(Type::Unknown);
                for it in items.iter().skip(1) {
                    let it_ty = self.check_expr(it, span);
                    if !it_ty.is_compatible_with(&elem) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("array element type mismatch: expected `{elem}`, found `{it_ty}`"),
                        );
                    }
                }
                Type::Array(Box::new(elem))
            }
            Expr::StructLit {
                name,
                args: sargs,
                fields,
            } => {
                let s_info = self.env.structs.get(name).cloned();
                let resolved_args: Vec<Type> = sargs
                    .iter()
                    .filter_map(|a| match a {
                        TypeArg::Type(t) => Some(self.resolve_type(t)),
                        _ => None,
                    })
                    .collect();
                let mut seen_fields = std::collections::HashSet::new();
                for (fname, fval) in fields {
                    seen_fields.insert(fname.as_str());
                    let vty = self.check_expr(fval, span);
                    if let Some(info) = &s_info {
                        if let Some(raw_fty) = info.fields.get(fname) {
                            let fty = raw_fty.subst_generics(&info.generics, &resolved_args);
                            if !vty.is_compatible_with(&fty) {
                                self.error(
                                    codes::TYPE_MISMATCH,
                                    span,
                                    format!(
                                        "field `{fname}` of `{name}` expects `{fty}`, found `{vty}`"
                                    ),
                                );
                            }
                        } else {
                            self.error(
                                codes::UNDEFINED_IDENT,
                                span,
                                format!("struct `{name}` has no field `{fname}`"),
                            );
                        }
                    }
                }
                if let Some(info) = &s_info {
                    for req_field in info.fields.keys() {
                        if !seen_fields.contains(req_field.as_str()) {
                            self.error(
                                codes::TYPE_MISMATCH,
                                span,
                                format!("missing field `{req_field}` in struct literal `{name}`"),
                            );
                        }
                    }
                    Type::Struct {
                        name: name.clone(),
                        region_bound: None,
                        type_args: resolved_args,
                    }
                } else {
                    self.error(
                        codes::UNDEFINED_IDENT,
                        span,
                        format!("undefined struct `{name}`"),
                    );
                    Type::Unknown
                }
            }
            Expr::Closure { params, ret, body } => {
                let mut bound: std::collections::HashSet<String> =
                    params.iter().map(|p| p.name.clone()).collect();
                let mut captured = Vec::new();
                collect_free_idents_block(body, &mut bound, &mut captured);
                let capture_depth = self.env.scope_depth();
                let mut mut_caps = Vec::new();
                for cname in &captured {
                    if let Some(info) = self.env.lookup_var(cname).cloned() {
                        if info.is_mut {
                            mut_caps.push((cname.clone(), info.scope_depth));
                        }
                        if info.moved {
                            self.error(
                                codes::USE_AFTER_MOVE,
                                span,
                                format!("cannot capture moved value `{cname}` in closure"),
                            );
                        } else if !self.is_type_copy(&info.ty)
                            || matches!(info.ty, Type::Slice(_) | Type::MutSlice(_) | Type::View { .. })
                        {
                            self.env.add_borrow(
                                cname.clone(),
                                info.scope_depth,
                                format!("<closure@{}:{}>", span.line, span.col),
                                capture_depth,
                                false,
                            );
                        }
                    }
                }
                if !mut_caps.is_empty() {
                    self.closure_mut_captures
                        .insert((expr as *const Expr) as usize, mut_caps);
                }
                self.env.push_scope();
                let depth = self.env.scope_depth();
                let mut param_tys = Vec::with_capacity(params.len());
                for p in params {
                    let ty = p
                        .ty
                        .as_ref()
                        .map(|t| self.resolve_type(t))
                        .unwrap_or(Type::Unknown);
                    param_tys.push(ty.clone());
                    self.env.define_var(
                        p.name.clone(),
                        crate::env::VarInfo {
                            ty,
                            is_mut: p.intent == Intent::Mut,
                            is_param: true,
                            moved: false,
                            moved_places: std::collections::HashSet::new(),
                            region_origins: Vec::new(),
                            borrow_source: None,
                            scope_depth: depth,
                        },
                    );
                }
                let mut closure_ret = ret
                    .as_ref()
                    .map(|r| self.resolve_type(r))
                    .unwrap_or(Type::Unknown);
                let saved_ret = std::mem::replace(&mut self.current_ret, closure_ret.clone());
                let saved_unsafe = std::mem::replace(&mut self.in_unsafe, false);
                let saved_closure = std::mem::replace(&mut self.in_closure, true);
                let body_ty = self.check_block_expr(body);
                if closure_ret == Type::Unknown {
                    if body_ty != Type::Never {
                        closure_ret = body_ty.clone();
                    }
                } else if closure_ret != Type::Unit {
                    let has_tail = body_ty != Type::Unit && body_ty.is_compatible_with(&closure_ret);
                    if !Self::block_always_terminates(body) && !has_tail {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("missing `return` or tail value in closure returning `{closure_ret}`"),
                        );
                    }
                }
                self.in_closure = saved_closure;
                self.in_unsafe = saved_unsafe;
                self.current_ret = saved_ret;
                self.env.pop_scope();
                Type::Fn {
                    params: param_tys,
                    ret: Box::new(closure_ret),
                    is_unsafe: false,
                }
            }
            Expr::Match { scrutinee, arms } => self.check_match_arms(scrutinee, arms, span),
            Expr::Block(b) => self.check_block_expr(b),
            Expr::If {
                cond,
                then_block,
                else_expr,
            } => {
                let cond_ty = self.check_expr(cond, span);
                if cond_ty != Type::Bool && cond_ty != Type::Never && cond_ty != Type::Unknown {
                    self.error(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("`if` condition must be `bool`, found `{cond_ty}`"),
                    );
                }
                let pre = self.env.snapshot_moved();
                let then_ty = self.check_block_expr(then_block);
                if let Some(el) = else_expr {
                    let after_then = self.env.snapshot_moved();
                    self.env.restore_moved(&pre);
                    let else_ty = self.check_expr(el, span);
                    self.env.merge_moved_from(&after_then);
                    if then_ty != Type::Unknown
                        && else_ty != Type::Unknown
                        && !then_ty.is_compatible_with(&else_ty)
                        && !else_ty.is_compatible_with(&then_ty)
                    {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("`if` branches have incompatible types: `{then_ty}` vs `{else_ty}`"),
                        );
                    }
                    Self::join_branch_type(then_ty, else_ty)
                } else {
                    Type::Unit
                }
            }
            Expr::Unary { op, expr } => {
                if op == "move"
                    && let Some(root) = Self::place_root(expr) {
                        let ty = self.check_expr(expr, span);
                        if !self.is_type_copy(&ty) {
                            self.consume_move(root, span);
                        }
                        return ty;
                    }
                let ty = self.check_expr(expr, span);
                match op.as_str() {
                    "not" => {
                        if ty != Type::Bool && ty != Type::Never && ty != Type::Unknown {
                            self.error(
                                codes::TYPE_MISMATCH,
                                span,
                                format!("`not` requires `bool`, found `{ty}`"),
                            );
                        }
                        Type::Bool
                    }
                    "*" => {
                        if !self.in_unsafe {
                            self.error(
                                codes::UNSAFE_REQUIRED,
                                span,
                                "dereferencing a raw pointer requires an `unsafe` block",
                            );
                        }
                        match ty {
                            Type::RawPtr { inner, .. } => *inner,
                            _ => Type::Unknown,
                        }
                    }
                    "-" | "~" => ty,
                    "mut" => {
                        if let Some(root) = Self::place_root(expr)
                            && let Some(info) = self.env.lookup_var(root) {
                                if !info.is_mut {
                                    self.error(
                                        codes::MUTATION_ERROR,
                                        span,
                                        format!("cannot pass immutable `let` variable `{root}` as `mut`"),
                                    );
                                }
                                if let Some(borrower) = self.env.active_borrower(root) {
                                    self.error(
                                        codes::MUTATION_ERROR,
                                        span,
                                        format!("cannot pass `{root}` as `mut` while borrowed by `{borrower}`"),
                                    );
                                }
                            }
                        ty
                    }
                    _ => ty,
                }
            }
            Expr::Binary { left, op, right } => {
                let lt = self.check_expr(left, span);
                let rt = self.check_expr(right, span);
                match op.as_str() {
                    "and" | "or" => {
                        if (lt != Type::Bool && lt != Type::Unknown)
                            || (rt != Type::Bool && rt != Type::Unknown)
                        {
                            self.error(
                                codes::TYPE_MISMATCH,
                                span,
                                format!("logical `{op}` requires `bool` operands, found `{lt}` and `{rt}`"),
                            );
                        }
                        Type::Bool
                    }
                    "==" | "!=" | "<" | "<=" | ">" | ">=" => {
                        let is_string_ty = |t: &Type| {
                            matches!(t, Type::String)
                                || matches!(t, Type::Struct { name, .. } if name == "String")
                        };
                        let slice_str_eq = matches!(op.as_str(), "==" | "!=")
                            && (matches!(
                                (&lt, &rt),
                                (Type::Slice(_), Type::Str)
                                    | (Type::Str, Type::Slice(_))
                                    | (Type::MutSlice(_), Type::Str)
                                    | (Type::Str, Type::MutSlice(_))
                            ) || (is_string_ty(&lt) && (rt == Type::Str || is_string_ty(&rt)))
                                || (lt == Type::Str && is_string_ty(&rt)));
                        if !slice_str_eq && !lt.is_compatible_with(&rt) {
                            self.error(
                                codes::TYPE_MISMATCH,
                                span,
                                format!("cannot compare `{lt}` and `{rt}` with `{op}`"),
                            );
                        }
                        Type::Bool
                    }
                    "&" | "|" | "^" | "<<" | ">>" => {
                        if !lt.is_compatible_with(&rt)
                            || (lt != Type::Unknown && !lt.is_int())
                            || (rt != Type::Unknown && !rt.is_int())
                        {
                            self.error(
                                codes::TYPE_MISMATCH,
                                span,
                                format!("bitwise operator `{op}` requires integer operands, found `{lt}` and `{rt}`"),
                            );
                            Type::Unknown
                        } else if lt == Type::IntLit && rt != Type::IntLit && rt != Type::Unknown {
                            rt
                        } else {
                            lt
                        }
                    }
                    _ => {
                        if !lt.is_compatible_with(&rt)
                            || (lt != Type::Unknown && !lt.is_numeric())
                            || (rt != Type::Unknown && !rt.is_numeric())
                        {
                            self.error(
                                codes::TYPE_MISMATCH,
                                span,
                                format!("invalid operands `{lt}` and `{rt}` for `{op}`"),
                            );
                            Type::Unknown
                        } else if matches!(lt, Type::IntLit | Type::FloatLit)
                            && !matches!(rt, Type::IntLit | Type::FloatLit | Type::Unknown)
                        {
                            rt
                        } else {
                            lt
                        }
                    }
                }
            }
            Expr::Range { start, end, .. } => {
                self.check_expr(start, span);
                self.check_expr(end, span);
                Type::Unknown
            }
            Expr::Cast { expr, ty } => {
                let src_ty = self.check_expr(expr, span);
                let dst_ty = self.resolve_type(ty);
                if (matches!(dst_ty, Type::RawPtr { .. })
                    || (src_ty.is_int() && dst_ty == Type::Str))
                    && !self.in_unsafe
                {
                    let what = if dst_ty == Type::Str {
                        "casting an integer to `str`"
                    } else {
                        "casting to a raw pointer"
                    };
                    self.error(
                        codes::UNSAFE_REQUIRED,
                        span,
                        format!("{what} requires an `unsafe` block"),
                    );
                }
                let valid_cast = src_ty == Type::Unknown
                    || dst_ty == Type::Unknown
                    || src_ty == Type::Never
                    || src_ty.is_compatible_with(&dst_ty)
                    || (src_ty.is_numeric() && dst_ty.is_numeric())
                    || (src_ty == Type::Char && dst_ty.is_int())
                    || (src_ty.is_int() && dst_ty == Type::Char)
                    || (src_ty == Type::Bool && dst_ty.is_int())
                    || matches!(
                        (&src_ty, &dst_ty),
                        (
                            Type::RawPtr { .. } | Type::Fn { .. },
                            Type::RawPtr { .. } | Type::Str | Type::Int(_)
                        ) | (
                            Type::Str,
                            Type::RawPtr { .. }
                                | Type::Int(crate::types::IntKind::Usize | crate::types::IntKind::Isize)
                        ) | (Type::Int(_) | Type::IntLit, Type::RawPtr { .. } | Type::Str)
                    );
                if !valid_cast {
                    self.error(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("invalid cast from `{src_ty}` to `{dst_ty}`"),
                    );
                }
                dst_ty
            }
            Expr::Try(inner) => {
                if self.in_defer {
                    self.error(
                        codes::TRY_OPERATOR_TYPE,
                        span,
                        "cannot use `?` inside a `defer` statement",
                    );
                } else if self.in_closure && self.current_ret == Type::Unknown {
                    self.error(
                        codes::TRY_OPERATOR_TYPE,
                        span,
                        "cannot use `?` inside a closure without an explicit return type",
                    );
                }
                let ty = self.check_expr(inner, span);
                self.consume_expr_moves(inner, &ty, span);
                let err_can_carry = match &ty {
                    Type::ErrorUnion { err, .. } => self.can_carry_region(err),
                    Type::Option(_) => false,
                    _ => false,
                };
                if err_can_carry {
                    for origin in self.collect_region_origins(inner, &ty) {
                        if self.env.is_region_active(&origin) {
                            self.error(
                                codes::MEMORY_ESCAPE,
                                span,
                                format!(
                                    "error value borrows from region `{origin}` and cannot escape via `?`"
                                ),
                            );
                        }
                    }
                }
                match ty {
                    Type::ErrorUnion { ok, err } => {
                        match &self.current_ret {
                            Type::ErrorUnion { err: fn_err, .. } => {
                                if !err.is_compatible_with(fn_err) {
                                    let target_name = match fn_err.as_ref() {
                                        Type::Struct { name, .. } | Type::Enum(name) => Some(name.clone()),
                                        _ => None,
                                    };
                                    if let Some(tname) = target_name
                                        && let Some(conv_fn) = self
                                            .from_impls
                                            .get(&(tname, err.to_string()))
                                            .cloned()
                                    {
                                        self.try_conversions
                                            .insert((expr as *const Expr) as usize, conv_fn);
                                    } else {
                                        self.error(
                                            codes::TRY_OPERATOR_TYPE,
                                            span,
                                            format!("`?` error type `{err}` is incompatible with function error `{fn_err}`"),
                                        );
                                    }
                                }
                            }
                            Type::Unknown => {}
                            other => {
                                self.error(
                                    codes::TRY_OPERATOR_TYPE,
                                    span,
                                    format!("cannot use `?` on `T ! E` in function returning `{other}`"),
                                );
                            }
                        }
                        *ok
                    }
                    Type::Option(inner_t) => {
                        if !matches!(self.current_ret, Type::Option(_) | Type::Unknown) {
                            self.error(
                                codes::TRY_OPERATOR_TYPE,
                                span,
                                format!("cannot use `?` on `Option` in function returning `{}`", self.current_ret),
                            );
                        }
                        *inner_t
                    }
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.error(
                            codes::TRY_OPERATOR_TYPE,
                            span,
                            format!("`?` requires an error union `T ! E` or `Option<T>`, found `{other}`"),
                        );
                        Type::Unknown
                    }
                }
            }
            Expr::Field { obj, name } => {
                if let Expr::Ident(ename) = obj.as_ref()
                    && self.env.lookup_var(ename).is_none()
                        && let Some(einfo) = self.env.enums.get(ename) {
                            if einfo.variants.contains_key(name) {
                                return Type::Enum(ename.clone());
                            }
                            self.error(
                                codes::UNDEFINED_IDENT,
                                span,
                                format!("enum `{ename}` has no variant `{name}`"),
                            );
                            return Type::Unknown;
                        }
                let obj_ty = if let Expr::Ident(base_name) = obj.as_ref() {
                    if let Some(info) = self.env.lookup_var(base_name).cloned() {
                        if info.moved {
                            self.error(
                                codes::USE_AFTER_MOVE,
                                span,
                                format!("use of moved value `{base_name}`"),
                            );
                        }
                        info.ty
                    } else {
                        self.check_expr(obj, span)
                    }
                } else {
                    self.check_expr(obj, span)
                };
                if let (Some(root), Some(pkey)) = (Self::place_root(obj), Self::place_key(obj)) {
                    let full_key = format!("{pkey}.{name}");
                    if let Some(info) = self.env.lookup_var(root)
                        && info.moved_places.iter().any(|mp| Self::place_conflicts(mp, &full_key)) {
                            self.error(
                                codes::USE_AFTER_MOVE,
                                span,
                                format!("use of moved field `{full_key}`"),
                            );
                        }
                }
                if let Type::Tuple(items) = &obj_ty
                    && let Ok(idx) = name.parse::<usize>() {
                        if let Some(elem) = items.get(idx) {
                            return elem.clone();
                        }
                        self.error(
                            codes::UNDEFINED_IDENT,
                            span,
                            format!("tuple index `{idx}` out of bounds for `{obj_ty}`"),
                        );
                        return Type::Unknown;
                    }
                if let Type::Slice(inner) = &obj_ty {
                    if name == "ptr" {
                        return Type::RawPtr {
                            is_mut: false,
                            inner: inner.clone(),
                        };
                    }
                    if name == "len" {
                        return Type::Int(IntKind::Usize);
                    }
                }
                if let Type::MutSlice(inner) = &obj_ty {
                    if name == "ptr" {
                        return Type::RawPtr {
                            is_mut: true,
                            inner: inner.clone(),
                        };
                    }
                    if name == "len" {
                        return Type::Int(IntKind::Usize);
                    }
                }
                let (struct_name, struct_type_args): (Option<&str>, &[Type]) = match &obj_ty {
                    Type::Struct {
                        name: sname,
                        type_args,
                        ..
                    } => (Some(sname.as_str()), type_args.as_slice()),
                    Type::String if self.env.structs.contains_key("String") => {
                        (Some("String"), &[])
                    }
                    _ => (None, &[]),
                };
                if let Some(sname) = struct_name {
                    if let Some(info) = self.env.structs.get(sname) {
                        if let Some(fty) = info.fields.get(name) {
                            return fty.subst_generics(&info.generics, struct_type_args);
                        } else if !self.env.methods.contains_key(&(sname.to_string(), name.clone())) {
                            self.error(
                                codes::UNDEFINED_IDENT,
                                span,
                                format!("no field `{name}` on struct `{sname}`"),
                            );
                        }
                    }
                } else if !matches!(obj_ty, Type::Unknown | Type::GenericParam(_)) {
                    self.error(
                        codes::UNDEFINED_IDENT,
                        span,
                        format!("no field `{name}` on type `{obj_ty}`"),
                    );
                }
                Type::Unknown
            }
            Expr::Index { obj, index } => {
                let obj_ty = if let Expr::Ident(base_name) = obj.as_ref() {
                    if let Some(info) = self.env.lookup_var(base_name).cloned() {
                        if info.moved {
                            self.error(
                                codes::USE_AFTER_MOVE,
                                span,
                                format!("use of moved value `{base_name}`"),
                            );
                        }
                        info.ty
                    } else {
                        self.check_expr(obj, span)
                    }
                } else {
                    self.check_expr(obj, span)
                };
                let idx_ty = self.check_expr(index, span);
                if let (Some(root), Some(pkey)) = (Self::place_root(obj), Self::place_key(obj)) {
                    let full_key = format!("{pkey}[]");
                    if let Some(info) = self.env.lookup_var(root)
                        && info.moved_places.iter().any(|mp| Self::place_conflicts(mp, &full_key)) {
                            self.error(
                                codes::USE_AFTER_MOVE,
                                span,
                                format!("use of moved element `{full_key}`"),
                            );
                        }
                }
                if matches!(obj_ty, Type::RawPtr { .. }) && !self.in_unsafe {
                    self.error(
                        codes::UNSAFE_REQUIRED,
                        span,
                        "indexing a raw pointer requires an `unsafe` block",
                    );
                }
                if matches!(obj_ty, Type::DeviceSlice(_)) && self.current_target == Target::Cpu {
                    self.error(
                        codes::TARGET_ISOLATION,
                        span,
                        "`DeviceSlice` cannot be indexed directly on `@cpu`; download to host first",
                    );
                }
                if matches!(index.as_ref(), Expr::Range { .. }) {
                    return match obj_ty {
                        Type::Slice(_) | Type::MutSlice(_) | Type::DeviceSlice(_) | Type::Array(_) => obj_ty,
                        Type::View { .. } => obj_ty,
                        _ => Type::Unknown,
                    };
                }
                if idx_ty != Type::Unknown && !idx_ty.is_int() {
                    self.error(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("index must be an integer, found `{idx_ty}`"),
                    );
                }
                match obj_ty {
                    Type::Slice(t)
                    | Type::MutSlice(t)
                    | Type::DeviceSlice(t)
                    | Type::Array(t)
                    | Type::RawPtr { inner: t, .. }
                    | Type::View { inner: t, .. } => match *t {
                        Type::Slice(elem) | Type::MutSlice(elem) => *elem,
                        other => other,
                    },
                    Type::Struct { name, type_args, .. } if name == "Vec" => {
                        type_args.first().cloned().unwrap_or(Type::Unknown)
                    }
                    _ => Type::Unknown,
                }
            }
            Expr::Call {
                callee,
                type_args,
                args,
            } => self.check_call(callee, type_args, args, span),
            Expr::GenericRef { .. } => Type::Unknown,
        }
    }

}

pub(super) fn type_bit_size(ty: &Type) -> Option<usize> {
    match ty {
        Type::Bool => Some(8),
        Type::Char => Some(32),
        Type::Int(k) => Some(match k {
            IntKind::I8 | IntKind::U8 => 8,
            IntKind::I16 | IntKind::U16 => 16,
            IntKind::I32 | IntKind::U32 => 32,
            IntKind::I64 | IntKind::U64 | IntKind::Isize | IntKind::Usize => 64,
            IntKind::I128 | IntKind::U128 => 128,
        }),
        Type::Float(k) => Some(match k {
            FloatKind::F16 | FloatKind::Bf16 => 16,
            FloatKind::F32 => 32,
            FloatKind::F64 => 64,
        }),
        Type::RawPtr { .. } | Type::Str => Some(64),
        _ => None,
    }
}

impl<'a> Checker<'a> {
    pub(super) fn join_branch_type(a: Type, b: Type) -> Type {
        if a == Type::Unknown || a == Type::Never {
            return b;
        }
        if b == Type::Unknown || b == Type::Never {
            return a;
        }
        match (a, b) {
            (Type::MutSlice(x), Type::Slice(_)) | (Type::Slice(x), Type::MutSlice(_)) => {
                Type::Slice(x)
            }
            (
                Type::RawPtr { is_mut: m1, inner },
                Type::RawPtr { is_mut: m2, .. },
            ) => Type::RawPtr {
                is_mut: m1 && m2,
                inner,
            },
            (Type::IntLit, Type::Int(k)) | (Type::Int(k), Type::IntLit) => Type::Int(k),
            (Type::FloatLit, Type::Float(k)) | (Type::Float(k), Type::FloatLit) => Type::Float(k),
            (
                Type::Fn {
                    params,
                    ret,
                    is_unsafe: u1,
                },
                Type::Fn { is_unsafe: u2, .. },
            ) => Type::Fn {
                params,
                ret,
                is_unsafe: u1 || u2,
            },
            (left, _) => left,
        }
    }
}
