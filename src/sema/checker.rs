use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::diag::{Diagnostic, Span};

use super::expr::types_match;
use super::{EnumLayout, FuncSig, StructLayout, VarInfo};

pub(super) struct Checker {
    pub(super) structs: HashMap<String, StructLayout>,
    pub(super) enums: HashMap<String, EnumLayout>,
    pub(super) funcs: HashMap<String, FuncSig>,
    pub(super) scopes: Vec<HashMap<String, VarInfo>>,
    pub(super) regions: Vec<String>,
    pub(super) current_ret: Type,
    pub(super) current_file: Option<String>,
    pub(super) loop_depth: usize,
    pub(super) unsafe_depth: usize,
    pub(super) defer_depth: usize,
    pub(super) diags: Vec<Diagnostic>,
}

impl Checker {
    pub(super) fn is_visible(&self, item_pub: bool, item_file: &Option<String>) -> bool {
        if item_pub {
            return true;
        }
        match (&self.current_file, item_file) {
            (None, None) => true,
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    pub(super) fn check_visible(
        &mut self,
        item_pub: bool,
        item_file: &Option<String>,
        kind: &str,
        name: &str,
        span: Span,
    ) {
        if !self.is_visible(item_pub, item_file) {
            self.diags.push(
                Diagnostic::new(
                    "Z1013",
                    format!("{} '{}' is private to its module", kind, name),
                    span,
                )
                .with_help(format!("mark '{}' as 'pub' in its defining module", name)),
            );
        }
    }
    pub(super) fn peek_recv_type(&self, expr: &Expr) -> Option<Type> {
        match &expr.kind {
            ExprKind::Borrow { name, .. } | ExprKind::Ident(name) => {
                self.lookup_var(name).map(|v| match &v.ty {
                    Type::Ref(inner) | Type::Mut(inner) => inner.as_ref().clone(),
                    other => other.clone(),
                })
            }
            ExprKind::StructInit { name, .. } => Some(self.norm_ty(&Type::Struct(name.clone()))),
            ExprKind::Field { base, field } => {
                if let Some(Type::Struct(sname)) = self.peek_recv_type(base) {
                    self.structs
                        .get(&sname)
                        .and_then(|l| l.field(field))
                        .map(|(ty, _)| ty.clone())
                } else {
                    None
                }
            }
            ExprKind::Str(_) | ExprKind::StrInterp(_) => Some(Type::Str),
            ExprKind::Try(inner) => match self.peek_recv_type(inner)? {
                Type::Option(t) => Some(*t),
                Type::Result(t, _) => Some(*t),
                _ => None,
            },
            ExprKind::Call { callee, args, .. } => {
                if let Some(sig) = self.funcs.get(callee) {
                    return Some(match &sig.ret_ty {
                        Type::Ref(inner) | Type::Mut(inner) => inner.as_ref().clone(),
                        other => other.clone(),
                    });
                }
                if let Some(rt) = crate::builtins::return_type(callee) {
                    return Some(rt);
                }
                if callee == "as_str" && args.len() == 1 {
                    return Some(Type::Str);
                }
                if callee == "slice" && args.len() == 3 {
                    return self.peek_recv_type(&args[0]);
                }
                if callee == "unwrap_or" && args.len() == 2 {
                    return self.peek_recv_type(&args[1]);
                }
                if matches!(callee.as_str(), "vec_get" | "vec_pop") && !args.is_empty() {
                    return match self.peek_recv_type(&args[0])? {
                        Type::Vec(elem) | Type::Slice(elem) => Some(*elem),
                        _ => None,
                    };
                }
                if let Some(a0) = args.first()
                    && let Some(rty) = self.peek_recv_type(a0)
                    && let Some(tname) = rty.method_type_name()
                {
                    let mangled = format!("{}__{}", tname, callee);
                    if let Some(sig) = self.funcs.get(&mangled) {
                        return Some(match &sig.ret_ty {
                            Type::Ref(inner) | Type::Mut(inner) => inner.as_ref().clone(),
                            other => other.clone(),
                        });
                    }
                }
                None
            }
            _ => None,
        }
    }

    pub(super) fn norm_ty(&self, ty: &Type) -> Type {
        match ty {
            Type::Struct(n) if self.enums.contains_key(n) => Type::Enum(n.clone()),
            Type::Ref(inner) => Type::Ref(Box::new(self.norm_ty(inner))),
            Type::Mut(inner) => Type::Mut(Box::new(self.norm_ty(inner))),
            Type::Vec(inner) => Type::Vec(Box::new(self.norm_ty(inner))),
            Type::Slice(inner) => Type::Slice(Box::new(self.norm_ty(inner))),
            Type::Option(inner) => Type::Option(Box::new(self.norm_ty(inner))),
            Type::Result(ok, err) => {
                Type::Result(Box::new(self.norm_ty(ok)), Box::new(self.norm_ty(err)))
            }
            Type::Fn(params, ret) => Type::Fn(
                params.iter().map(|p| self.norm_ty(p)).collect(),
                Box::new(self.norm_ty(ret)),
            ),
            other => other.clone(),
        }
    }
    pub(super) fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    pub(super) fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    pub(super) fn lookup_var(&self, name: &str) -> Option<&VarInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(info) = scope.get(name) {
                return Some(info);
            }
        }
        None
    }

