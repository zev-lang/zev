//! Zero-GC, zero-heap scoped capturing closure lowering pass.
//!
//! - Non-capturing closures (`|x: i64| x + 1`) lift straight to top-level functions
//!   and remain 1-word first-class `fn(A) -> B` values (C-compatible).
//! - Capturing closures (`|x: i64| x + k`) allocate a stack environment struct
//!   `__ClosureEnv_N { ... }`, lift `fn __closure_N(__env: ref __ClosureEnv_N, ...)`,
//!   and specialize higher-order Zev callers receiving them.
//! - Escaping a capturing closure (returning, storing in a struct, assigning to an
//!   outer var, or passing to `extern "C"` / `sys_thread_spawn`) is rejected with `Z2008`.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::diag::{Diagnostic, Span};

#[derive(Debug, Clone)]
struct CapBinding {
    fn_name: String,
    env_var: String,
    env_struct: String,
    is_ref_env: bool,
}

#[derive(Debug, Clone)]
struct LiftedCap {
    fn_name: String,
    env_var: String,
    env_struct: String,
}

type SpecKey = (String, Vec<(usize, String, String)>);

struct ClosureCtx {
    next_id: usize,
    next_spec_id: usize,
    diags: Vec<Diagnostic>,
    new_structs: Vec<StructDecl>,
    new_funcs: Vec<FuncDecl>,
    func_map: HashMap<String, FuncDecl>,
    extern_names: HashSet<String>,
    struct_fields: HashMap<String, HashMap<String, Type>>,
    spec_cache: HashMap<SpecKey, String>,
    scopes: Vec<HashMap<String, Type>>,
    cap_scopes: Vec<HashMap<String, CapBinding>>,
    pending_stmts: Vec<Stmt>,
}

pub fn expand_closures(program: &mut Program) -> Result<(), Vec<Diagnostic>> {
    if !program_has_closures(program) {
        return Ok(());
    }
    let mut func_map = HashMap::new();
    for f in &program.functions {
        func_map.insert(f.name.clone(), f.clone());
    }
    let extern_names: HashSet<String> = program.externs.iter().map(|e| e.name.clone()).collect();
    let mut struct_fields: HashMap<String, HashMap<String, Type>> = HashMap::new();
    for s in &program.structs {
        let mut fmap = HashMap::new();
        for fld in &s.fields {
            fmap.insert(fld.name.clone(), fld.ty.clone());
        }
        struct_fields.insert(s.name.clone(), fmap);
    }
    let mut ctx = ClosureCtx {
        next_id: 0,
        next_spec_id: 0,
        diags: Vec::new(),
        new_structs: Vec::new(),
        new_funcs: Vec::new(),
        func_map,
        extern_names,
        struct_fields,
        spec_cache: HashMap::new(),
        scopes: Vec::new(),
        cap_scopes: Vec::new(),
        pending_stmts: Vec::new(),
    };

    let mut funcs = std::mem::take(&mut program.functions);
    for f in &mut funcs {
        ctx.scopes.clear();
        ctx.cap_scopes.clear();
        ctx.pending_stmts.clear();
        let mut top = HashMap::new();
        for p in &f.params {
            top.insert(p.name.clone(), p.ty.clone());
        }
        ctx.scopes.push(top);
        ctx.cap_scopes.push(HashMap::new());
        ctx.rewrite_block(&mut f.body);
        ctx.scopes.pop();
        ctx.cap_scopes.pop();
    }

    if !ctx.diags.is_empty() {
        return Err(ctx.diags);
    }
    program.structs.extend(ctx.new_structs);
    funcs.extend(ctx.new_funcs);
    program.functions = funcs;
    Ok(())
}

impl ClosureCtx {
    fn lookup_var(&self, name: &str) -> Option<Type> {
        self.scopes.iter().rev().find_map(|s| s.get(name).cloned())
    }

