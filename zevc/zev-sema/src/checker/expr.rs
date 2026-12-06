use zev_diag::{codes, Span};
use zev_syntax::ast::*;

use crate::checker::Checker;
use crate::types::{FloatKind, IntKind, Target, Type};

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
                } else if raw.ends_with("_usize") {
                    Type::Int(IntKind::Usize)
                } else if raw.ends_with("_i64") {
                    Type::Int(IntKind::I64)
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
            Expr::Char(_) => Type::Char,
            Expr::Bool(_) => Type::Bool,
            Expr::SelfVal | Expr::SelfType => Type::Unknown,
            Expr::Ident(name) => {
                if name == "_" {
                    return Type::Unknown;
                }
                if let Some(info) = self.env.lookup_var(name).cloned() {
                    if info.moved {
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
                } else if self.env.functions.contains_key(name)
                    || self.env.structs.contains_key(name)
                    || self.env.enums.contains(name)
                    || self.env.imported_modules.contains(name)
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
                    self.check_expr(it, span);
                }
                Type::Array(Box::new(elem))
            }
            Expr::StructLit { name, fields, .. } => {
                let s_info = self.env.structs.get(name).cloned();
                for (fname, fval) in fields {
                    let vty = self.check_expr(fval, span);
                    if let Some(info) = &s_info {
                        if let Some(fty) = info.fields.get(fname) {
                            if !vty.is_compatible_with(fty) {
                                self.error(
                                    codes::TYPE_MISMATCH,
                                    span,
                                    format!(
                                        "field `{fname}` of `{name}` expects `{fty}`, found `{vty}`"
                                    ),
                                );
                            }
                        }
                    }
                }
                if self.env.structs.contains_key(name) {
                    Type::Struct {
                        name: name.clone(),
                        region_bound: None,
                    }
                } else {
                    Type::Unknown
                }
            }
            Expr::Closure { params, ret, body } => {
                self.env.push_scope();
                let depth = self.env.scope_depth();
                for p in params {
                    let ty = p
                        .ty
                        .as_ref()
                        .map(|t| self.resolve_type(t))
                        .unwrap_or(Type::Unknown);
                    self.env.define_var(
                        p.name.clone(),
                        crate::env::VarInfo {
                            ty,
                            is_mut: p.intent == Intent::Mut,
                            moved: false,
                            region_origin: None,
                            scope_depth: depth,
                        },
                    );
                }
                let closure_ret = ret
                    .as_ref()
                    .map(|r| self.resolve_type(r))
                    .unwrap_or(Type::Unknown);
                let saved_ret = std::mem::replace(&mut self.current_ret, closure_ret);
                self.check_block(body);
                self.current_ret = saved_ret;
                self.env.pop_scope();
                Type::Unknown
            }
            Expr::Match { scrutinee, arms } => {
                self.check_expr(scrutinee, span);
                for arm in arms {
                    self.env.push_scope();
                    self.bind_pattern(&arm.pattern, Type::Unknown, false, None);
                    match &arm.body {
                        MatchBody::Expr(e) => {
                            self.check_expr(e, arm.span);
                        }
                        MatchBody::Block(b) => self.check_block(b),
                    }
                    self.env.pop_scope();
                }
                Type::Unknown
            }
            Expr::Unary { op, expr } => {
                if op == "move" {
                    if let Expr::Ident(name) = expr.as_ref() {
                        return self.consume_move(name, span);
                    }
                }
                let ty = self.check_expr(expr, span);
                match op.as_str() {
                    "not" => Type::Bool,
                    "-" | "~" => ty,
                    _ => ty,
                }
            }
            Expr::Binary { left, op, right } => {
                let lt = self.check_expr(left, span);
                let rt = self.check_expr(right, span);
                match op.as_str() {
                    "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or" => Type::Bool,
                    _ => {
                        if lt != Type::Unknown
                            && rt != Type::Unknown
                            && lt.is_numeric()
                            && rt.is_numeric()
                        {
                            lt
                        } else {
                            Type::Unknown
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
                self.check_expr(expr, span);
                self.resolve_type(ty)
            }
            Expr::Try(inner) => {
                let ty = self.check_expr(inner, span);
                match ty {
                    Type::ErrorUnion { ok, .. } => *ok,
                    Type::Option(inner_t) => *inner_t,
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
                let obj_ty = self.check_expr(obj, span);
                if let Type::Struct { name: sname, .. } = obj_ty {
                    if let Some(info) = self.env.structs.get(&sname) {
                        if let Some(fty) = info.fields.get(name) {
                            return fty.clone();
                        }
                    }
                }
                Type::Unknown
            }
            Expr::Index { obj, index } => {
                let obj_ty = self.check_expr(obj, span);
                self.check_expr(index, span);
                if matches!(index.as_ref(), Expr::Range { .. }) {
                    return match obj_ty {
                        Type::Slice(_) | Type::DeviceSlice(_) | Type::Array(_) => obj_ty,
                        Type::View { inner, .. } => *inner,
                        _ => Type::Unknown,
                    };
                }
                match obj_ty {
                    Type::Slice(t)
                    | Type::DeviceSlice(t)
                    | Type::Array(t)
                    | Type::View { inner: t, .. } => match *t {
                        Type::Slice(elem) => *elem,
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
        // Check target isolation for @gpu / @npu functions
        if self.current_target != Target::Cpu {
            if let Expr::Field { obj, .. } = callee {
                if let Expr::Ident(mod_name) = obj.as_ref() {
                    if matches!(mod_name.as_str(), "io" | "fs" | "net" | "Arena" | "task") {
                        self.error(
                            codes::TARGET_ISOLATION,
                            span,
                            format!(
                                "`{mod_name}` host API cannot be called inside `@{}` function",
                                match self.current_target {
                                    Target::Gpu => "gpu",
                                    Target::Npu => "npu",
                                    Target::Cpu => "cpu",
                                }
                            ),
                        );
                    }
                }
            }
        }

        let sig = if let Expr::Ident(fname) = callee {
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
            self.env.functions.get(fname).cloned()
        } else if let Expr::Field { obj, name } = callee {
            if name == "as_bytes" && args.is_empty() {
                let obj_ty = self.check_expr(obj, span);
                if matches!(obj_ty, Type::Str | Type::Unknown) {
                    return Type::Slice(Box::new(Type::Int(IntKind::U8)));
                }
            }
            None
        } else {
            None
        };

        if let Some(fn_sig) = &sig {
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
        }

        let mut arg_types: Vec<Type> = Vec::with_capacity(args.len());
        let mut mut_borrowed: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut borrowed: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (i, arg) in args.iter().enumerate() {
            if let Expr::Ident(name) = &arg.value {
                if arg.intent == Intent::Mut {
                    if mut_borrowed.contains(name) || borrowed.contains(name) {
                        self.error(
                            codes::MUTATION_ERROR,
                            span,
                            format!(
                                "cannot pass `{name}` as `mut` while it is already borrowed in this call"
                            ),
                        );
                    }
                    mut_borrowed.insert(name.clone());
                } else {
                    if mut_borrowed.contains(name) {
                        self.error(
                            codes::MUTATION_ERROR,
                            span,
                            format!(
                                "cannot borrow `{name}` while it is mutably borrowed in this call"
                            ),
                        );
                    }
                    borrowed.insert(name.clone());
                }
            }
            // Check mutability if passing `mut x`
            if arg.intent == Intent::Mut {
                if let Expr::Ident(name) = &arg.value {
                    if let Some(info) = self.env.lookup_var(name) {
                        if !info.is_mut {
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
                    }
                }
            }

            // Check call-site intent against known function signature
            if let Some(fn_sig) = &sig {
                if let Some(param_sig) = fn_sig.params.get(i) {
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
                if let Expr::Ident(name) = &arg.value {
                    self.consume_move(name, span)
                } else {
                    self.check_expr(&arg.value, span)
                }
            } else {
                self.check_expr(&arg.value, span)
            };

            if let Some(fn_sig) = &sig {
                if let Some(param_sig) = fn_sig.params.get(i) {
                    if !arg_ty.is_compatible_with(&param_sig.ty) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            format!(
                                "argument {} type mismatch: expected `{}`, found `{arg_ty}`",
                                i + 1,
                                param_sig.ty
                            ),
                        );
                    }
                }
            }
            arg_types.push(arg_ty);
        }

        let (fn_name_opt, eff_type_args): (Option<&str>, Vec<TypeArg>) = match callee {
            Expr::Ident(fname) => (Some(fname.as_str()), type_args.to_vec()),
            Expr::GenericRef { name: fname, args: gargs } => (Some(fname.as_str()), gargs.clone()),
            _ => (None, Vec::new()),
        };
        if let Some(fname) = fn_name_opt {
            if let Some(bounds_list) = self.fn_generic_bounds.get(fname).cloned() {
                for (param_idx, bounds) in bounds_list {
                    let concrete_name = match eff_type_args.get(param_idx) {
                        Some(TypeArg::Type(TypeExpr::Named { name, .. })) => Some(name.clone()),
                        _ => arg_types.get(param_idx).and_then(|t| match t {
                            Type::Struct { name, .. } => Some(name.clone()),
                            _ => None,
                        }),
                    };
                    if let Some(cname) = concrete_name {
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

        sig.map(|s| s.ret).unwrap_or(Type::Unknown)
    }

    fn consume_move(&mut self, name: &str, span: Span) -> Type {
        let loop_depth = self.loop_entry_depth;
        if let Some(info) = self.env.lookup_var_mut(name) {
            let ty = info.ty.clone();
            let scope_depth = info.scope_depth;
            let already_moved = info.moved;
            if !already_moved && !ty.is_copy() {
                info.moved = true;
            }
            if already_moved {
                self.error(
                    codes::USE_AFTER_MOVE,
                    span,
                    format!("cannot move `{name}`: value was already moved"),
                );
            } else if let Some(ld) = loop_depth {
                if scope_depth <= ld && !ty.is_copy() {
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

fn intent_str(intent: Intent) -> &'static str {
    match intent {
        Intent::Borrow => "borrow",
        Intent::Mut => "mut",
        Intent::Move => "move",
    }
}