    pub(super) fn lookup_region(&self, name: &str) -> Option<usize> {
        for (i, r) in self.regions.iter().enumerate().rev() {
            if r == name {
                return Some(i + 1);
            }
        }
        None
    }

    pub(super) fn expr_root_var(&self, expr: &Expr) -> Option<String> {
        match &expr.kind {
            ExprKind::Ident(name) => Some(name.clone()),
            ExprKind::Borrow { name, .. } => Some(name.clone()),
            _ => None,
        }
    }

    pub(super) fn expr_slice_source(&self, expr: &Expr) -> Option<String> {
        match &expr.kind {
            ExprKind::Ident(name) | ExprKind::Borrow { name, .. } => {
                self.lookup_var(name).and_then(|v| v.slice_source.clone())
            }
            ExprKind::Call { callee, args, .. } if callee == "slice" && !args.is_empty() => {
                if let Some(src) = self.expr_slice_source(&args[0]) {
                    return Some(src);
                }
                self.expr_root_var(&args[0])
            }
            _ => None,
        }
    }

    pub(super) fn find_live_slice_of(&self, vec_name: &str) -> Option<(String, Option<Span>)> {
        for scope in self.scopes.iter().rev() {
            for (name, info) in scope {
                if info.slice_source.as_deref() == Some(vec_name) {
                    return Some((name.clone(), info.decl_span));
                }
            }
        }
        None
    }

    pub(super) fn check_vec_mut_not_sliced(&mut self, callee: &str, vec_arg: &Expr, span: Span) {
        if let Some(vec_name) = self.expr_root_var(vec_arg)
            && let Some((slice_name, slice_span)) = self.find_live_slice_of(&vec_name)
        {
            let mut d = Diagnostic::new(
                "Z2004",
                format!(
                    "cannot call '{}' on '{}' while slice '{}' is borrowed from it",
                    callee, vec_name, slice_name
                ),
                span,
            )
            .with_help("finish using the slice in a narrower block before mutating the Vec");
            if let Some(sp) = slice_span {
                d = d.with_note(
                    None,
                    sp,
                    format!("slice '{}' borrows '{}' here", slice_name, vec_name),
                );
            }
            self.diags.push(d);
        }
    }

    pub(super) fn expr_region_origin(&self, expr: &Expr) -> Option<usize> {
        match &expr.kind {
            ExprKind::Ident(name) => self.lookup_var(name).and_then(|v| v.region_depth),
            ExprKind::Borrow { name, .. } => self.lookup_var(name).and_then(|v| v.region_depth),
            ExprKind::Call { callee, args, .. }
                if callee == "arena_new"
                    || callee == "vec_new"
                    || callee == "vec_filled"
                    || callee == "vec_from"
                    || callee == "sbuf_new" =>
            {
                if let Some(Expr {
                    kind: ExprKind::Ident(rname),
                    ..
                }) = args.first()
                {
                    self.lookup_region(rname)
                } else {
                    None
                }
            }
            ExprKind::StructInit { fields, .. } => fields
                .iter()
                .filter_map(|(_, e)| self.expr_region_origin(e))
                .max(),
            ExprKind::StrInterp(_) => {
                if self.regions.is_empty() {
                    None
                } else {
                    Some(self.regions.len())
                }
            }
            ExprKind::Call { callee, args, .. }
                if callee == "sbuf_as_str"
                    || callee == "as_str"
                    || callee == "str_slice"
                    || callee == "slice"
                    || callee == "Some"
                    || callee == "Ok"
                    || callee == "Err" =>
            {
                args.first().and_then(|a| self.expr_region_origin(a))
            }
            _ => None,
        }
    }