    fn lookup_cap(&self, name: &str) -> Option<CapBinding> {
        self.cap_scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name).cloned())
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
        self.cap_scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        self.cap_scopes.pop();
    }

    fn env_arg_expr(&self, cap: &CapBinding, span: Span) -> Expr {
        if cap.is_ref_env {
            Expr {
                kind: ExprKind::Ident(cap.env_var.clone()),
                span,
            }
        } else {
            Expr {
                kind: ExprKind::Borrow {
                    mutable: false,
                    name: cap.env_var.clone(),
                },
                span,
            }
        }
    }

    fn infer_type(&self, expr: &Expr) -> Type {
        match &expr.kind {
            ExprKind::Int(_) => Type::I64,
            ExprKind::FloatBits(_) => Type::F64,
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::Str(_) | ExprKind::StrInterp(_) => Type::Str,
            ExprKind::Ident(n) => self.lookup_var(n).unwrap_or_else(|| {
                if let Some(f) = self.func_map.get(n) {
                    Type::Fn(
                        f.params.iter().map(|p| p.ty.clone()).collect(),
                        Box::new(f.ret_ty.clone()),
                    )
                } else {
                    Type::I64
                }
            }),
            ExprKind::Borrow { mutable, name } => {
                let inner = match self.lookup_var(name).unwrap_or(Type::I64) {
                    Type::Ref(t) | Type::Mut(t) => *t,
                    other => other,
                };
                if *mutable {
                    Type::Mut(Box::new(inner))
                } else {
                    Type::Ref(Box::new(inner))
                }
            }
            ExprKind::StructInit { name, .. } => Type::Struct(name.clone()),
            ExprKind::Field { base, field } => {
                let bty = match self.infer_type(base) {
                    Type::Ref(t) | Type::Mut(t) => *t,
                    other => other,
                };
                if let Type::Struct(sn) = bty
                    && let Some(t) = self.struct_fields.get(&sn).and_then(|m| m.get(field))
                {
                    return t.clone();
                }
                Type::I64
            }
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Not => Type::Bool,
                UnaryOp::Neg => self.infer_type(inner),
            },
            ExprKind::Binary { op, lhs, .. } => match op {
                BinaryOp::Add
                | BinaryOp::Sub
                | BinaryOp::Mul
                | BinaryOp::Div
                | BinaryOp::Rem
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::Shl
                | BinaryOp::Shr => self.infer_type(lhs),
                _ => Type::Bool,
            },
            ExprKind::Cast { target, .. } => target.clone(),
            ExprKind::If { then_expr, .. } => self.infer_type(then_expr),
            ExprKind::VariantInit { enum_name, .. } => Type::Enum(enum_name.clone()),
            ExprKind::Try(inner) => match self.infer_type(inner) {
                Type::Option(t) => *t,
                Type::Result(t, _) => *t,
                _ => Type::I64,
            },
            ExprKind::Closure {
                params,
                ret_ty,
                body,
                ..
            } => {
                let rt = ret_ty
                    .clone()
                    .unwrap_or_else(|| self.infer_block_ret(params, body));
                Type::Fn(params.iter().map(|p| p.ty.clone()).collect(), Box::new(rt))
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                if (callee == "vec_new" || callee == "vec_filled" || callee == "vec_from")
                    && let Some(t) = type_args.first()
                {
                    return Type::Vec(Box::new(t.clone()));
                }
                if callee == "sbuf_new" {
                    return Type::StrBuf;
                }
                if callee == "sbuf_as_str" || callee == "str_slice" || callee == "as_str" {
                    return Type::Str;
                }
                if callee == "slice"
                    && let Some(a0) = args.first()
                {
                    let inner = match self.infer_type(a0) {
                        Type::Ref(t) | Type::Mut(t) => *t,
                        other => other,
                    };
                    if let Type::Vec(e) | Type::Slice(e) = inner {
                        return Type::Slice(e);
                    }
                }
                if (callee == "vec_get" || callee == "vec_pop" || callee == "pop")
                    && let Some(a0) = args.first()
                {
                    let inner = match self.infer_type(a0) {
                        Type::Ref(t) | Type::Mut(t) => *t,
                        other => other,
                    };
                    if let Type::Vec(e) | Type::Slice(e) = inner {
                        return *e;
                    }
                }
                if let Some(f) = self.func_map.get(callee) {
                    return f.ret_ty.clone();
                }
                if let Some(Type::Fn(_, r)) = self.lookup_var(callee) {
                    return *r;
                }
                crate::builtins::return_type(callee).unwrap_or(Type::I64)
            }
        }
    }

    fn infer_block_ret(&self, params: &[Param], body: &Block) -> Type {
        // Temporarily expose closure params while inferring a return expression type.
        let mut temp = HashMap::new();
        for p in params {
            temp.insert(p.name.clone(), p.ty.clone());
        }
        // Lightweight non-mutating scan of first `return <expr>`.
        for stmt in &body.stmts {
            if let Stmt::Return { value: Some(e), .. } = stmt {
                return self.infer_type_with_params(e, &temp);
            }
        }
        Type::Unit
    }

    fn infer_type_with_params(&self, expr: &Expr, extra: &HashMap<String, Type>) -> Type {
        match &expr.kind {
            ExprKind::Ident(n) => extra
                .get(n)
                .cloned()
                .unwrap_or_else(|| self.infer_type(expr)),
            ExprKind::Binary { op, lhs, .. } => match op {
                BinaryOp::Add
                | BinaryOp::Sub
                | BinaryOp::Mul
                | BinaryOp::Div
                | BinaryOp::Rem
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::Shl
                | BinaryOp::Shr => self.infer_type_with_params(lhs, extra),
                _ => Type::Bool,
            },
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Not => Type::Bool,
                UnaryOp::Neg => self.infer_type_with_params(inner, extra),
            },
            ExprKind::If { then_expr, .. } => self.infer_type_with_params(then_expr, extra),
            ExprKind::Cast { target, .. } => target.clone(),
            _ => self.infer_type(expr),
        }
    }

    fn reject_escape(&mut self, msg: &str, span: Span) {
        self.diags.push(
            Diagnostic::new("Z2008", msg, span)
                .with_help("capturing closures borrow their stack frame and cannot escape; pass a non-capturing `|...|` or top-level `fn` instead"),
        );
    }

    fn rewrite_block(&mut self, block: &mut Block) {
        self.push_scope();
        let old_stmts = std::mem::take(&mut block.stmts);
        let mut out = Vec::with_capacity(old_stmts.len());
        for mut stmt in old_stmts {
            let mut saved_pending = std::mem::take(&mut self.pending_stmts);
            let keep = self.rewrite_stmt(&mut stmt);
            let emitted = std::mem::take(&mut self.pending_stmts);
            out.extend(emitted);
            if keep {
                out.push(stmt);
            }
            saved_pending.append(&mut self.pending_stmts);
            self.pending_stmts = saved_pending;
        }
        block.stmts = out;
        self.pop_scope();
    }

    fn rewrite_stmt(&mut self, stmt: &mut Stmt) -> bool {
        match stmt {
            Stmt::Let {
                name,
                ty,
                init,
                span,
                ..
            } => {
                if let Some(cap) = self.rewrite_expr_for_value(init) {
                    if let Some(top) = self.cap_scopes.last_mut() {
                        top.insert(
                            name.clone(),
                            CapBinding {
                                fn_name: cap.fn_name,
                                env_var: cap.env_var,
                                env_struct: cap.env_struct,
                                is_ref_env: false,
                            },
                        );
                    }
                    let _ = (ty, span);
                    return false;
                }
                if let ExprKind::Ident(src) = &init.kind
                    && let Some(cb) = self.lookup_cap(src)
                {
                    if let Some(top) = self.cap_scopes.last_mut() {
                        top.insert(name.clone(), cb);
                    }
                    return false;
                }
                let var_ty = ty.clone().unwrap_or_else(|| self.infer_type(init));
                if let Some(top) = self.scopes.last_mut() {
                    top.insert(name.clone(), var_ty);
                }
                true
            }
            Stmt::Assign { value, span, .. } => {
                if self.rewrite_expr_for_value(value).is_some()
                    || matches!(&value.kind, ExprKind::Ident(n) if self.lookup_cap(n).is_some())
                {
                    self.reject_escape("cannot assign capturing closure to variable", *span);
                }
                true
            }
            Stmt::If {
                cond,
                then_bb,
                else_bb,
                ..
            } => {
                if self.rewrite_expr_for_value(cond).is_some() {
                    self.reject_escape("capturing closure cannot be used as condition", cond.span);
                }
                self.rewrite_block(then_bb);
                if let Some(eb) = else_bb {
                    self.rewrite_block(eb);
                }
                true
            }
            Stmt::While { cond, body, .. } => {
                if self.rewrite_expr_for_value(cond).is_some() {
                    self.reject_escape("capturing closure cannot be used as condition", cond.span);
                }
                self.rewrite_block(body);
                true
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
                ..
            } => {
                let _ = self.rewrite_expr_for_value(start);
                let _ = self.rewrite_expr_for_value(end);
                self.push_scope();
                if let Some(top) = self.scopes.last_mut() {
                    top.insert(var.clone(), Type::I64);
                }
                let old_stmts = std::mem::take(&mut body.stmts);
                let mut out = Vec::with_capacity(old_stmts.len());
                for mut s in old_stmts {
                    let keep = self.rewrite_stmt(&mut s);
                    out.extend(std::mem::take(&mut self.pending_stmts));
                    if keep {
                        out.push(s);
                    }
                }
                body.stmts = out;
                self.pop_scope();
                true
            }
            Stmt::Match { expr, arms, .. } => {
                let _ = self.rewrite_expr_for_value(expr);
                for arm in arms {
                    self.push_scope();
                    self.bind_pattern_vars(&arm.pattern);
                    let old_stmts = std::mem::take(&mut arm.body.stmts);
                    let mut out = Vec::with_capacity(old_stmts.len());
                    for mut s in old_stmts {
                        let keep = self.rewrite_stmt(&mut s);
                        out.extend(std::mem::take(&mut self.pending_stmts));
                        if keep {
                            out.push(s);
                        }
                    }
                    arm.body.stmts = out;
                    self.pop_scope();
                }
                true
            }
            Stmt::Region { body, .. } | Stmt::Unsafe { body, .. } | Stmt::Defer { body, .. } => {
                self.rewrite_block(body);
                true
            }
            Stmt::Return { value, span } => {
                if let Some(e) = value
                    && (self.rewrite_expr_for_value(e).is_some()
                        || matches!(&e.kind, ExprKind::Ident(n) if self.lookup_cap(n).is_some()))
                {
                    self.reject_escape("cannot return a capturing closure from function", *span);
                }
                true
            }
            Stmt::Expr { expr, .. } => {
                let _ = self.rewrite_expr_for_value(expr);
                true
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => true,
        }
    }

    fn bind_pattern_vars(&mut self, pat: &Pattern) {
        if let Pattern::Variant {
            binding: Some(b), ..
        } = pat
            && let Some(top) = self.scopes.last_mut()
        {
            top.insert(b.clone(), Type::I64);
        }
    }

    fn lift_closure(
        &mut self,
        params: Vec<Param>,
        ret_ty: Option<Type>,
        mut body: Block,
        span: Span,
    ) -> (Expr, Option<LiftedCap>) {
        // First recursively expand any nested closures inside this closure body.
        self.push_scope();
        for p in &params {
            if let Some(top) = self.scopes.last_mut() {
                top.insert(p.name.clone(), p.ty.clone());
            }
        }
        let mut inner_free = Vec::new();
        let mut bound: HashSet<String> = params.iter().map(|p| p.name.clone()).collect();
        collect_free_vars(&body, &mut bound, &mut inner_free);
        self.pop_scope();

        let mut captures: Vec<(String, Type)> = Vec::new();
        let mut seen = HashSet::new();
        for name in inner_free {
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(cb) = self.lookup_cap(&name) {
                self.reject_escape(
                    &format!("nested closure cannot capture capturing closure '{}'", name),
                    span,
                );
                let _ = cb;
                continue;
            }
            if let Some(ty) = self.lookup_var(&name) {
                captures.push((name, ty));
            }
        }

        let id = self.next_id;
        self.next_id += 1;
        let fn_name = format!("__closure_{}", id);
        let inferred_ret = ret_ty
            .clone()
            .unwrap_or_else(|| self.infer_block_ret(&params, &body));

        if captures.is_empty() {
            let func = FuncDecl {
                is_pub: true,
                name: fn_name.clone(),
                type_params: Vec::new(),
                type_bounds: Vec::new(),
                params,
                ret_ty: inferred_ret,
                requires: Vec::new(),
                ensures: Vec::new(),
                is_test: false,
                export_name: None,
                body,
                span,
                line: 0,
                file: None,
            };
            self.func_map.insert(fn_name.clone(), func.clone());
            self.new_funcs.push(func);
            return (
                Expr {
                    kind: ExprKind::Ident(fn_name),
                    span,
                },
                None,
            );
        }

        // Capturing closure: build stack env struct + lift fn(__env: ref Env, params...).
        let env_struct = format!("__ClosureEnv_{}", id);
        let env_var = format!("__cl_env_{}", id);
        let cap_names: HashSet<String> = captures.iter().map(|(n, _)| n.clone()).collect();
        let fields: Vec<FieldDecl> = captures
            .iter()
            .map(|(n, t)| FieldDecl {
                is_pub: true,
                name: n.clone(),
                ty: t.clone(),
                span,
            })
            .collect();
        self.new_structs.push(StructDecl {
            is_pub: true,
            name: env_struct.clone(),
            type_params: Vec::new(),
            fields,
            derives: Vec::new(),
            repr: StructRepr::Zev,
            span,
            file: None,
        });
        let mut ftypes = HashMap::new();
        for (n, t) in &captures {
            ftypes.insert(n.clone(), t.clone());
        }
        self.struct_fields.insert(env_struct.clone(), ftypes);

        let mut env_bound: HashSet<String> = params.iter().map(|p| p.name.clone()).collect();
        rewrite_captures_in_block(&mut body, &cap_names, "__env", &mut env_bound);

        let mut lifted_params = Vec::with_capacity(params.len() + 1);
        lifted_params.push(Param {
            name: "__env".to_string(),
            ty: Type::Ref(Box::new(Type::Struct(env_struct.clone()))),
            span,
        });
        lifted_params.extend(params);

        let func = FuncDecl {
            is_pub: true,
            name: fn_name.clone(),
            type_params: Vec::new(),
            type_bounds: Vec::new(),
            params: lifted_params,
            ret_ty: inferred_ret,
            requires: Vec::new(),
            ensures: Vec::new(),
            is_test: false,
            export_name: None,
            body,
            span,
            line: 0,
            file: None,
        };
        self.func_map.insert(fn_name.clone(), func.clone());
        self.new_funcs.push(func);

        let init_fields: Vec<(String, Expr)> = captures
            .iter()
            .map(|(n, _)| {
                (
                    n.clone(),
                    Expr {
                        kind: ExprKind::Ident(n.clone()),
                        span,
                    },
                )
            })
            .collect();
        self.pending_stmts.push(Stmt::Let {
            name: env_var.clone(),
            mutable: false,
            ty: Some(Type::Struct(env_struct.clone())),
            init: Expr {
                kind: ExprKind::StructInit {
                    name: env_struct.clone(),
                    type_args: Vec::new(),
                    fields: init_fields,
                },
                span,
            },
            span,
        });
        (
            Expr {
                kind: ExprKind::Ident(env_var.clone()),
                span,
            },
            Some(LiftedCap {
                fn_name,
                env_var,
                env_struct,
            }),
        )
    }

    fn rewrite_expr_for_value(&mut self, expr: &mut Expr) -> Option<LiftedCap> {
        let span = expr.span;
        if matches!(expr.kind, ExprKind::Closure { .. })
            && let ExprKind::Closure {
                params,
                ret_ty,
                body,
            } = std::mem::replace(&mut expr.kind, ExprKind::Int(0))
        {
            let (replacement, cap) = self.lift_closure(params, ret_ty, body, span);
            *expr = replacement;
            return cap;
        }
        match &mut expr.kind {
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                // Direct call to a local capturing closure variable `f(a, b)`.
                if let Some(cb) = self.lookup_cap(callee) {
                    let mut new_args = Vec::with_capacity(args.len() + 1);
                    new_args.push(self.env_arg_expr(&cb, span));
                    for a in args.drain(..) {
                        let mut a = a;
                        if self.rewrite_expr_for_value(&mut a).is_some() {
                            self.reject_escape(
                                "passing a capturing closure to another capturing closure is not yet supported",
                                a.span,
                            );
                        }
                        new_args.push(a);
                    }
                    *callee = cb.fn_name;
                    type_args.clear();
                    *args = new_args;
                    return None;
                }

                // First expand arguments and detect capturing closures passed to a higher-order fn.
                let mut cap_args: Vec<(usize, LiftedCap, bool)> = Vec::new();
                for (i, a) in args.iter_mut().enumerate() {
                    if let Some(cap) = self.rewrite_expr_for_value(a) {
                        cap_args.push((i, cap, false));
                    } else if let ExprKind::Ident(n) = &a.kind
                        && let Some(cb) = self.lookup_cap(n)
                    {
                        cap_args.push((
                            i,
                            LiftedCap {
                                fn_name: cb.fn_name,
                                env_var: cb.env_var,
                                env_struct: cb.env_struct,
                            },
                            cb.is_ref_env,
                        ));
                    }
                }
                if !cap_args.is_empty() {
                    if self.extern_names.contains(callee.as_str())
                        || callee == "sys_thread_spawn"
                        || !self.func_map.contains_key(callee.as_str())
                    {
                        self.reject_escape(
                            &format!("capturing closure cannot escape to '{}'", callee),
                            span,
                        );
                        return None;
                    }
                    let spec_key: Vec<(usize, String, String)> = cap_args
                        .iter()
                        .map(|(i, c, _)| (*i, c.fn_name.clone(), c.env_struct.clone()))
                        .collect();
                    let spec_name = self.specialize_caller(callee, &cap_args, spec_key, span);
                    for (i, cap, is_ref) in cap_args {
                        args[i] = if is_ref {
                            Expr {
                                kind: ExprKind::Ident(cap.env_var),
                                span: args[i].span,
                            }
                        } else {
                            Expr {
                                kind: ExprKind::Borrow {
                                    mutable: false,
                                    name: cap.env_var,
                                },
                                span: args[i].span,
                            }
                        };
                    }
                    *callee = spec_name;
                }
                None
            }
            ExprKind::StructInit { fields, .. } => {
                for (_, fe) in fields.iter_mut() {
                    if self.rewrite_expr_for_value(fe).is_some()
                        || matches!(&fe.kind, ExprKind::Ident(n) if self.lookup_cap(n).is_some())
                    {
                        self.reject_escape(
                            "cannot store a capturing closure in a struct field",
                            fe.span,
                        );
                    }
                }
                None
            }
            ExprKind::Field { base, .. } => {
                let _ = self.rewrite_expr_for_value(base);
                None
            }
            ExprKind::Unary { expr: inner, .. }
            | ExprKind::Try(inner)
            | ExprKind::Cast { expr: inner, .. } => {
                let _ = self.rewrite_expr_for_value(inner);
                None
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                let _ = self.rewrite_expr_for_value(lhs);
                let _ = self.rewrite_expr_for_value(rhs);
                None
            }
            ExprKind::If {
                cond,
                then_expr,
                else_expr,
            } => {
                let _ = self.rewrite_expr_for_value(cond);
                let _ = self.rewrite_expr_for_value(then_expr);
                let _ = self.rewrite_expr_for_value(else_expr);
                None
            }
            ExprKind::StrInterp(parts) => {
                for p in parts {
                    if let StrPart::Expr(e) = p {
                        let _ = self.rewrite_expr_for_value(e);
                    }
                }
                None
            }
            ExprKind::VariantInit {
                payload: Some(p), ..
            } => {
                let _ = self.rewrite_expr_for_value(p);
                None
            }
            ExprKind::Int(_)
            | ExprKind::FloatBits(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Ident(_)
            | ExprKind::Borrow { .. }
            | ExprKind::VariantInit { payload: None, .. } => None,
            ExprKind::Closure { .. } => unreachable!(),
        }
    }

    fn specialize_caller(
        &mut self,
        callee: &str,
        cap_args: &[(usize, LiftedCap, bool)],
        spec_key: Vec<(usize, String, String)>,
        call_span: Span,
    ) -> String {
        if let Some(existing) = self.spec_cache.get(&(callee.to_string(), spec_key.clone())) {
            return existing.clone();
        }
        let mut cloned = self
            .func_map
            .get(callee)
            .expect("checked in caller")
            .clone();
        let spec_name = format!("{}__cl_{}", callee, self.next_spec_id);
        self.next_spec_id += 1;
        cloned.name = spec_name.clone();
        cloned.is_pub = true;
        cloned.export_name = None;

        let mut env_params: HashMap<String, CapBinding> = HashMap::new();
        for (i, cap, _) in cap_args {
            let Some(p) = cloned.params.get_mut(*i) else {
                self.reject_escape(
                    "argument index out of range for capturing closure",
                    call_span,
                );
                continue;
            };
            if !matches!(p.ty, Type::Fn(_, _)) {
                self.reject_escape(
                    &format!(
                        "parameter '{}' of '{}' expects '{}', not a capturing closure",
                        p.name,
                        callee,
                        p.ty.name()
                    ),
                    call_span,
                );
                continue;
            }
            let pname = p.name.clone();
            p.ty = Type::Ref(Box::new(Type::Struct(cap.env_struct.clone())));
            env_params.insert(
                pname.clone(),
                CapBinding {
                    fn_name: cap.fn_name.clone(),
                    env_var: pname,
                    env_struct: cap.env_struct.clone(),
                    is_ref_env: true,
                },
            );
        }

        // Process the specialized body so calls to `f(x)` (and nested forwarding `inner(x, f)`) rewrite cleanly.
        let saved_scopes = std::mem::take(&mut self.scopes);
        let saved_caps = std::mem::take(&mut self.cap_scopes);
        let saved_pending = std::mem::take(&mut self.pending_stmts);
        let mut top = HashMap::new();
        for p in &cloned.params {
            top.insert(p.name.clone(), p.ty.clone());
        }
        self.scopes.push(top);
        self.cap_scopes.push(env_params);
        self.rewrite_block(&mut cloned.body);
        self.scopes = saved_scopes;
        self.cap_scopes = saved_caps;
        self.pending_stmts = saved_pending;

        self.spec_cache
            .insert((callee.to_string(), spec_key), spec_name.clone());
        self.func_map.insert(spec_name.clone(), cloned.clone());
        self.new_funcs.push(cloned);
        spec_name
    }
}

