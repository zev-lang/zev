use zev_diag::{codes, Span};
use zev_syntax::ast::*;

use crate::checker::Checker;
use crate::types::{FloatKind, FnParamSig, FnSig, IntKind, Target, Type};

impl<'a> Checker<'a> {
    pub(super) fn check_expr(&mut self, expr: &Expr, span: Span) -> Type {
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
                    if info.moved {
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
                            moved: false,
                            moved_places: std::collections::HashSet::new(),
                            region_origin: None,
                            borrow_source: None,
                            scope_depth: depth,
                        },
                    );
                }
                let closure_ret = ret
                    .as_ref()
                    .map(|r| self.resolve_type(r))
                    .unwrap_or(Type::Unknown);
                let saved_ret = std::mem::replace(&mut self.current_ret, closure_ret.clone());
                let saved_unsafe = std::mem::replace(&mut self.in_unsafe, false);
                let saved_closure = std::mem::replace(&mut self.in_closure, true);
                self.check_block(body);
                self.in_closure = saved_closure;
                self.in_unsafe = saved_unsafe;
                self.current_ret = saved_ret;
                self.env.pop_scope();
                Type::Fn {
                    params: param_tys,
                    ret: Box::new(closure_ret),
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
                    if then_ty != Type::Unknown && then_ty != Type::Never {
                        then_ty
                    } else {
                        else_ty
                    }
                } else {
                    Type::Unit
                }
            }
            Expr::Unary { op, expr } => {
                if op == "move" {
                    if let Some(root) = Self::place_root(expr) {
                        let ty = self.check_expr(expr, span);
                        if !self.is_type_copy(&ty) {
                            self.consume_move(root, span);
                        }
                        return ty;
                    }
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
                        if let Some(root) = Self::place_root(expr) {
                            if let Some(info) = self.env.lookup_var(root) {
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
                        let slice_str_eq = matches!(op.as_str(), "==" | "!=")
                            && matches!(
                                (&lt, &rt),
                                (Type::Slice(_), Type::Str)
                                    | (Type::Str, Type::Slice(_))
                                    | (Type::MutSlice(_), Type::Str)
                                    | (Type::Str, Type::MutSlice(_))
                            );
                        if !slice_str_eq && !lt.is_compatible_with(&rt) {
                            self.error(
                                codes::TYPE_MISMATCH,
                                span,
                                format!("cannot compare `{lt}` and `{rt}` with `{op}`"),
                            );
                        }
                        Type::Bool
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
                let _src_ty = self.check_expr(expr, span);
                let dst_ty = self.resolve_type(ty);
                if matches!(dst_ty, Type::RawPtr { .. }) && !self.in_unsafe {
                    self.error(
                        codes::UNSAFE_REQUIRED,
                        span,
                        "casting to a raw pointer requires an `unsafe` block",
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
                let err_can_carry = match &ty {
                    Type::ErrorUnion { err, .. } => self.can_carry_region(err),
                    Type::Option(_) => false,
                    _ => false,
                };
                if err_can_carry {
                    for origin in Self::collect_region_origins(inner, &ty, &self.env) {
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
                                    self.error(
                                        codes::TRY_OPERATOR_TYPE,
                                        span,
                                        format!("`?` error type `{err}` is incompatible with function error `{fn_err}`"),
                                    );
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
                if let Expr::Ident(ename) = obj.as_ref() {
                    if self.env.lookup_var(ename).is_none() {
                        if let Some(variants) = self.env.enums.get(ename) {
                            if variants.contains(name) {
                                return Type::Enum(ename.clone());
                            }
                            self.error(
                                codes::UNDEFINED_IDENT,
                                span,
                                format!("enum `{ename}` has no variant `{name}`"),
                            );
                            return Type::Unknown;
                        }
                    }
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
                    if let Some(info) = self.env.lookup_var(root) {
                        if info.moved_places.iter().any(|mp| Self::place_conflicts(mp, &full_key)) {
                            self.error(
                                codes::USE_AFTER_MOVE,
                                span,
                                format!("use of moved field `{full_key}`"),
                            );
                        }
                    }
                }
                if let Type::Tuple(items) = &obj_ty {
                    if let Ok(idx) = name.parse::<usize>() {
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

    fn check_call(
        &mut self,
        callee: &Expr,
        type_args: &[TypeArg],
        args: &[CallArg],
        span: Span,
    ) -> Type {
        // Check target isolation for @gpu functions
        if self.current_target != Target::Cpu {
            if let Expr::Field { obj, .. } = callee {
                if let Expr::Ident(mod_name) = obj.as_ref() {
                    if matches!(
                        mod_name.as_str(),
                        "io" | "fs" | "net" | "Arena" | "task" | "os" | "process" | "env" | "console" | "ffi"
                    ) {
                        self.error(
                            codes::TARGET_ISOLATION,
                            span,
                            format!(
                                "`{mod_name}` host API cannot be called inside `@{}` function",
                                match self.current_target {
                                    Target::Gpu => "gpu",
                                    Target::Cpu => "cpu",
                                }
                            ),
                        );
                    }
                }
            }
        }

        let sig = if let Expr::Ident(fname) = callee {
            if fname == "Some" || fname == "some" {
                if args.len() != 1 {
                    self.error(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("`{fname}` expects 1 argument, got {}", args.len()),
                    );
                }
                let inner = args
                    .first()
                    .map(|a| self.check_expr(&a.value, span))
                    .unwrap_or(Type::Unknown);
                return Type::Option(Box::new(inner));
            }
            if fname == "ok" {
                if args.len() != 1 {
                    self.error(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("`ok` expects 1 argument, got {}", args.len()),
                    );
                }
                let val_ty = args
                    .first()
                    .map(|a| self.check_expr(&a.value, span))
                    .unwrap_or(Type::Unknown);
                if let Type::ErrorUnion { ok, .. } = &self.current_ret {
                    if !val_ty.is_compatible_with(ok) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("`ok` value mismatch: expected `{ok}`, found `{val_ty}`"),
                        );
                    }
                    return self.current_ret.clone();
                }
                return Type::ErrorUnion {
                    ok: Box::new(val_ty),
                    err: Box::new(Type::Unknown),
                };
            }
            if fname == "err" {
                if args.len() != 1 {
                    self.error(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("`err` expects 1 argument, got {}", args.len()),
                    );
                }
                let err_ty = args
                    .first()
                    .map(|a| self.check_expr(&a.value, span))
                    .unwrap_or(Type::Unknown);
                if let Type::ErrorUnion { err, .. } = &self.current_ret {
                    if !err_ty.is_compatible_with(err) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("`err` value mismatch: expected `{err}`, found `{err_ty}`"),
                        );
                    }
                    return self.current_ret.clone();
                }
                return Type::ErrorUnion {
                    ok: Box::new(Type::Unknown),
                    err: Box::new(err_ty),
                };
            }
            if fname == "panic" {
                if args.len() != 1 {
                    self.error(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("`panic` expects 1 argument, got {}", args.len()),
                    );
                }
                if let Some(a) = args.first() {
                    let ty = self.check_expr(&a.value, span);
                    if ty != Type::Str && ty != Type::Unknown {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("`panic` expects `str`, found `{ty}`"),
                        );
                    }
                }
                return Type::Never;
            }
            if fname == "assert" {
                for a in args {
                    let ty = self.check_expr(&a.value, span);
                    if ty != Type::Bool && ty != Type::Unknown {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("`assert` expects `bool`, found `{ty}`"),
                        );
                    }
                }
                return Type::Unit;
            }
            if let Some(sig_found) = self.env.functions.get(fname).cloned() {
                Some(sig_found)
            } else {
                match self.check_expr(callee, span) {
                    Type::Fn { params, ret } => Some(FnSig {
                        target: Target::Cpu,
                        is_extern: false,
                        has_self: false,
                        params: params
                            .into_iter()
                            .map(|ty| FnParamSig {
                                intent: Intent::Borrow,
                                ty,
                            })
                            .collect(),
                        ret: *ret,
                    }),
                    _ => None,
                }
            }
        } else if let Expr::GenericRef { name: fname, args: gargs } = callee {
            if fname == "bitcast" {
                if !self.in_unsafe {
                    self.error(
                        codes::UNSAFE_REQUIRED,
                        span,
                        "`bitcast` requires an `unsafe` block",
                    );
                }
                if args.len() != 1 {
                    self.error(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("`bitcast` expects 1 argument, got {}", args.len()),
                    );
                }
                let src_ty = args
                    .first()
                    .map(|a| self.check_expr(&a.value, span))
                    .unwrap_or(Type::Unknown);
                let dst_ty = gargs
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.resolve_type(t)),
                        _ => None,
                    })
                    .unwrap_or(Type::Unknown);
                if let (Some(sb), Some(db)) = (type_bit_size(&src_ty), type_bit_size(&dst_ty)) {
                    if sb != db {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("`bitcast` size mismatch: `{src_ty}` ({sb} bits) vs `{dst_ty}` ({db} bits)"),
                        );
                    }
                }
                return dst_ty;
            }
            if fname == "try_cast" {
                for a in args {
                    self.check_expr(&a.value, span);
                }
                let ok_ty = gargs
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.resolve_type(t)),
                        _ => None,
                    })
                    .unwrap_or(Type::Unknown);
                return Type::ErrorUnion {
                    ok: Box::new(ok_ty),
                    err: Box::new(Type::named_struct("CastError")),
                };
            }
            if let Some(sig_found) = self.env.functions.get(fname).cloned() {
                Some(sig_found)
            } else {
                match self.check_expr(callee, span) {
                    Type::Fn { params, ret } => Some(FnSig {
                        target: Target::Cpu,
                        is_extern: false,
                        has_self: false,
                        params: params
                            .into_iter()
                            .map(|ty| FnParamSig {
                                intent: Intent::Borrow,
                                ty,
                            })
                            .collect(),
                        ret: *ret,
                    }),
                    _ => None,
                }
            }
        } else if let Expr::Field { obj, name } = callee {
            if let Expr::Ident(rname) = obj.as_ref() {
                if self.env.is_region_active(rname) && name == "alloc" {
                    for a in args {
                        self.check_expr(&a.value, span);
                    }
                    let elem_ty = type_args
                        .first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.resolve_type(t)),
                            _ => None,
                        })
                        .unwrap_or(Type::Unknown);
                    return Type::MutSlice(Box::new(elem_ty));
                }
            }
            if let Expr::Ident(m) = obj.as_ref() {
                if m == "Arena" && name == "new" {
                    for a in args {
                        self.check_expr(&a.value, span);
                    }
                    return Type::ErrorUnion {
                        ok: Box::new(Type::named_struct("Arena")),
                        err: Box::new(Type::named_struct("AllocError")),
                    };
                }
            }
            if let Expr::GenericRef { name: tn, args: ta } = obj.as_ref() {
                if (tn == "Slice" || tn == "MutSlice") && name == "from_raw" {
                    if !self.in_unsafe {
                        self.error(
                            codes::UNSAFE_REQUIRED,
                            span,
                            format!("`{tn}.from_raw` requires an `unsafe` block"),
                        );
                    }
                    if args.len() != 2 {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("`{tn}.from_raw` expects 2 arguments (ptr, len), got {}", args.len()),
                        );
                    }
                    for a in args {
                        self.check_expr(&a.value, span);
                    }
                    let elem_ty = match ta.first() {
                        Some(TypeArg::Type(t)) => self.resolve_type(t),
                        _ => Type::Unknown,
                    };
                    return if tn == "MutSlice" {
                        Type::MutSlice(Box::new(elem_ty))
                    } else {
                        Type::Slice(Box::new(elem_ty))
                    };
                }
                if tn == "Channel" && name == "new" {
                    let elem_ty = match ta.first() {
                        Some(TypeArg::Type(t)) => self.resolve_type(t),
                        _ => Type::Unknown,
                    };
                    if !self.is_type_send(&elem_ty) {
                        self.error(
                            codes::MEMORY_ESCAPE,
                            span,
                            format!("`Channel<{elem_ty}>` element type is not `Send` (contains raw pointer, mutable slice, or region view)"),
                        );
                    }
                    for a in args {
                        self.check_expr(&a.value, span);
                    }
                    return Type::Channel(Box::new(elem_ty));
                }
            }
            if name == "spawn" {
                if let Some(first_arg) = args.first() {
                    if let Expr::Closure { params, body, .. } = &first_arg.value {
                        let mut bound: std::collections::HashSet<String> =
                            params.iter().map(|p| p.name.clone()).collect();
                        let mut captured = Vec::new();
                        collect_free_idents_block(body, &mut bound, &mut captured);
                        for cname in captured {
                            if let Some(vinfo) = self.env.lookup_var(&cname) {
                                if vinfo.region_origin.is_some() || !self.is_type_send(&vinfo.ty) {
                                    self.error(
                                        codes::MEMORY_ESCAPE,
                                        span,
                                        format!("cannot capture `{cname}` (non-Send or region-bound) in `task.scope` spawn"),
                                    );
                                }
                            }
                        }
                    } else if let Some(vname) = Self::place_root(&first_arg.value) {
                        if let Some(vinfo) = self.env.lookup_var(vname) {
                            if vinfo.region_origin.is_some() || !self.is_type_send(&vinfo.ty) {
                                self.error(
                                    codes::MEMORY_ESCAPE,
                                    span,
                                    format!("cannot pass `{vname}` (non-Send or region-bound) to `task.scope` spawn"),
                                );
                            }
                        }
                    }
                }
            }
            if let Expr::Ident(rname) = obj.as_ref() {
                if self.env.is_region_active(rname) && name == "alloc" {
                    for a in args {
                        self.check_expr(&a.value, span);
                    }
                    let elem_ty = type_args
                        .first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.resolve_type(t)),
                            _ => None,
                        })
                        .unwrap_or(Type::Unknown);
                    return Type::MutSlice(Box::new(elem_ty));
                }
            }
            if let Expr::Ident(m) = obj.as_ref() {
                if m == "pkg" && matches!(name.as_str(), "name" | "version" | "module" | "target") {
                    if !args.is_empty() {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("`pkg.{name}` takes 0 arguments, got {}", args.len()),
                        );
                    }
                    return Type::Str;
                }
                if m == "gpu" && name == "launch" {
                    for a in args {
                        self.check_expr(&a.value, span);
                    }
                    if matches!(
                        &self.current_ret,
                        Type::ErrorUnion { err, .. } if matches!(err.as_ref(), Type::Struct { name: en, .. } if en == "DeviceError")
                    ) {
                        return Type::ErrorUnion {
                            ok: Box::new(Type::Unit),
                            err: Box::new(Type::named_struct("DeviceError")),
                        };
                    }
                    return Type::Unit;
                }
                if m == "task" && name == "scope" {
                    for a in args {
                        if let Expr::Closure { params, body, .. } = &a.value {
                            self.env.push_scope();
                            let depth = self.env.scope_depth();
                            for p in params {
                                self.env.define_var(
                                    p.name.clone(),
                                    crate::env::VarInfo {
                                        ty: Type::Unknown,
                                        is_mut: p.intent == Intent::Mut,
                                        moved: false,
                                        moved_places: std::collections::HashSet::new(),
                                        region_origin: None,
                                        borrow_source: None,
                                        scope_depth: depth,
                                    },
                                );
                            }
                            self.check_block(body);
                            self.env.pop_scope();
                        } else {
                            self.check_expr(&a.value, span);
                        }
                    }
                    if let Type::ErrorUnion { err, .. } = &self.current_ret {
                        return Type::ErrorUnion {
                            ok: Box::new(Type::Unit),
                            err: err.clone(),
                        };
                    }
                    return Type::Unit;
                }
            }
            if let Expr::Ident(ename) | Expr::GenericRef { name: ename, .. } = obj.as_ref() {
                if self.env.lookup_var(ename).is_none() {
                    if let Some(variants) = self.env.enums.get(ename).cloned() {
                        if variants.contains(name) {
                            for a in args {
                                self.check_expr(&a.value, span);
                            }
                            if ename == "Option" {
                                let inner = args
                                    .first()
                                    .map(|a| self.check_expr(&a.value, span))
                                    .unwrap_or(Type::Unknown);
                                return Type::Option(Box::new(inner));
                            }
                            return Type::Enum(ename.clone());
                        } else if !self.env.methods.contains_key(&(ename.clone(), name.clone())) {
                            self.error(
                                codes::UNDEFINED_IDENT,
                                span,
                                format!("enum `{ename}` has no variant `{name}`"),
                            );
                            for a in args {
                                self.check_expr(&a.value, span);
                            }
                            return Type::Enum(ename.clone());
                        }
                    }
                }
            }
            let static_struct_name = match obj.as_ref() {
                Expr::SelfType => self.current_impl_type.clone(),
                Expr::Ident(sname)
                    if self.env.lookup_var(sname).is_none()
                        && (self.env.structs.contains_key(sname)
                            || self.env.enums.contains_key(sname)) =>
                {
                    Some(sname.clone())
                }
                Expr::GenericRef { name: sname, .. }
                    if self.env.structs.contains_key(sname)
                        || self.env.enums.contains_key(sname) =>
                {
                    Some(sname.clone())
                }
                _ => None,
            };
            if let Some(sname) = static_struct_name {
                if let Some(msig) = self.env.methods.get(&(sname.clone(), name.clone())).cloned() {
                    Some(msig)
                } else {
                    self.error(
                        codes::UNDEFINED_IDENT,
                        span,
                        format!("no static method `{name}` found on struct `{sname}`"),
                    );
                    None
                }
            } else {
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
                if let Type::Channel(elem_ty) = &obj_ty {
                for a in args {
                    self.check_expr(&a.value, span);
                }
                return match name.as_str() {
                    "recv" | "try_recv" => Type::Option(elem_ty.clone()),
                    "try_send" => Type::Bool,
                    "send" | "close" => Type::Unit,
                    _ => Type::Unknown,
                };
            }
            if name == "alloc" && args.len() == 1 && !type_args.is_empty() {
                if let Expr::Ident(m) = obj.as_ref() {
                    if !self.env.is_region_active(m) {
                        self.check_expr(&args[0].value, span);
                        let elem_ty = type_args
                            .first()
                            .and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.resolve_type(t)),
                                _ => None,
                            })
                            .unwrap_or(Type::Unknown);
                        return Type::DeviceSlice(Box::new(elem_ty));
                    }
                }
            }
            if name == "upload" && args.len() == 1 {
                let arg_ty = self.check_expr(&args[0].value, span);
                let elem_ty = match arg_ty {
                    Type::Slice(t) | Type::MutSlice(t) | Type::DeviceSlice(t) => *t,
                    _ => Type::Unknown,
                };
                let ok_ty = Type::DeviceSlice(Box::new(elem_ty));
                if matches!(
                    &self.current_ret,
                    Type::ErrorUnion { err, .. } if matches!(err.as_ref(), Type::Struct { name: en, .. } if en == "DeviceError")
                ) {
                    return Type::ErrorUnion {
                        ok: Box::new(ok_ty),
                        err: Box::new(Type::named_struct("DeviceError")),
                    };
                }
                return ok_ty;
            }
            if name == "download" {
                for a in args {
                    self.check_expr(&a.value, span);
                }
                let elem_ty = match &obj_ty {
                    Type::DeviceSlice(t) | Type::Slice(t) | Type::MutSlice(t) => (**t).clone(),
                    _ => Type::Unknown,
                };
                let ok_ty = Type::Slice(Box::new(elem_ty));
                if matches!(
                    &self.current_ret,
                    Type::ErrorUnion { err, .. } if matches!(err.as_ref(), Type::Struct { name: en, .. } if en == "DeviceError")
                ) {
                    return Type::ErrorUnion {
                        ok: Box::new(ok_ty),
                        err: Box::new(Type::named_struct("DeviceError")),
                    };
                }
                return ok_ty;
            }
            if name == "as_bytes" && args.is_empty() && matches!(obj_ty, Type::Str | Type::Unknown) {
                return Type::Slice(Box::new(Type::Int(IntKind::U8)));
            }
            if matches!(
                name.as_str(),
                "wrapping_add"
                    | "wrapping_sub"
                    | "wrapping_mul"
                    | "saturating_add"
                    | "saturating_sub"
                    | "saturating_mul"
                    | "checked_add"
                    | "checked_sub"
                    | "checked_mul"
            ) && args.len() == 1
                && (obj_ty.is_int() || obj_ty == Type::Unknown)
            {
                let rhs_ty = self.check_expr(&args[0].value, span);
                if !rhs_ty.is_compatible_with(&obj_ty) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("`{name}` argument mismatch: expected `{obj_ty}`, found `{rhs_ty}`"),
                    );
                }
                let base_ty = if obj_ty == Type::IntLit && rhs_ty != Type::IntLit && rhs_ty != Type::Unknown {
                    rhs_ty
                } else {
                    obj_ty
                };
                if name.starts_with("checked_") {
                    return Type::Option(Box::new(base_ty));
                }
                return base_ty;
            }
            let sname_opt = match &obj_ty {
                Type::Struct { name: sname, .. } => Some(sname.clone()),
                Type::String if self.env.structs.contains_key("String") => Some("String".to_string()),
                _ => None,
            };
            if let Some(sname) = sname_opt {
                if let Some(msig) = self.env.methods.get(&(sname.clone(), name.clone())).cloned() {
                    Some(msig)
                } else if let Some(Type::Fn { params, ret }) = self
                    .env
                    .structs
                    .get(&sname)
                    .and_then(|s| s.fields.get(name))
                    .cloned()
                {
                    Some(FnSig {
                        target: Target::Cpu,
                        is_extern: false,
                        has_self: false,
                        params: params
                            .into_iter()
                            .map(|ty| FnParamSig {
                                intent: Intent::Borrow,
                                ty,
                            })
                            .collect(),
                        ret: *ret,
                    })
                } else {
                    self.error(
                        codes::UNDEFINED_IDENT,
                        span,
                        format!("no method `{name}` found on struct `{sname}`"),
                    );
                    None
                }
            } else if let Expr::Ident(m) = obj.as_ref() {
                if self.env.imported_modules.contains(m)
                    && self.env.lookup_var(m).is_none()
                    && !self.env.structs.contains_key(m)
                    && !self.env.enums.contains_key(m)
                {
                    if let Some((msig, is_pub)) =
                        self.env.module_functions.get(&(m.clone(), name.clone())).cloned()
                    {
                        if !is_pub {
                            self.error(
                                codes::UNDEFINED_IDENT,
                                span,
                                format!("function `{name}` in module `{m}` is private"),
                            );
                        }
                        Some(msig)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
            }
        } else {
            match self.check_expr(callee, span) {
                Type::Fn { params, ret } => Some(FnSig {
                    target: Target::Cpu,
                    is_extern: false,
                    has_self: false,
                    params: params
                        .into_iter()
                        .map(|ty| FnParamSig {
                            intent: Intent::Borrow,
                            ty,
                        })
                        .collect(),
                    ret: *ret,
                }),
                _ => None,
            }
        };

        if let Some(fn_sig) = &sig {
            let expected_args = fn_sig.params.len().saturating_sub(if fn_sig.has_self { 1 } else { 0 });
            if args.len() != expected_args {
                self.error(
                    codes::TYPE_MISMATCH,
                    span,
                    format!("expected {expected_args} argument(s), found {}", args.len()),
                );
            }
            if fn_sig.is_extern && !self.in_unsafe {
                let diag = self
                    .diag(
                        codes::UNSAFE_REQUIRED,
                        span,
                        "calling an `extern \"c\"` function requires an `unsafe` block",
                    )
                    .with_hint("wrap the FFI call in `unsafe { ... }`");
                self.diagnostics.push(diag);
            }
            if self.current_target != Target::Cpu && fn_sig.target == Target::Cpu {
                self.error(
                    codes::TARGET_ISOLATION,
                    span,
                    "cannot call `@cpu` function from device kernel",
                );
            }
            if self.current_target == Target::Cpu && fn_sig.target == Target::Gpu {
                self.error(
                    codes::TARGET_ISOLATION,
                    span,
                    "cannot call `@gpu` kernel directly from `@cpu`; use `gpu.launch`",
                );
            }
        }

        let mut arg_types: Vec<Type> = Vec::with_capacity(args.len());
        let mut subst_map: std::collections::HashMap<String, Type> = std::collections::HashMap::new();
        let (fn_name_opt, eff_type_args): (Option<&str>, Vec<TypeArg>) = match callee {
            Expr::Ident(fname) => (Some(fname.as_str()), type_args.to_vec()),
            Expr::GenericRef { name: fname, args: gargs } => (Some(fname.as_str()), gargs.clone()),
            Expr::Field { obj, name: mname } => {
                if mname == "drop" {
                    self.error(
                        codes::MUTATION_ERROR,
                        span,
                        "explicit calls to `.drop()` are forbidden; values are dropped automatically at scope exit",
                    );
                }
                // Seed generic struct type arguments from receiver if available
                let recv_ty = self.check_expr(obj, span);
                if let Type::Struct { name: sname, type_args: s_targs, .. } = recv_ty {
                    if let Some(sinfo) = self.env.structs.get(&sname) {
                        for (gname, targ) in sinfo.generics.iter().zip(s_targs.iter()) {
                            subst_map.insert(gname.clone(), targ.clone());
                        }
                    }
                }
                (Some(mname.as_str()), type_args.to_vec())
            }
            _ => (None, Vec::new()),
        };
        if let Some(fname) = fn_name_opt {
            if let Some(gnames) = self.fn_generic_params.get(fname).cloned() {
                for (gname, targ) in gnames.iter().zip(eff_type_args.iter()) {
                    if let TypeArg::Type(texpr) = targ {
                        subst_map.insert(gname.clone(), self.resolve_type(texpr));
                    }
                }
            }
        }
        let mut mut_borrowed: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut borrowed: std::collections::HashSet<String> = std::collections::HashSet::new();
        if let (Some(fn_sig), Expr::Field { obj, .. }) = (&sig, callee) {
            if let Some(obj_root) = Self::place_root(obj) {
                if let Some(obj_info) = self.env.lookup_var(obj_root) {
                    let obj_depth = obj_info.scope_depth;
                    for arg in args {
                        if arg.intent == Intent::Move {
                            for origin in Self::collect_region_origins(&arg.value, &Type::Unknown, &self.env) {
                                if let Some(r_depth) = self.env.region_depth(&origin) {
                                    if obj_depth < r_depth {
                                        self.error(
                                            codes::MEMORY_ESCAPE,
                                            span,
                                            format!("cannot store value from region `{origin}` into outer `{obj_root}`"),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if fn_sig.has_self {
                if let Some(self_param) = fn_sig.params.first() {
                    if let Some(pkey) = Self::place_key(obj) {
                        match self_param.intent {
                            Intent::Mut => {
                                if let Some(name) = Self::place_root(obj) {
                                    if let Some(info) = self.env.lookup_var(name) {
                                        if !info.is_mut {
                                            let diag = self
                                                .diag(
                                                    codes::MUTATION_ERROR,
                                                    span,
                                                    format!("cannot call `mut self` method on immutable `let` variable `{name}`"),
                                                )
                                                .with_hint(format!("declare `{name}` with `var` instead of `let`"))
                                                .with_patch("replace_keyword", format!("var {name}"));
                                            self.diagnostics.push(diag);
                                        }
                                        if let Some(borrower) = self.env.active_borrower(name) {
                                            self.error(
                                                codes::MUTATION_ERROR,
                                                span,
                                                format!("cannot mutate `{name}` while borrowed by `{borrower}`"),
                                            );
                                        }
                                    }
                                }
                                mut_borrowed.insert(pkey);
                            }
                            Intent::Move => {
                                if let Some(name) = Self::place_root(obj) {
                                    if !self.is_type_copy(&self_param.ty) {
                                        self.consume_move_place(obj, span);
                                    }
                                    let _ = name;
                                }
                                mut_borrowed.insert(pkey);
                            }
                            Intent::Borrow => {
                                borrowed.insert(pkey);
                            }
                        }
                    }
                }
            }
        }
        for (i, arg) in args.iter().enumerate() {
            if let Some(pkey) = Self::place_key(&arg.value) {
                let conflicts_mut = mut_borrowed.iter().any(|m| Self::place_conflicts(m, &pkey));
                let conflicts_shared = borrowed.iter().any(|b| Self::place_conflicts(b, &pkey));
                if arg.intent == Intent::Mut {
                    if conflicts_mut || conflicts_shared {
                        self.error(
                            codes::MUTATION_ERROR,
                            span,
                            format!(
                                "cannot pass `{pkey}` as `mut` while it is already borrowed in this call"
                            ),
                        );
                    }
                    mut_borrowed.insert(pkey);
                } else if arg.intent == Intent::Move {
                    if conflicts_mut || conflicts_shared {
                        self.error(
                            codes::USE_AFTER_MOVE,
                            span,
                            format!(
                                "cannot `move {pkey}` while it is borrowed in the same call"
                            ),
                        );
                    }
                    mut_borrowed.insert(pkey);
                } else {
                    if conflicts_mut {
                        self.error(
                            codes::MUTATION_ERROR,
                            span,
                            format!(
                                "cannot borrow `{pkey}` while it is mutably borrowed in this call"
                            ),
                        );
                    }
                    borrowed.insert(pkey);
                }
            }
            // Check mutability if passing `mut <place>`
            if arg.intent == Intent::Mut {
                if let Some(name) = Self::place_root(&arg.value) {
                    if let Some(info) = self.env.lookup_var(name) {
                        let allow_mut_slice = matches!(arg.value, Expr::Index { .. })
                            && matches!(info.ty, Type::MutSlice(_) | Type::DeviceSlice(_));
                        if !info.is_mut && !allow_mut_slice {
                            let diag = self
                                .diag(
                                    codes::MUTATION_ERROR,
                                    span,
                                    format!("cannot pass immutable `let` variable `{name}` as `mut`"),
                                )
                                .with_hint(format!("declare `{name}` with `var` instead of `let`"))
                                .with_patch("replace_keyword", format!("var {name}"));
                            self.diagnostics.push(diag);
                        }
                        if let Some(borrower) = self.env.active_borrower(name) {
                            self.error(
                                codes::MUTATION_ERROR,
                                span,
                                format!("cannot pass `{name}` as `mut` while borrowed by `{borrower}`"),
                            );
                        }
                    }
                }
            }

            // Check call-site intent against known function signature
            if let Some(fn_sig) = &sig {
                let param_idx = if fn_sig.has_self { i + 1 } else { i };
                if let Some(param_sig) = fn_sig.params.get(param_idx) {
                    if arg.intent != param_sig.intent {
                        let patch_code = match (&arg.value, param_sig.intent) {
                            (Expr::Ident(n), Intent::Mut) => format!("mut {n}"),
                            (Expr::Ident(n), Intent::Move) => format!("move {n}"),
                            (Expr::Ident(n), Intent::Borrow) => n.clone(),
                            _ => intent_str(param_sig.intent).to_string(),
                        };
                        let diag = self
                            .diag(
                                codes::INTENT_MISMATCH,
                                span,
                                format!(
                                    "call-site intent mismatch for argument {}: expected `{}`, found `{}`",
                                    i + 1,
                                    intent_str(param_sig.intent),
                                    intent_str(arg.intent),
                                ),
                            )
                            .with_patch("update_intent", patch_code);
                        self.diagnostics.push(diag);
                    }
                }
            }

            let arg_ty = if arg.intent == Intent::Move {
                let ty = self.check_expr(&arg.value, span);
                if !self.is_type_copy(&ty) {
                    self.consume_move_place(&arg.value, span);
                }
                ty
            } else {
                self.check_expr(&arg.value, span)
            };

            if let Some(fn_sig) = &sig {
                if fn_sig.target != Target::Cpu
                    && matches!(
                        arg_ty,
                        Type::Slice(_)
                            | Type::MutSlice(_)
                            | Type::RawPtr { .. }
                            | Type::View { .. }
                    )
                {
                    self.error(
                        codes::TARGET_ISOLATION,
                        span,
                        format!(
                            "host type `{arg_ty}` cannot be passed to device kernel; use `DeviceSlice`"
                        ),
                    );
                }
                let param_idx = if fn_sig.has_self { i + 1 } else { i };
                if let Some(param_sig) = fn_sig.params.get(param_idx) {
                    unify_generic_ty(&param_sig.ty, &arg_ty, &mut subst_map);
                    let expected_ty = subst_type_map(&param_sig.ty, &subst_map);
                    if !arg_ty.is_compatible_with(&expected_ty) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!(
                                "argument {} type mismatch: expected `{expected_ty}`, found `{arg_ty}`",
                                i + 1,
                            ),
                        );
                    }
                }
            }
            arg_types.push(arg_ty);
        }

        if let Some(fname) = fn_name_opt {
            if let Some(bounds_list) = self.fn_generic_bounds.get(fname).cloned() {
                for (gname, bounds) in bounds_list {
                    if let Some(concrete_ty) = subst_map.get(&gname) {
                        if let Type::GenericParam(caller_g) = concrete_ty {
                            let caller_bounds = self
                                .current_fn_generics
                                .get(caller_g)
                                .cloned()
                                .unwrap_or_default();
                            for bound in bounds {
                                if !caller_bounds.contains(&bound) {
                                    self.error(
                                        codes::TRAIT_BOUND_NOT_SATISFIED,
                                        span,
                                        format!(
                                            "generic type `{caller_g}` does not satisfy required trait bound `{bound}`"
                                        ),
                                    );
                                }
                            }
                        } else if let Some(cname) = concrete_ty.trait_impl_name() {
                            for bound in bounds {
                                if !self.impl_traits.contains(&(cname.clone(), bound.clone())) {
                                    self.error(
                                        codes::TRAIT_BOUND_NOT_SATISFIED,
                                        span,
                                        format!(
                                            "type `{cname}` does not implement required trait `{bound}`"
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        sig.map(|s| subst_type_map(&s.ret, &subst_map))
            .unwrap_or(Type::Unknown)
    }

    fn unwrap_place_expr(expr: &Expr) -> &Expr {
        match expr {
            Expr::Unary { op, expr: inner } if op == "mut" => Self::unwrap_place_expr(inner),
            Expr::Block(b) if b.stmts.len() == 1 => {
                if let Stmt::Expr(inner, _) = &b.stmts[0] {
                    Self::unwrap_place_expr(inner)
                } else {
                    expr
                }
            }
            _ => expr,
        }
    }

    pub(super) fn place_root(expr: &Expr) -> Option<&str> {
        match Self::unwrap_place_expr(expr) {
            Expr::Ident(n) => Some(n.as_str()),
            Expr::SelfVal => Some("self"),
            Expr::Field { obj, .. } | Expr::Index { obj, .. } => Self::place_root(obj),
            _ => None,
        }
    }

    pub(super) fn place_key(expr: &Expr) -> Option<String> {
        match Self::unwrap_place_expr(expr) {
            Expr::Ident(n) => Some(n.clone()),
            Expr::SelfVal => Some("self".to_string()),
            Expr::Field { obj, name } => Self::place_key(obj).map(|p| format!("{p}.{name}")),
            Expr::Index { obj, index } => Self::place_key(obj).map(|p| {
                if let Expr::Int(lit) = Self::unwrap_place_expr(index) {
                    format!("{p}[{lit}]")
                } else {
                    format!("{p}[]")
                }
            }),
            _ => None,
        }
    }

    pub(super) fn place_conflicts(a: &str, b: &str) -> bool {
        if a == b {
            return true;
        }
        let is_prefix = |p: &str, full: &str| {
            full.strip_prefix(p)
                .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
        };
        if is_prefix(a, b) || is_prefix(b, a) {
            return true;
        }
        // Handle dynamic index wildcard `arr[]` vs literal index `arr[0]`
        if let (Some((pa, ra)), Some((pb, rb))) = (a.split_once('['), b.split_once('[')) {
            if pa == pb {
                let ia = ra.split(']').next().unwrap_or("");
                let ib = rb.split(']').next().unwrap_or("");
                if ia.is_empty() || ib.is_empty() {
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn consume_expr_moves(&mut self, expr: &Expr, val_ty: &Type, span: Span) {
        if self.is_type_copy(val_ty) {
            return;
        }
        match Self::unwrap_place_expr(expr) {
            Expr::Ident(_) | Expr::Field { .. } | Expr::Index { .. } => {
                self.consume_move_place(expr, span);
            }
            Expr::Block(b) => {
                if let Some(Stmt::Expr(tail, _)) = b.stmts.last() {
                    self.consume_expr_moves(tail, val_ty, span);
                }
            }
            Expr::If {
                then_block,
                else_expr,
                ..
            } => {
                if let Some(Stmt::Expr(tail, _)) = then_block.stmts.last() {
                    self.consume_expr_moves(tail, val_ty, span);
                }
                if let Some(eb) = else_expr {
                    self.consume_expr_moves(eb, val_ty, span);
                }
            }
            Expr::Match { arms, .. } => {
                for arm in arms {
                    match &arm.body {
                        MatchBody::Expr(e) => self.consume_expr_moves(e, val_ty, span),
                        MatchBody::Block(b) => {
                            if let Some(Stmt::Expr(tail, _)) = b.stmts.last() {
                                self.consume_expr_moves(tail, val_ty, span);
                            }
                        }
                    }
                }
            }
            Expr::Tuple(items) | Expr::Array(items) => {
                for it in items {
                    self.consume_move_place(it, span);
                }
            }
            Expr::StructLit { fields, .. } => {
                for (_, fval) in fields {
                    self.consume_move_place(fval, span);
                }
            }
            _ => {}
        }
    }

    pub(super) fn consume_move_place(&mut self, expr: &Expr, span: Span) {
        let unwrapped = Self::unwrap_place_expr(expr);
        if matches!(unwrapped, Expr::Ident(_)) {
            if let Some(root) = Self::place_root(unwrapped) {
                self.consume_move(root, span);
            }
            return;
        }
        if let Expr::Index { obj, .. } = unwrapped {
            let obj_ty = self.check_expr(obj, span);
            if matches!(obj_ty, Type::RawPtr { .. }) {
                return;
            }
        }
        let (Some(root), Some(pkey)) = (Self::place_root(unwrapped), Self::place_key(unwrapped)) else {
            return;
        };
        if let Some(borrower) = self.env.active_borrower(root).map(str::to_string) {
            self.error(
                codes::MUTATION_ERROR,
                span,
                format!("cannot move `{pkey}` while `{root}` is borrowed by `{borrower}`"),
            );
        }
        let loop_depth = self.loop_entry_depth;
        if let Some(info) = self.env.lookup_var_mut(root) {
            let already_moved =
                info.moved || info.moved_places.iter().any(|mp| Self::place_conflicts(mp, &pkey));
            if already_moved {
                self.error(
                    codes::USE_AFTER_MOVE,
                    span,
                    format!("cannot move `{pkey}`: value was already moved"),
                );
            } else {
                info.moved_places.insert(pkey.clone());
                if let Some(ld) = loop_depth {
                    if info.scope_depth <= ld {
                        self.error(
                            codes::USE_AFTER_MOVE,
                            span,
                            format!("cannot move outer place `{pkey}` inside a loop"),
                        );
                    }
                }
            }
        }
    }

    pub(super) fn consume_move(&mut self, name: &str, span: Span) -> Type {
        if let Some(borrower) = self.env.active_borrower(name).map(str::to_string) {
            self.error(
                codes::MUTATION_ERROR,
                span,
                format!("cannot move `{name}` while borrowed by `{borrower}`"),
            );
        }
        let loop_depth = self.loop_entry_depth;
        let is_copy_var = self
            .env
            .lookup_var(name)
            .map(|i| self.is_type_copy(&i.ty))
            .unwrap_or(false);
        if let Some(info) = self.env.lookup_var_mut(name) {
            let ty = info.ty.clone();
            let scope_depth = info.scope_depth;
            let already_moved = info.moved || !info.moved_places.is_empty();
            if !already_moved && !is_copy_var {
                info.moved = true;
            }
            if already_moved {
                self.error(
                    codes::USE_AFTER_MOVE,
                    span,
                    format!("cannot move `{name}`: value was already moved"),
                );
            } else if let Some(ld) = loop_depth {
                if scope_depth <= ld && !is_copy_var {
                    self.error(
                        codes::USE_AFTER_MOVE,
                        span,
                        format!("cannot move outer variable `{name}` inside a loop"),
                    );
                }
            }
            return ty;
        }
        Type::Unknown
    }
}

pub(super) fn collect_free_idents_block(
    block: &Block,
    bound: &mut std::collections::HashSet<String>,
    out: &mut Vec<String>,
) {
    for s in &block.stmts {
        match s {
            Stmt::Binding {
                pattern, value, ..
            } => {
                collect_free_idents_expr(value, bound, out);
                collect_pattern_bound(pattern, bound);
            }
            Stmt::Assign { target, value, .. } => {
                collect_free_idents_expr(target, bound, out);
                collect_free_idents_expr(value, bound, out);
            }
            Stmt::Return(Some(e), _) | Stmt::Defer(e, _) | Stmt::Expr(e, _) => {
                collect_free_idents_expr(e, bound, out);
            }
            Stmt::If {
                cond,
                then_block,
                else_branch,
                ..
            } => {
                collect_free_idents_expr(cond, bound, out);
                collect_free_idents_block(then_block, bound, out);
                if let Some(eb) = else_branch {
                    let b = Block {
                        stmts: vec![eb.as_ref().clone()],
                        span: block.span,
                    };
                    collect_free_idents_block(&b, bound, out);
                }
            }
            Stmt::While { cond, body, .. } => {
                collect_free_idents_expr(cond, bound, out);
                collect_free_idents_block(body, bound, out);
            }
            Stmt::For {
                var_name,
                iter,
                body,
                ..
            } => {
                collect_free_idents_expr(iter, bound, out);
                bound.insert(var_name.clone());
                collect_free_idents_block(body, bound, out);
            }
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                collect_free_idents_expr(scrutinee, bound, out);
                for arm in arms {
                    let mut arm_bound = bound.clone();
                    collect_pattern_bound(&arm.pattern, &mut arm_bound);
                    match &arm.body {
                        MatchBody::Expr(e) => collect_free_idents_expr(e, &mut arm_bound, out),
                        MatchBody::Block(b) => collect_free_idents_block(b, &mut arm_bound, out),
                    }
                }
            }
            Stmt::Loop { body, .. } | Stmt::Unsafe { body, .. } => {
                collect_free_idents_block(body, bound, out);
            }
            Stmt::Region { name, init, body, .. } => {
                collect_free_idents_expr(init, bound, out);
                bound.insert(name.clone());
                collect_free_idents_block(body, bound, out);
            }
            _ => {}
        }
    }
}

fn collect_pattern_bound(pat: &Pattern, bound: &mut std::collections::HashSet<String>) {
    match pat {
        Pattern::Ident(n) => {
            bound.insert(n.clone());
        }
        Pattern::Tuple(pats) | Pattern::Variant { args: pats, .. } => {
            for p in pats {
                collect_pattern_bound(p, bound);
            }
        }
        Pattern::Wildcard => {}
    }
}

fn collect_free_idents_expr(
    expr: &Expr,
    bound: &mut std::collections::HashSet<String>,
    out: &mut Vec<String>,
) {
    match expr {
        Expr::Ident(n) => {
            if !bound.contains(n) && !out.contains(n) {
                out.push(n.clone());
            }
        }
        Expr::Binary { left, right, .. } => {
            collect_free_idents_expr(left, bound, out);
            collect_free_idents_expr(right, bound, out);
        }
        Expr::Unary { expr: inner, .. }
        | Expr::Cast { expr: inner, .. }
        | Expr::Try(inner)
        | Expr::Field { obj: inner, .. } => collect_free_idents_expr(inner, bound, out),
        Expr::Index { obj, index } => {
            collect_free_idents_expr(obj, bound, out);
            collect_free_idents_expr(index, bound, out);
        }
        Expr::Range { start, end, .. } => {
            collect_free_idents_expr(start, bound, out);
            collect_free_idents_expr(end, bound, out);
        }
        Expr::Call { callee, args, .. } => {
            collect_free_idents_expr(callee, bound, out);
            for a in args {
                collect_free_idents_expr(&a.value, bound, out);
            }
        }
        Expr::Tuple(items) | Expr::Array(items) => {
            for it in items {
                collect_free_idents_expr(it, bound, out);
            }
        }
        Expr::StructLit { fields, .. } => {
            for (_, v) in fields {
                collect_free_idents_expr(v, bound, out);
            }
        }
        Expr::Block(b) => collect_free_idents_block(b, bound, out),
        Expr::If {
            cond,
            then_block,
            else_expr,
        } => {
            collect_free_idents_expr(cond, bound, out);
            collect_free_idents_block(then_block, bound, out);
            if let Some(eb) = else_expr {
                collect_free_idents_expr(eb, bound, out);
            }
        }
        Expr::Match { scrutinee, arms } => {
            collect_free_idents_expr(scrutinee, bound, out);
            for arm in arms {
                let mut arm_bound = bound.clone();
                collect_pattern_bound(&arm.pattern, &mut arm_bound);
                match &arm.body {
                    MatchBody::Expr(e) => collect_free_idents_expr(e, &mut arm_bound, out),
                    MatchBody::Block(b) => collect_free_idents_block(b, &mut arm_bound, out),
                }
            }
        }
        Expr::Closure { params, body, .. } => {
            let mut inner_bound = bound.clone();
            for p in params {
                inner_bound.insert(p.name.clone());
            }
            collect_free_idents_block(body, &mut inner_bound, out);
        }
        Expr::FString(parts) => {
            for part in parts {
                if let FStringPart::Expr(e) = part {
                    collect_free_idents_expr(e, bound, out);
                }
            }
        }
        _ => {}
    }
}

fn unify_generic_ty(
    param_ty: &Type,
    arg_ty: &Type,
    subst: &mut std::collections::HashMap<String, Type>,
) {
    if *arg_ty == Type::Unknown {
        return;
    }
    match (param_ty, arg_ty) {
        (Type::GenericParam(g), concrete) => {
            subst.entry(g.clone()).or_insert_with(|| concrete.clone());
        }
        (
            Type::Struct {
                name: a,
                type_args: pa,
                ..
            },
            Type::Struct {
                name: b,
                type_args: aa,
                ..
            },
        ) if a == b => {
            for (p, x) in pa.iter().zip(aa.iter()) {
                unify_generic_ty(p, x, subst);
            }
        }
        (Type::Tuple(pa), Type::Tuple(aa)) => {
            for (p, x) in pa.iter().zip(aa.iter()) {
                unify_generic_ty(p, x, subst);
            }
        }
        (Type::Array(p), Type::Array(x))
        | (Type::Slice(p), Type::Slice(x))
        | (Type::MutSlice(p), Type::MutSlice(x))
        | (Type::MutSlice(p), Type::Slice(x))
        | (Type::Slice(p), Type::MutSlice(x))
        | (Type::Option(p), Type::Option(x))
        | (Type::Channel(p), Type::Channel(x))
        | (Type::DeviceSlice(p), Type::DeviceSlice(x)) => unify_generic_ty(p, x, subst),
        (
            Type::ErrorUnion { ok: po, err: pe },
            Type::ErrorUnion { ok: ao, err: ae },
        ) => {
            unify_generic_ty(po, ao, subst);
            unify_generic_ty(pe, ae, subst);
        }
        (
            Type::Fn {
                params: pp,
                ret: pr,
            },
            Type::Fn {
                params: ap,
                ret: ar,
            },
        ) => {
            for (p, x) in pp.iter().zip(ap.iter()) {
                unify_generic_ty(p, x, subst);
            }
            unify_generic_ty(pr, ar, subst);
        }
        _ => {}
    }
}

fn subst_type_map(ty: &Type, subst: &std::collections::HashMap<String, Type>) -> Type {
    if subst.is_empty() {
        return ty.clone();
    }
    let names: Vec<String> = subst.keys().cloned().collect();
    let args: Vec<Type> = names.iter().map(|n| subst[n].clone()).collect();
    ty.subst_generics(&names, &args)
}

fn type_bit_size(ty: &Type) -> Option<usize> {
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

fn intent_str(intent: Intent) -> &'static str {
    match intent {
        Intent::Borrow => "borrow",
        Intent::Mut => "mut",
        Intent::Move => "move",
    }
}
