use zev_diag::{codes, Span};
use zev_syntax::ast::*;

use super::moves::collect_free_idents_block;
use super::type_bit_size;
use crate::checker::Checker;
use crate::types::{FnParamSig, FnSig, IntKind, Target, Type};

impl<'a> Checker<'a> {
    pub(super) fn check_call(
        &mut self,
        callee: &Expr,
        type_args: &[TypeArg],
        args: &[CallArg],
        span: Span,
    ) -> Type {
        // Check target isolation for @gpu functions
        if self.current_target != Target::Cpu
            && let Expr::Field { obj, .. } = callee
                && let Expr::Ident(mod_name) = obj.as_ref()
                    && matches!(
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
                let ctx_ret = self.expected_type.clone().unwrap_or_else(|| self.current_ret.clone());
                if let Type::ErrorUnion { ok, .. } = &ctx_ret {
                    if !val_ty.is_compatible_with(ok) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("`ok` value mismatch: expected `{ok}`, found `{val_ty}`"),
                        );
                    }
                    return ctx_ret;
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
                let ctx_ret = self.expected_type.clone().unwrap_or_else(|| self.current_ret.clone());
                if let Type::ErrorUnion { err, .. } = &ctx_ret {
                    if !err_ty.is_compatible_with(err) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("`err` value mismatch: expected `{err}`, found `{err_ty}`"),
                        );
                    }
                    return ctx_ret;
                }
                return Type::ErrorUnion {
                    ok: Box::new(Type::Unknown),
                    err: Box::new(err_ty),
                };
            }
            if matches!(fname.as_str(), "println" | "print" | "eprintln") {
                if self.current_target != Target::Cpu {
                    self.error(
                        codes::TARGET_ISOLATION,
                        span,
                        format!("`{fname}` is only supported in `@cpu` functions"),
                    );
                }
                if args.len() != 1 {
                    self.error(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("`{fname}` expects 1 argument, got {}", args.len()),
                    );
                }
                for a in args {
                    self.check_expr(&a.value, span);
                }
                return Type::Unit;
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
                    Type::Fn {
                        params,
                        ret,
                        is_unsafe,
                    } => Some(FnSig {
                        target: Target::Cpu,
                        is_extern: is_unsafe,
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
        } else if let Expr::GenericRef { name: fname, args: gargs, .. } = callee {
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
                if let (Some(sb), Some(db)) = (type_bit_size(&src_ty), type_bit_size(&dst_ty))
                    && sb != db {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!("`bitcast` size mismatch: `{src_ty}` ({sb} bits) vs `{dst_ty}` ({db} bits)"),
                        );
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
                    Type::Fn {
                        params,
                        ret,
                        is_unsafe,
                    } => Some(FnSig {
                        target: Target::Cpu,
                        is_extern: is_unsafe,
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
            if let Expr::GenericRef { name: gname, .. } = obj.as_ref()
                && matches!(gname.as_str(), "Slice" | "MutSlice")
                && name == "from_raw"
                && !self.in_unsafe
            {
                self.error(
                    codes::UNSAFE_REQUIRED,
                    span,
                    format!("`{gname}.from_raw` requires an `unsafe` block"),
                );
            }
            if let Expr::Ident(m) = obj.as_ref()
                && m == "ffi"
                && matches!(
                    name.as_str(),
                    "alloc" | "realloc_bytes" | "free_bytes" | "copy_bytes"
                )
                && !self.in_unsafe
            {
                self.error(
                    codes::UNSAFE_REQUIRED,
                    span,
                    format!("`std.ffi.{name}` requires an `unsafe` block"),
                );
            }
            if let Expr::Ident(rname) = obj.as_ref()
                && self.env.is_region_active(rname) && name == "alloc" {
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
                    if self.needs_drop(&elem_ty) {
                        self.error(
                            codes::MEMORY_ESCAPE,
                            span,
                            format!(
                                "cannot allocate `Drop` type `{elem_ty}` inside region `{rname}` (arenas bulk-free without running `Drop`)"
                            ),
                        );
                    }
                    return Type::MutSlice(Box::new(elem_ty));
                }
            if let Expr::Ident(m) = obj.as_ref()
                && m == "Arena" && name == "new" {
                    for a in args {
                        self.check_expr(&a.value, span);
                    }
                    return Type::ErrorUnion {
                        ok: Box::new(Type::named_struct("Arena")),
                        err: Box::new(Type::named_struct("AllocError")),
                    };
                }
            if let Expr::GenericRef { name: tn, args: ta, .. } = obj.as_ref() {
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
            if name == "spawn"
                && let Some(first_arg) = args.first() {
                    if let Expr::Closure { params, body, .. } = &first_arg.value {
                        let mut bound: std::collections::HashSet<String> =
                            params.iter().map(|p| p.name.clone()).collect();
                        let mut captured = Vec::new();
                        collect_free_idents_block(body, &mut bound, &mut captured);
                        for cname in captured {
                            if let Some(vinfo) = self.env.lookup_var(&cname).cloned() {
                                if vinfo.is_mut {
                                    self.error(
                                        codes::MEMORY_ESCAPE,
                                        span,
                                        format!("cannot capture mutable stack variable `{cname}` in `task.scope` spawn"),
                                    );
                                }
                                if !vinfo.region_origins.is_empty() || !self.is_type_send(&vinfo.ty) {
                                    self.error(
                                        codes::MEMORY_ESCAPE,
                                        span,
                                        format!("cannot capture `{cname}` (non-Send or region-bound) in `task.scope` spawn"),
                                    );
                                }
                            }
                        }
                    } else if let Some(vname) = Self::place_root(&first_arg.value)
                        && let Some(vinfo) = self.env.lookup_var(vname)
                            && (!vinfo.region_origins.is_empty() || !self.is_type_send(&vinfo.ty)) {
                                self.error(
                                    codes::MEMORY_ESCAPE,
                                    span,
                                    format!("cannot pass `{vname}` (non-Send or region-bound) to `task.scope` spawn"),
                                );
                            }
                }
            if let Expr::GenericRef { name: gname, .. } = obj.as_ref()
                && matches!(gname.as_str(), "Slice" | "MutSlice")
                && name == "from_raw"
                && !self.in_unsafe
            {
                self.error(
                    codes::UNSAFE_REQUIRED,
                    span,
                    format!("`{gname}.from_raw` requires an `unsafe` block"),
                );
            }
            if let Expr::Ident(m) = obj.as_ref()
                && m == "ffi"
                && matches!(
                    name.as_str(),
                    "alloc" | "realloc_bytes" | "free_bytes" | "copy_bytes"
                )
                && !self.in_unsafe
            {
                self.error(
                    codes::UNSAFE_REQUIRED,
                    span,
                    format!("`std.ffi.{name}` requires an `unsafe` block"),
                );
            }
            if let Expr::Ident(rname) = obj.as_ref()
                && self.env.is_region_active(rname) && name == "alloc" {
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
                    if self.needs_drop(&elem_ty) {
                        self.error(
                            codes::MEMORY_ESCAPE,
                            span,
                            format!(
                                "cannot allocate `Drop` type `{elem_ty}` inside region `{rname}` (arenas bulk-free without running `Drop`)"
                            ),
                        );
                    }
                    return Type::MutSlice(Box::new(elem_ty));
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
                                        is_param: true,
                                        moved: false,
                                        moved_places: std::collections::HashSet::new(),
                                        region_origins: Vec::new(),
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
            if let Expr::Ident(ename) | Expr::GenericRef { name: ename, .. } = obj.as_ref()
                && self.env.lookup_var(ename).is_none()
                    && let Some(einfo) = self.env.enums.get(ename).cloned() {
                        if einfo.variants.contains_key(name) {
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
            if name == "filled"
                && args.len() == 2
                && (matches!(obj.as_ref(), Expr::Ident(m) if m == "Vec")
                    || matches!(obj.as_ref(), Expr::GenericRef { name: g, .. } if g == "Vec"))
            {
                let cnt_ty = self.check_expr(&args[0].value, span);
                if cnt_ty != Type::Unknown && !cnt_ty.is_int() {
                    self.error(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("`Vec.filled` count must be an integer, found `{cnt_ty}`"),
                    );
                }
                let val_ty = self.check_expr(&args[1].value, span);
                let explicit_elem = match obj.as_ref() {
                    Expr::GenericRef { args: gargs, .. } => gargs.first().and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.resolve_type(t)),
                        _ => None,
                    }),
                    _ => None,
                };
                let elem_ty = explicit_elem.unwrap_or(val_ty);
                return Type::Struct {
                    name: "Vec".to_string(),
                    region_bound: None,
                    type_args: vec![elem_ty],
                };
            }
            if name == "from"
                && args.len() == 1
                && (matches!(obj.as_ref(), Expr::Ident(m) if m == "Vec")
                    || matches!(obj.as_ref(), Expr::GenericRef { name: g, .. } if g == "Vec"))
            {
                let arg_ty = self.check_expr(&args[0].value, span);
                let explicit_elem = match obj.as_ref() {
                    Expr::GenericRef { args: gargs, .. } => gargs.first().and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.resolve_type(t)),
                        _ => None,
                    }),
                    _ => None,
                };
                let elem_ty = explicit_elem
                    .or_else(|| match arg_ty {
                        Type::Array(e) | Type::Slice(e) | Type::MutSlice(e) => Some(*e),
                        _ => None,
                    })
                    .unwrap_or(Type::Unknown);
                return Type::Struct {
                    name: "Vec".to_string(),
                    region_bound: None,
                    type_args: vec![elem_ty],
                };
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
            if name == "alloc" && args.len() == 1 && !type_args.is_empty()
                && let Expr::Ident(m) = obj.as_ref()
                    && !self.env.is_region_active(m) {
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
                if name == "get"
                    && matches!(sname.as_str(), "Vec" | "VecDeque" | "Mutex" | "RwLock")
                    && let Type::Struct { type_args, .. } = &obj_ty
                        && let Some(elem_ty) = type_args.first()
                            && !matches!(elem_ty, Type::Unknown) && !self.is_type_copy(elem_ty) {
                                self.error(
                                    codes::TYPE_MISMATCH,
                                    span,
                                    format!(
                                        "`{sname}.get` requires a `Copy` element type; use `pop`/`remove`/`swap`/`as_slice` for non-Copy types"
                                    ),
                                );
                            }
                if let Some(msig) = self.env.methods.get(&(sname.clone(), name.clone())).cloned() {
                    Some(msig)
                } else if let Some(Type::Fn {
                    params,
                    ret,
                    is_unsafe,
                }) = self
                    .env
                    .structs
                    .get(&sname)
                    .and_then(|s| s.fields.get(name))
                    .cloned()
                {
                    Some(FnSig {
                        target: Target::Cpu,
                        is_extern: is_unsafe,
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
                Type::Fn {
                    params,
                    ret,
                    is_unsafe,
                } => Some(FnSig {
                    target: Target::Cpu,
                    is_extern: is_unsafe,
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
        let (fn_key_opt, eff_type_args): (Option<(Option<String>, String)>, Vec<TypeArg>) =
            match callee {
                Expr::Ident(fname) => (Some((None, fname.clone())), type_args.to_vec()),
                Expr::GenericRef { name: fname, args: gargs, .. } => {
                    (Some((None, fname.clone())), gargs.clone())
                }
                Expr::Field { obj, name: mname } => {
                    if mname == "drop" {
                        self.error(
                            codes::MUTATION_ERROR,
                            span,
                            "explicit calls to `.drop()` are forbidden; values are dropped automatically at scope exit",
                        );
                    }
                    let mut qual: Option<String> = None;
                    match obj.as_ref() {
                        Expr::GenericRef { name: sname, args: gargs, .. } => {
                            qual = Some(sname.clone());
                            if let Some(sinfo) = self.env.structs.get(sname) {
                                for (gname, targ) in sinfo.generics.iter().zip(gargs.iter()) {
                                    if let TypeArg::Type(texpr) = targ {
                                        subst_map.insert(gname.clone(), self.resolve_type(texpr));
                                    }
                                }
                            }
                        }
                        Expr::Ident(sname)
                            if self.env.structs.contains_key(sname)
                                || self.env.enums.contains_key(sname)
                                || self.env.imported_modules.contains(sname) =>
                        {
                            qual = Some(sname.clone());
                        }
                        _ => {
                            let recv_ty = self.check_expr(obj, span);
                            if let Type::Struct { name: sname, type_args: s_targs, .. } = recv_ty {
                                qual = Some(sname.clone());
                                if let Some(sinfo) = self.env.structs.get(&sname) {
                                    for (gname, targ) in sinfo.generics.iter().zip(s_targs.iter()) {
                                        subst_map.insert(gname.clone(), targ.clone());
                                    }
                                }
                            }
                        }
                    }
                    (Some((qual, mname.clone())), type_args.to_vec())
                }
                _ => (None, Vec::new()),
            };
        if let Some((qual, fname)) = &fn_key_opt {
            let gnames_opt = self
                .fn_generic_params
                .get(&(qual.clone(), fname.clone()))
                .or_else(|| self.fn_generic_params.get(&(None, fname.clone())))
                .cloned();
            if let Some(gnames) = gnames_opt {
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
            if fn_sig.has_self
                && let Some(self_param) = fn_sig.params.first()
                    && let Some(pkey) = Self::place_key(obj) {
                        match self_param.intent {
                            Intent::Mut => {
                                if let Some(name) = Self::place_root(obj)
                                    && let Some(info) = self.env.lookup_var(name) {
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
            if arg.intent == Intent::Mut
                && let Some(name) = Self::place_root(&arg.value)
                    && let Some(info) = self.env.lookup_var(name) {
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

            // Check call-site intent against known function signature
            if let Some(fn_sig) = &sig {
                let param_idx = if fn_sig.has_self { i + 1 } else { i };
                if let Some(param_sig) = fn_sig.params.get(param_idx)
                    && arg.intent != param_sig.intent {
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

            let arg_ty = if arg.intent == Intent::Move {
                let ty = self.check_expr(&arg.value, span);
                if !self.is_type_copy(&ty) {
                    self.consume_expr_moves(&arg.value, &ty, span);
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

        if let (Some(fn_sig), Expr::Field { obj, .. }) = (&sig, callee) {
            let is_mut_method = fn_sig
                .params
                .first()
                .is_some_and(|p| p.intent == Intent::Mut);
            if let Some(obj_root) = Self::place_root(obj)
                && let Some(obj_info) = self.env.lookup_var(obj_root)
            {
                let obj_depth = obj_info.scope_depth;
                let mut new_origins = Vec::new();
                for (arg, arg_ty) in args.iter().zip(arg_types.iter()) {
                    if (arg.intent == Intent::Move || is_mut_method) && self.can_carry_region(arg_ty) {
                        for origin in self.collect_region_origins(&arg.value, arg_ty) {
                            if let Some(r_depth) = self.env.region_depth(&origin)
                                && obj_depth < r_depth
                            {
                                self.error(
                                    codes::MEMORY_ESCAPE,
                                    span,
                                    format!("cannot store value from region `{origin}` into outer `{obj_root}`"),
                                );
                            }
                            if is_mut_method && !new_origins.contains(&origin) {
                                new_origins.push(origin);
                            }
                        }
                    }
                }
                if !new_origins.is_empty()
                    && let Some(obj_mut) = self.env.lookup_var_mut(obj_root)
                {
                    for o in new_origins {
                        if !obj_mut.region_origins.contains(&o) {
                            obj_mut.region_origins.push(o);
                        }
                    }
                }
            }
        }

        if let Some((qual, fname)) = &fn_key_opt {
            let bounds_opt = self
                .fn_generic_bounds
                .get(&(qual.clone(), fname.clone()))
                .or_else(|| self.fn_generic_bounds.get(&(None, fname.clone())))
                .cloned();
            if let Some(bounds_list) = bounds_opt {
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
                ..
            },
            Type::Fn {
                params: ap,
                ret: ar,
                ..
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

pub(crate) fn subst_type_map(ty: &Type, subst: &std::collections::HashMap<String, Type>) -> Type {
    if subst.is_empty() {
        return ty.clone();
    }
    let names: Vec<String> = subst.keys().cloned().collect();
    let args: Vec<Type> = names.iter().map(|n| subst[n].clone()).collect();
    ty.subst_generics(&names, &args)
}


fn intent_str(intent: Intent) -> &'static str {
    match intent {
        Intent::Borrow => "borrow",
        Intent::Mut => "mut",
        Intent::Move => "move",
    }
}