fn program_has_closures(program: &Program) -> bool {
    program.functions.iter().any(|f| block_has_closure(&f.body))
}

fn block_has_closure(b: &Block) -> bool {
    b.stmts.iter().any(|s| match s {
        Stmt::Let { init, .. } => expr_has_closure(init),
        Stmt::Assign { value, .. } => expr_has_closure(value),
        Stmt::If {
            cond,
            then_bb,
            else_bb,
            ..
        } => {
            expr_has_closure(cond)
                || block_has_closure(then_bb)
                || else_bb.as_ref().is_some_and(block_has_closure)
        }
        Stmt::While { cond, body, .. } => expr_has_closure(cond) || block_has_closure(body),
        Stmt::ForRange {
            start, end, body, ..
        } => expr_has_closure(start) || expr_has_closure(end) || block_has_closure(body),
        Stmt::Match { expr, arms, .. } => {
            expr_has_closure(expr) || arms.iter().any(|a| block_has_closure(&a.body))
        }
        Stmt::Region { body, .. } | Stmt::Unsafe { body, .. } | Stmt::Defer { body, .. } => {
            block_has_closure(body)
        }
        Stmt::Return { value: Some(e), .. } | Stmt::Expr { expr: e, .. } => expr_has_closure(e),
        _ => false,
    })
}