    pub(super) fn check_func(&mut self, f: &FuncDecl) {
        self.current_ret = self.norm_ty(&f.ret_ty);
        self.current_file = f.file.clone();
        self.loop_depth = 0;
        self.unsafe_depth = 0;
        self.defer_depth = 0;
        self.regions.clear();
        self.push_scope();
        for p in &f.params {
            let pty = self.norm_ty(&p.ty);
            let mutable = matches!(pty, Type::Mut(_));
            if let Some(scope) = self.scopes.last_mut() {
                scope.insert(
                    p.name.clone(),
                    VarInfo {
                        ty: pty,
                        mutable,
                        region_depth: None,
                        decl_region_depth: 0,
                        decl_span: Some(p.span),
                        is_let: false,
                        slice_source: None,
                    },
                );
            }
        }
        for req in &f.requires {
            if let Some(rt) = self.check_expr(req)
                && rt != Type::Bool
            {
                self.diags.push(Diagnostic::new(
                    "Z1005",
                    format!("'requires' contract must be 'bool', found '{}'", rt.name()),
                    req.span,
                ));
            }
        }
        if !f.ensures.is_empty() {
            self.push_scope();
            if f.ret_ty != Type::Unit
                && let Some(scope) = self.scopes.last_mut()
            {
                scope.insert(
                    "result".to_string(),
                    VarInfo {
                        ty: f.ret_ty.clone(),
                        mutable: false,
                        region_depth: None,
                        decl_region_depth: 0,
                        decl_span: None,
                        is_let: false,
                        slice_source: None,
                    },
                );
            }
            for ens in &f.ensures {
                if let Some(et) = self.check_expr(ens)
                    && et != Type::Bool
                {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!("'ensures' contract must be 'bool', found '{}'", et.name()),
                        ens.span,
                    ));
                }
            }
            self.pop_scope();
        }
        let always_returns = self.check_block(&f.body);
        self.pop_scope();

        if f.ret_ty != Type::Unit && !always_returns {
            self.diags.push(Diagnostic::new(
                "Z1008",
                format!(
                    "function '{}' does not return a value of type '{}' on all paths",
                    f.name,
                    f.ret_ty.name()
                ),
                f.span,
            ));
        }
    }

    pub(super) fn check_block(&mut self, block: &Block) -> bool {
        self.push_scope();
        let mut always_returns = false;
        for stmt in &block.stmts {
            if self.check_stmt(stmt) {
                always_returns = true;
            }
        }
        self.pop_scope();
        always_returns
    }

    pub(super) fn check_stmt(&mut self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Let {
                name,
                mutable,
                ty,
                init,
                span,
            } => {
                let init_ty = self.check_expr(init);
                let ty_norm = ty.as_ref().map(|t| self.norm_ty(t));
                let final_ty = match (&ty_norm, init_ty) {
                    (Some(annotated), Some(actual)) => {
                        if !types_match(annotated, &actual) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "type mismatch: expected '{}', found '{}'",
                                    annotated.name(),
                                    actual.name()
                                ),
                                *span,
                            ));
                        }
                        annotated.clone()
                    }
                    (Some(annotated), None) => annotated.clone(),
                    (None, Some(actual)) => {
                        if actual == Type::Unit {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("cannot bind unit value '()' to '{}'", name),
                                *span,
                            ));
                        }
                        actual
                    }
                    (None, None) => Type::I64,
                };
                if final_ty.is_borrow() {
                    self.diags.push(Diagnostic::new(
                        "Z2003",
                        "cannot bind a borrowed reference to a local variable in v0.1",
                        *span,
                    ));
                }
                let origin = self.expr_region_origin(init);
                let slice_source = if matches!(final_ty, Type::Slice(_)) {
                    self.expr_slice_source(init)
                } else {
                    None
                };
                let decl_depth = self.regions.len();
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(
                        name.clone(),
                        VarInfo {
                            ty: final_ty,
                            mutable: *mutable,
                            region_depth: origin,
                            decl_region_depth: decl_depth,
                            decl_span: Some(*span),
                            is_let: !*mutable,
                            slice_source,
                        },
                    );
                }
                false
            }
            Stmt::Assign {
                target,
                value,
                span,
            } => {
                let val_ty = self.check_expr(value);
                match target {
                    AssignTarget::Var(name) => match self.lookup_var(name).cloned() {
                        None => self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown variable '{}'", name),
                            *span,
                        )),
                        Some(info) => {
                            if let Some((slice_name, slice_span)) = self.find_live_slice_of(name) {
                                let mut d = Diagnostic::new(
                                    "Z2004",
                                    format!(
                                        "cannot reassign '{}' while slice '{}' is borrowed from it",
                                        name, slice_name
                                    ),
                                    *span,
                                )
                                .with_help(
                                    "finish using the slice in a narrower block before reassigning the Vec",
                                );
                                if let Some(sp) = slice_span {
                                    d = d.with_note(
                                        None,
                                        sp,
                                        format!("slice '{}' borrows '{}' here", slice_name, name),
                                    );
                                }
                                self.diags.push(d);
                            }
                            if let Some(val_region) = self.expr_region_origin(value)
                                && val_region > info.decl_region_depth
                            {
                                self.diags.push(
                                        Diagnostic::new(
                                            "Z2006",
                                            format!(
                                                "region-allocated value cannot escape into outer variable '{}'",
                                                name
                                            ),
                                            *span,
                                        )
                                        .with_help("keep the variable inside the same `region` block or copy scalar fields out"),
                                    );
                            }
                            if !info.mutable {
                                let mut d = Diagnostic::new(
                                    "Z2001",
                                    format!("cannot assign to immutable variable '{}'", name),
                                    *span,
                                )
                                .with_help(format!(
                                    "declare '{}' with `var` instead of `let`",
                                    name
                                ));
                                if let Some(ds) = info.decl_span {
                                    d = d.with_note(
                                        None,
                                        ds,
                                        format!("immutable binding '{}' declared here", name),
                                    );
                                    if info.is_let && ds.end >= ds.start + 3 {
                                        d = d.with_fix(
                                            None,
                                            Span::new(ds.start as usize, (ds.start + 3) as usize),
                                            "var",
                                        );
                                    }
                                }
                                self.diags.push(d);
                            }
                            if let Some(vt) = val_ty
                                && !types_match(&info.ty, &vt)
                            {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "cannot assign '{}' to variable '{}' of type '{}'",
                                        vt.name(),
                                        name,
                                        info.ty.name()
                                    ),
                                    *span,
                                ));
                            }
                        }
                    },
                    AssignTarget::Field { base, field } => match self.lookup_var(base).cloned() {
                        None => self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown variable '{}'", base),
                            *span,
                        )),
                        Some(info) => {
                            if let Some(val_region) = self.expr_region_origin(value)
                                && val_region > info.decl_region_depth
                            {
                                self.diags.push(
                                    Diagnostic::new(
                                        "Z2006",
                                        format!(
                                            "region-allocated value cannot escape into outer struct field '{}.{}'",
                                            base, field
                                        ),
                                        *span,
                                    )
                                    .with_help("keep the struct inside the same `region` block or store scalar values instead"),
                                );
                            }
                            let (struct_name, can_mutate) = match &info.ty {
                                Type::Struct(s) => (Some(s.clone()), info.mutable),
                                Type::Mut(inner) => match inner.as_ref() {
                                    Type::Struct(s) => (Some(s.clone()), true),
                                    _ => (None, false),
                                },
                                Type::Ref(inner) => match inner.as_ref() {
                                    Type::Struct(s) => (Some(s.clone()), false),
                                    _ => (None, false),
                                },
                                _ => (None, false),
                            };
                            let Some(sname) = struct_name else {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "cannot access field '{}' on type '{}'",
                                        field,
                                        info.ty.name()
                                    ),
                                    *span,
                                ));
                                return false;
                            };
                            if let Some(layout) = self.structs.get(&sname).cloned()
                                && layout.field(field).is_some()
                            {
                                self.check_visible(
                                    layout.is_field_pub(field),
                                    &layout.file,
                                    "field",
                                    &format!("{}.{}", sname, field),
                                    *span,
                                );
                            }
                            if !can_mutate {
                                let mut d = Diagnostic::new(
                                    "Z2005",
                                    format!(
                                        "cannot mutate field '{}.{}' through immutable binding",
                                        base, field
                                    ),
                                    *span,
                                )
                                .with_help(format!(
                                    "use `var {}` or parameter type `mut {}`",
                                    base, sname
                                ));
                                if let Some(ds) = info.decl_span {
                                    d = d.with_note(
                                        None,
                                        ds,
                                        format!("immutable binding '{}' declared here", base),
                                    );
                                    if info.is_let && ds.end >= ds.start + 3 {
                                        d = d.with_fix(
                                            None,
                                            Span::new(ds.start as usize, (ds.start + 3) as usize),
                                            "var",
                                        );
                                    }
                                }
                                self.diags.push(d);
                            }
                            if let Some(layout) = self.structs.get(&sname) {
                                match layout.field(field) {
                                    None => self.diags.push(Diagnostic::new(
                                        "Z1003",
                                        format!("struct '{}' has no field '{}'", sname, field),
                                        *span,
                                    )),
                                    Some((fty, _)) => {
                                        if let Some(vt) = val_ty
                                            && vt != *fty
                                        {
                                            self.diags.push(Diagnostic::new(
                                                "Z1005",
                                                format!(
                                                    "field '{}.{}' expects '{}', found '{}'",
                                                    sname,
                                                    field,
                                                    fty.name(),
                                                    vt.name()
                                                ),
                                                *span,
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    },
                }
                false
            }
            Stmt::If {
                cond,
                then_bb,
                else_bb,
                ..
            } => {
                if let Some(ct) = self.check_expr(cond)
                    && ct != Type::Bool
                {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!("if condition must be 'bool', found '{}'", ct.name()),
                        cond.span,
                    ));
                }
                let then_ret = self.check_block(then_bb);
                let else_ret = match else_bb {
                    Some(b) => self.check_block(b),
                    None => false,
                };
                then_ret && else_ret
            }
            Stmt::While { cond, body, .. } => {
                if let Some(ct) = self.check_expr(cond)
                    && ct != Type::Bool
                {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!("while condition must be 'bool', found '{}'", ct.name()),
                        cond.span,
                    ));
                }
                self.loop_depth += 1;
                self.check_block(body);
                self.loop_depth -= 1;
                false
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
                span,
                ..
            } => {
                if let Some(st) = self.check_expr(start)
                    && st != Type::I64
                {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!("for range start must be 'i64', found '{}'", st.name()),
                        start.span,
                    ));
                }
                if let Some(et) = self.check_expr(end)
                    && et != Type::I64
                {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!("for range end must be 'i64', found '{}'", et.name()),
                        end.span,
                    ));
                }
                let decl_depth = self.regions.len();
                self.push_scope();
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(
                        var.clone(),
                        VarInfo {
                            ty: Type::I64,
                            mutable: false,
                            region_depth: None,
                            decl_region_depth: decl_depth,
                            decl_span: Some(*span),
                            is_let: false,
                            slice_source: None,
                        },
                    );
                }
                self.loop_depth += 1;
                self.check_block(body);
                self.loop_depth -= 1;
                self.pop_scope();
                false
            }
            Stmt::Match { expr, arms, .. } => {
                let scrut_ty = self.check_expr(expr);
                let mut has_wildcard = false;
                let mut has_true = false;
                let mut has_false = false;
                let mut matched_variants: HashSet<String> = HashSet::new();
                let mut all_return = !arms.is_empty();
                for arm in arms {
                    let mut arm_binding: Option<(String, Type)> = None;
                    match (&arm.pattern, &scrut_ty) {
                        (Pattern::Wildcard, _) => has_wildcard = true,
                        (Pattern::Int(_), Some(Type::I64)) => {}
                        (Pattern::Str(_), Some(Type::Str)) => {}
                        (Pattern::Bool(true), Some(Type::Bool)) => has_true = true,
                        (Pattern::Bool(false), Some(Type::Bool)) => has_false = true,
                        (
                            Pattern::Variant {
                                enum_name,
                                variant,
                                binding,
                            },
                            Some(Type::Enum(sc_enum)),
                        ) => {
                            let base_sc = sc_enum.split("__").next().unwrap_or(sc_enum);
                            if enum_name != sc_enum && enum_name != base_sc {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "pattern enum '{}' does not match scrutinee enum '{}'",
                                        enum_name, sc_enum
                                    ),
                                    arm.span,
                                ));
                            } else if let Some(layout) = self.enums.get(sc_enum).cloned() {
                                match layout.variant(variant) {
                                    None => self.diags.push(Diagnostic::new(
                                        "Z1003",
                                        format!(
                                            "enum '{}' has no variant '{}'",
                                            enum_name, variant
                                        ),
                                        arm.span,
                                    )),
                                    Some((_, payload_ty)) => {
                                        matched_variants.insert(variant.clone());
                                        match (binding, payload_ty) {
                                            (Some(b), Some(pt)) => {
                                                arm_binding = Some((b.clone(), pt.clone()));
                                            }
                                            (Some(_), None) => self.diags.push(Diagnostic::new(
                                                "Z1005",
                                                format!(
                                                    "variant '{}.{}' carries no payload",
                                                    enum_name, variant
                                                ),
                                                arm.span,
                                            )),
                                            (None, Some(_)) => self.diags.push(Diagnostic::new(
                                                "Z1005",
                                                format!(
                                                    "variant '{}.{}' requires a payload binding",
                                                    enum_name, variant
                                                ),
                                                arm.span,
                                            )),
                                            (None, None) => {}
                                        }
                                    }
                                }
                            }
                        }
                        (
                            Pattern::Variant {
                                enum_name,
                                variant,
                                binding,
                            },
                            Some(Type::Option(inner)),
                        ) if enum_name == "Option" => match variant.as_str() {
                            "Some" => {
                                matched_variants.insert("Some".to_string());
                                if let Some(b) = binding {
                                    arm_binding = Some((b.clone(), inner.as_ref().clone()));
                                } else {
                                    self.diags.push(Diagnostic::new(
                                        "Z1005",
                                        "variant 'Option.Some' requires a payload binding",
                                        arm.span,
                                    ));
                                }
                            }
                            "None" => {
                                matched_variants.insert("None".to_string());
                                if binding.is_some() {
                                    self.diags.push(Diagnostic::new(
                                        "Z1005",
                                        "variant 'Option.None' carries no payload",
                                        arm.span,
                                    ));
                                }
                            }
                            _ => self.diags.push(Diagnostic::new(
                                "Z1003",
                                format!("Option has no variant '{}'", variant),
                                arm.span,
                            )),
                        },
                        (
                            Pattern::Variant {
                                enum_name,
                                variant,
                                binding,
                            },
                            Some(Type::Result(ok_t, err_t)),
                        ) if enum_name == "Result" => match variant.as_str() {
                            "Ok" => {
                                matched_variants.insert("Ok".to_string());
                                if let Some(b) = binding {
                                    arm_binding = Some((b.clone(), ok_t.as_ref().clone()));
                                } else {
                                    self.diags.push(Diagnostic::new(
                                        "Z1005",
                                        "variant 'Result.Ok' requires a payload binding",
                                        arm.span,
                                    ));
                                }
                            }
                            "Err" => {
                                matched_variants.insert("Err".to_string());
                                if let Some(b) = binding {
                                    arm_binding = Some((b.clone(), err_t.as_ref().clone()));
                                } else {
                                    self.diags.push(Diagnostic::new(
                                        "Z1005",
                                        "variant 'Result.Err' requires a payload binding",
                                        arm.span,
                                    ));
                                }
                            }
                            _ => self.diags.push(Diagnostic::new(
                                "Z1003",
                                format!("Result has no variant '{}'", variant),
                                arm.span,
                            )),
                        },
                        (pat, Some(ty)) => {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("pattern {:?} does not match type '{}'", pat, ty.name()),
                                arm.span,
                            ));
                        }
                        _ => {}
                    }
                    self.push_scope();
                    if let Some((bname, bty)) = arm_binding {
                        let decl_depth = self.regions.len();
                        if let Some(scope) = self.scopes.last_mut() {
                            scope.insert(
                                bname,
                                VarInfo {
                                    ty: bty,
                                    mutable: false,
                                    region_depth: None,
                                    decl_region_depth: decl_depth,
                                    decl_span: Some(arm.span),
                                    is_let: false,
                                    slice_source: None,
                                },
                            );
                        }
                    }
                    let mut arm_ret = false;
                    for stmt in &arm.body.stmts {
                        if self.check_stmt(stmt) {
                            arm_ret = true;
                        }
                    }
                    self.pop_scope();
                    if !arm_ret {
                        all_return = false;
                    }
                }
                let enum_exhaustive = match &scrut_ty {
                    Some(Type::Enum(en)) => self
                        .enums
                        .get(en)
                        .map(|l| matched_variants.len() == l.variants.len())
                        .unwrap_or(false),
                    Some(Type::Option(_)) => {
                        matched_variants.contains("Some") && matched_variants.contains("None")
                    }
                    Some(Type::Result(_, _)) => {
                        matched_variants.contains("Ok") && matched_variants.contains("Err")
                    }
                    _ => false,
                };
                let exhaustive = has_wildcard
                    || (scrut_ty == Some(Type::Bool) && has_true && has_false)
                    || enum_exhaustive;
                exhaustive && all_return
            }
            Stmt::Region { name, body, .. } => {
                self.regions.push(name.clone());
                let returns = self.check_block(body);
                self.regions.pop();
                returns
            }
            Stmt::Unsafe { body, .. } => {
                self.unsafe_depth += 1;
                let returns = self.check_block(body);
                self.unsafe_depth -= 1;
                returns
            }
            Stmt::Defer { body, .. } => {
                self.defer_depth += 1;
                let _ = self.check_block(body);
                self.defer_depth -= 1;
                false
            }
            Stmt::Return { value, span } => {
                if self.defer_depth > 0 {
                    self.diags.push(Diagnostic::new(
                        "Z1007",
                        "'return' is not allowed inside a 'defer' block",
                        *span,
                    ));
                }
                if let Some(expr) = value
                    && self.expr_region_origin(expr).is_some()
                {
                    self.diags.push(
                            Diagnostic::new(
                                "Z2006",
                                "cannot return a region-allocated handle from function",
                                expr.span,
                            )
                            .with_help("return a scalar/Copy field value instead (the region is freed on exit)"),
                        );
                }
                match (value, self.current_ret.clone()) {
                    (None, Type::Unit) => {}
                    (None, expected) => self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!("expected return value of type '{}'", expected.name()),
                        *span,
                    )),
                    (Some(expr), expected) => {
                        if let Some(actual) = self.check_expr(expr)
                            && !types_match(&expected, &actual)
                        {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "return type mismatch: expected '{}', found '{}'",
                                    expected.name(),
                                    actual.name()
                                ),
                                expr.span,
                            ));
                        }
                    }
                }
                true
            }
            Stmt::Break { span } => {
                if self.defer_depth > 0 {
                    self.diags.push(Diagnostic::new(
                        "Z1007",
                        "'break' is not allowed inside a 'defer' block",
                        *span,
                    ));
                } else if self.loop_depth == 0 {
                    self.diags.push(Diagnostic::new(
                        "Z1007",
                        "'break' used outside of loop",
                        *span,
                    ));
                }
                false
            }
            Stmt::Continue { span } => {
                if self.defer_depth > 0 {
                    self.diags.push(Diagnostic::new(
                        "Z1007",
                        "'continue' is not allowed inside a 'defer' block",
                        *span,
                    ));
                } else if self.loop_depth == 0 {
                    self.diags.push(Diagnostic::new(
                        "Z1007",
                        "'continue' used outside of loop",
                        *span,
                    ));
                }
                false
            }
            Stmt::Expr { expr, .. } => {
                self.check_expr(expr);
                false
            }
        }
    }
}