fn expr_has_closure(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Closure { .. } => true,
        ExprKind::Call { args, .. } => args.iter().any(expr_has_closure),
        ExprKind::StructInit { fields, .. } => fields.iter().any(|(_, v)| expr_has_closure(v)),
        ExprKind::Field { base, .. } => expr_has_closure(base),
        ExprKind::Unary { expr, .. } | ExprKind::Try(expr) | ExprKind::Cast { expr, .. } => {
            expr_has_closure(expr)
        }
        ExprKind::Binary { lhs, rhs, .. } => expr_has_closure(lhs) || expr_has_closure(rhs),
        ExprKind::If {
            cond,
            then_expr,
            else_expr,
        } => expr_has_closure(cond) || expr_has_closure(then_expr) || expr_has_closure(else_expr),
        ExprKind::StrInterp(parts) => parts.iter().any(|p| match p {
            StrPart::Expr(ex) => expr_has_closure(ex),
            StrPart::Lit(_) => false,
        }),
        ExprKind::VariantInit {
            payload: Some(p), ..
        } => expr_has_closure(p),
        _ => false,
    }
}

fn collect_free_vars(block: &Block, bound: &mut HashSet<String>, out: &mut Vec<String>) {
    let mut local_bound = bound.clone();
    for s in &block.stmts {
        match s {
            Stmt::Let { name, init, .. } => {
                collect_free_expr(init, &local_bound, out);
                local_bound.insert(name.clone());
            }
            Stmt::Assign { target, value, .. } => {
                match target {
                    AssignTarget::Var(n) => {
                        if !local_bound.contains(n) {
                            out.push(n.clone());
                        }
                    }
                    AssignTarget::Field { base, .. } => {
                        if !local_bound.contains(base) {
                            out.push(base.clone());
                        }
                    }
                }
                collect_free_expr(value, &local_bound, out);
            }
            Stmt::If {
                cond,
                then_bb,
                else_bb,
                ..
            } => {
                collect_free_expr(cond, &local_bound, out);
                collect_free_vars(then_bb, &mut local_bound.clone(), out);
                if let Some(eb) = else_bb {
                    collect_free_vars(eb, &mut local_bound.clone(), out);
                }
            }
            Stmt::While { cond, body, .. } => {
                collect_free_expr(cond, &local_bound, out);
                collect_free_vars(body, &mut local_bound.clone(), out);
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
                ..
            } => {
                collect_free_expr(start, &local_bound, out);
                collect_free_expr(end, &local_bound, out);
                let mut b = local_bound.clone();
                b.insert(var.clone());
                collect_free_vars(body, &mut b, out);
            }
            Stmt::Match { expr, arms, .. } => {
                collect_free_expr(expr, &local_bound, out);
                for arm in arms {
                    let mut b = local_bound.clone();
                    if let Pattern::Variant {
                        binding: Some(n), ..
                    } = &arm.pattern
                    {
                        b.insert(n.clone());
                    }
                    collect_free_vars(&arm.body, &mut b, out);
                }
            }
            Stmt::Region { body, .. } | Stmt::Unsafe { body, .. } | Stmt::Defer { body, .. } => {
                collect_free_vars(body, &mut local_bound.clone(), out);
            }
            Stmt::Return { value: Some(e), .. } | Stmt::Expr { expr: e, .. } => {
                collect_free_expr(e, &local_bound, out);
            }
            _ => {}
        }
    }
}

fn collect_free_expr(expr: &Expr, bound: &HashSet<String>, out: &mut Vec<String>) {
    match &expr.kind {
        ExprKind::Ident(n) => {
            if !bound.contains(n) {
                out.push(n.clone());
            }
        }
        ExprKind::Borrow { name, .. } => {
            if !bound.contains(name) {
                out.push(name.clone());
            }
        }
        ExprKind::Call { callee, args, .. } => {
            if !bound.contains(callee) {
                out.push(callee.clone());
            }
            for a in args {
                collect_free_expr(a, bound, out);
            }
        }
        ExprKind::StructInit { fields, .. } => {
            for (_, v) in fields {
                collect_free_expr(v, bound, out);
            }
        }
        ExprKind::Field { base, .. } => collect_free_expr(base, bound, out),
        ExprKind::Unary { expr: inner, .. }
        | ExprKind::Try(inner)
        | ExprKind::Cast { expr: inner, .. } => collect_free_expr(inner, bound, out),
        ExprKind::Binary { lhs, rhs, .. } => {
            collect_free_expr(lhs, bound, out);
            collect_free_expr(rhs, bound, out);
        }
        ExprKind::If {
            cond,
            then_expr,
            else_expr,
        } => {
            collect_free_expr(cond, bound, out);
            collect_free_expr(then_expr, bound, out);
            collect_free_expr(else_expr, bound, out);
        }
        ExprKind::StrInterp(parts) => {
            for p in parts {
                if let StrPart::Expr(e) = p {
                    collect_free_expr(e, bound, out);
                }
            }
        }
        ExprKind::VariantInit {
            payload: Some(p), ..
        } => collect_free_expr(p, bound, out),
        ExprKind::Closure { params, body, .. } => {
            let mut b = bound.clone();
            for p in params {
                b.insert(p.name.clone());
            }
            collect_free_vars(body, &mut b, out);
        }
        _ => {}
    }
}

fn rewrite_captures_in_block(
    block: &mut Block,
    caps: &HashSet<String>,
    env_param: &str,
    bound: &mut HashSet<String>,
) {
    let mut local_bound = bound.clone();
    for s in &mut block.stmts {
        match s {
            Stmt::Let { name, init, .. } => {
                rewrite_captures_in_expr(init, caps, env_param, &local_bound);
                local_bound.insert(name.clone());
            }
            Stmt::Assign { value, .. } => {
                rewrite_captures_in_expr(value, caps, env_param, &local_bound);
            }
            Stmt::If {
                cond,
                then_bb,
                else_bb,
                ..
            } => {
                rewrite_captures_in_expr(cond, caps, env_param, &local_bound);
                rewrite_captures_in_block(then_bb, caps, env_param, &mut local_bound.clone());
                if let Some(eb) = else_bb {
                    rewrite_captures_in_block(eb, caps, env_param, &mut local_bound.clone());
                }
            }
            Stmt::While { cond, body, .. } => {
                rewrite_captures_in_expr(cond, caps, env_param, &local_bound);
                rewrite_captures_in_block(body, caps, env_param, &mut local_bound.clone());
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
                ..
            } => {
                rewrite_captures_in_expr(start, caps, env_param, &local_bound);
                rewrite_captures_in_expr(end, caps, env_param, &local_bound);
                let mut b = local_bound.clone();
                b.insert(var.clone());
                rewrite_captures_in_block(body, caps, env_param, &mut b);
            }
            Stmt::Match { expr, arms, .. } => {
                rewrite_captures_in_expr(expr, caps, env_param, &local_bound);
                for arm in arms {
                    let mut b = local_bound.clone();
                    if let Pattern::Variant {
                        binding: Some(n), ..
                    } = &arm.pattern
                    {
                        b.insert(n.clone());
                    }
                    rewrite_captures_in_block(&mut arm.body, caps, env_param, &mut b);
                }
            }
            Stmt::Region { body, .. } | Stmt::Unsafe { body, .. } | Stmt::Defer { body, .. } => {
                rewrite_captures_in_block(body, caps, env_param, &mut local_bound.clone());
            }
            Stmt::Return { value: Some(e), .. } | Stmt::Expr { expr: e, .. } => {
                rewrite_captures_in_expr(e, caps, env_param, &local_bound);
            }
            _ => {}
        }
    }
}

fn rewrite_captures_in_expr(
    expr: &mut Expr,
    caps: &HashSet<String>,
    env_param: &str,
    bound: &HashSet<String>,
) {
    let span = expr.span;
    if let ExprKind::Ident(n) = &expr.kind
        && caps.contains(n)
        && !bound.contains(n)
    {
        let field = n.clone();
        expr.kind = ExprKind::Field {
            base: Box::new(Expr {
                kind: ExprKind::Ident(env_param.to_string()),
                span,
            }),
            field,
        };
        return;
    }
    match &mut expr.kind {
        ExprKind::Call { args, .. } => {
            for a in args {
                rewrite_captures_in_expr(a, caps, env_param, bound);
            }
        }
        ExprKind::StructInit { fields, .. } => {
            for (_, v) in fields {
                rewrite_captures_in_expr(v, caps, env_param, bound);
            }
        }
        ExprKind::Field { base, .. } => rewrite_captures_in_expr(base, caps, env_param, bound),
        ExprKind::Unary { expr: inner, .. }
        | ExprKind::Try(inner)
        | ExprKind::Cast { expr: inner, .. } => {
            rewrite_captures_in_expr(inner, caps, env_param, bound);
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            rewrite_captures_in_expr(lhs, caps, env_param, bound);
            rewrite_captures_in_expr(rhs, caps, env_param, bound);
        }
        ExprKind::If {
            cond,
            then_expr,
            else_expr,
        } => {
            rewrite_captures_in_expr(cond, caps, env_param, bound);
            rewrite_captures_in_expr(then_expr, caps, env_param, bound);
            rewrite_captures_in_expr(else_expr, caps, env_param, bound);
        }
        ExprKind::StrInterp(parts) => {
            for p in parts {
                if let StrPart::Expr(e) = p {
                    rewrite_captures_in_expr(e, caps, env_param, bound);
                }
            }
        }
        ExprKind::VariantInit {
            payload: Some(p), ..
        } => rewrite_captures_in_expr(p, caps, env_param, bound),
        _ => {}
    }
}
