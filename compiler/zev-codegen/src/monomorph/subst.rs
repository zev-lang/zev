use std::collections::{HashMap, HashSet};

use zev_syntax::ast::*;

pub(super) fn unify_type_param(
    pattern: &TypeExpr,
    concrete: &TypeExpr,
    params: &HashSet<&str>,
    resolved: &mut HashMap<String, TypeExpr>,
) {
    match (pattern, concrete) {
        (TypeExpr::Named { name, args }, _) if args.is_empty() && params.contains(name.as_str()) => {
            resolved.entry(name.clone()).or_insert_with(|| concrete.clone());
        }
        (
            TypeExpr::Named { name: pn, args: pa },
            TypeExpr::Named { name: cn, args: ca },
        ) if pn == cn && pa.len() == ca.len() => {
            for (a, b) in pa.iter().zip(ca.iter()) {
                if let (TypeArg::Type(ta), TypeArg::Type(tb)) = (a, b) {
                    unify_type_param(ta, tb, params, resolved);
                }
            }
        }
        (TypeExpr::View { inner: pi, .. }, TypeExpr::View { inner: ci, .. })
        | (TypeExpr::RawPtr { inner: pi, .. }, TypeExpr::RawPtr { inner: ci, .. })
        | (TypeExpr::Array { elem: pi, .. }, TypeExpr::Array { elem: ci, .. }) => {
            unify_type_param(pi, ci, params, resolved);
        }
        (
            TypeExpr::ErrorUnion { ok: po, err: pe },
            TypeExpr::ErrorUnion { ok: co, err: ce },
        ) => {
            unify_type_param(po, co, params, resolved);
            unify_type_param(pe, ce, params, resolved);
        }
        (TypeExpr::Tuple(ps), TypeExpr::Tuple(cs)) if ps.len() == cs.len() => {
            for (p, c) in ps.iter().zip(cs.iter()) {
                unify_type_param(p, c, params, resolved);
            }
        }
        (
            TypeExpr::Fn {
                params: pp,
                ret: pr,
            },
            TypeExpr::Fn {
                params: cp,
                ret: cr,
            },
        ) if pp.len() == cp.len() => {
            for (p, c) in pp.iter().zip(cp.iter()) {
                unify_type_param(p, c, params, resolved);
            }
            unify_type_param(pr, cr, params, resolved);
        }
        _ => {}
    }
}

pub(super) fn has_type_generics(generics: &[GenericParam]) -> bool {
    generics.iter().any(|g| g.type_name().is_some())
}

pub(super) fn build_subst(generics: &[GenericParam], concrete: &[TypeExpr]) -> HashMap<String, TypeExpr> {
    let mut map = HashMap::new();
    let mut idx = 0;
    for g in generics {
        if let Some(name) = g.type_name() {
            if let Some(ty) = concrete.get(idx) {
                map.insert(name.to_string(), ty.clone());
            }
            idx += 1;
        }
    }
    map
}

pub(crate) fn mangle_type_name(base: &str, args: &[TypeExpr]) -> String {
    let mut out = base.to_string();
    for arg in args {
        out.push_str("__");
        out.push_str(&mangle_type(arg));
    }
    out
}

fn mangle_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Unit => "unit".to_string(),
        TypeExpr::Never => "never".to_string(),
        TypeExpr::SelfType => "Self".to_string(),
        TypeExpr::Named { name, args } => {
            if args.is_empty() {
                sanitize_ident(name)
            } else {
                let mut s = sanitize_ident(name);
                for a in args {
                    s.push('_');
                    match a {
                        TypeArg::Type(t) => s.push_str(&mangle_type(t)),
                        TypeArg::Int(n) => s.push_str(&sanitize_ident(n)),
                    }
                }
                s
            }
        }
        TypeExpr::View { inner, .. } => format!("view_{}", mangle_type(inner)),
        TypeExpr::RawPtr { is_mut, inner } => {
            if *is_mut {
                format!("ptr_mut_{}", mangle_type(inner))
            } else {
                format!("ptr_{}", mangle_type(inner))
            }
        }
        TypeExpr::Array { elem, len } => {
            let lstr = match len.as_ref() {
                Expr::Int(n) => sanitize_ident(n),
                _ => "dyn".to_string(),
            };
            format!("arr_{lstr}_{}", mangle_type(elem))
        }
        TypeExpr::ErrorUnion { ok, err } => {
            format!("res_{}_{}", mangle_type(ok), mangle_type(err))
        }
        TypeExpr::Tuple(items) => {
            let parts: Vec<String> = items.iter().map(mangle_type).collect();
            format!("tup_{}", parts.join("_"))
        }
        TypeExpr::Fn { params, ret } => {
            let parts: Vec<String> = params.iter().map(mangle_type).collect();
            format!("fn_{}_r_{}", parts.join("_"), mangle_type(ret))
        }
    }
}

fn sanitize_ident(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '_' {
            out.push_str("_u");
        } else if c.is_ascii_alphanumeric() {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    out
}

pub(super) fn subst_type(ty: &TypeExpr, subst: &HashMap<String, TypeExpr>) -> TypeExpr {
    match ty {
        TypeExpr::Named { name, args } => {
            if args.is_empty()
                && let Some(rep) = subst.get(name) {
                    return rep.clone();
                }
            TypeExpr::Named {
                name: name.clone(),
                args: args
                    .iter()
                    .map(|a| match a {
                        TypeArg::Type(t) => TypeArg::Type(subst_type(t, subst)),
                        TypeArg::Int(n) => TypeArg::Int(n.clone()),
                    })
                    .collect(),
            }
        }
        TypeExpr::View { region, inner } => TypeExpr::View {
            region: region.clone(),
            inner: Box::new(subst_type(inner, subst)),
        },
        TypeExpr::RawPtr { is_mut, inner } => TypeExpr::RawPtr {
            is_mut: *is_mut,
            inner: Box::new(subst_type(inner, subst)),
        },
        TypeExpr::Array { elem, len } => TypeExpr::Array {
            elem: Box::new(subst_type(elem, subst)),
            len: Box::new(subst_expr(len, subst)),
        },
        TypeExpr::ErrorUnion { ok, err } => TypeExpr::ErrorUnion {
            ok: Box::new(subst_type(ok, subst)),
            err: Box::new(subst_type(err, subst)),
        },
        TypeExpr::Tuple(items) => {
            TypeExpr::Tuple(items.iter().map(|t| subst_type(t, subst)).collect())
        }
        TypeExpr::Fn { params, ret } => TypeExpr::Fn {
            params: params.iter().map(|p| subst_type(p, subst)).collect(),
            ret: Box::new(subst_type(ret, subst)),
        },
        other => other.clone(),
    }
}

pub(super) fn subst_fn(f: &FnDecl, subst: &HashMap<String, TypeExpr>) -> FnDecl {
    FnDecl {
        attrs: f.attrs.clone(),
        is_pub: f.is_pub,
        is_const: f.is_const,
        module_name: f.module_name.clone(),
        name: f.name.clone(),
        generics: f.generics.clone(),
        params: f
            .params
            .iter()
            .map(|p| Param {
                intent: p.intent,
                name: p.name.clone(),
                ty: p.ty.as_ref().map(|t| subst_type(t, subst)),
                span: p.span,
            })
            .collect(),
        ret_type: f.ret_type.as_ref().map(|t| subst_type(t, subst)),
        contracts: f
            .contracts
            .iter()
            .map(|c| Contract {
                is_ensures: c.is_ensures,
                expr: subst_expr(&c.expr, subst),
                span: c.span,
            })
            .collect(),
        body: f.body.as_ref().map(|b| subst_block(b, subst)),
        span: f.span,
    }
}

pub(super) fn subst_block(b: &Block, subst: &HashMap<String, TypeExpr>) -> Block {
    Block {
        stmts: b.stmts.iter().map(|s| subst_stmt(s, subst)).collect(),
        span: b.span,
    }
}

fn subst_stmt(s: &Stmt, subst: &HashMap<String, TypeExpr>) -> Stmt {
    match s {
        Stmt::Binding {
            is_var,
            is_const,
            pattern,
            ty,
            value,
            span,
        } => Stmt::Binding {
            is_var: *is_var,
            is_const: *is_const,
            pattern: pattern.clone(),
            ty: ty.as_ref().map(|t| subst_type(t, subst)),
            value: subst_expr(value, subst),
            span: *span,
        },
        Stmt::Assign {
            target,
            op,
            value,
            span,
        } => Stmt::Assign {
            target: subst_expr(target, subst),
            op: op.clone(),
            value: subst_expr(value, subst),
            span: *span,
        },
        Stmt::Return(e, span) => Stmt::Return(e.as_ref().map(|x| subst_expr(x, subst)), *span),
        Stmt::Defer(e, span) => Stmt::Defer(subst_expr(e, subst), *span),
        Stmt::If {
            cond,
            then_block,
            else_branch,
            span,
        } => Stmt::If {
            cond: subst_expr(cond, subst),
            then_block: subst_block(then_block, subst),
            else_branch: else_branch
                .as_ref()
                .map(|eb| Box::new(subst_stmt(eb, subst))),
            span: *span,
        },
        Stmt::For {
            var_name,
            iter,
            body,
            span,
        } => Stmt::For {
            var_name: var_name.clone(),
            iter: subst_expr(iter, subst),
            body: subst_block(body, subst),
            span: *span,
        },
        Stmt::While { cond, body, span } => Stmt::While {
            cond: subst_expr(cond, subst),
            body: subst_block(body, subst),
            span: *span,
        },
        Stmt::Loop { body, span } => Stmt::Loop {
            body: subst_block(body, subst),
            span: *span,
        },
        Stmt::Match {
            scrutinee,
            arms,
            span,
        } => Stmt::Match {
            scrutinee: subst_expr(scrutinee, subst),
            arms: arms
                .iter()
                .map(|a| MatchArm {
                    pattern: a.pattern.clone(),
                    body: match &a.body {
                        MatchBody::Expr(e) => MatchBody::Expr(subst_expr(e, subst)),
                        MatchBody::Block(b) => MatchBody::Block(subst_block(b, subst)),
                    },
                    span: a.span,
                })
                .collect(),
            span: *span,
        },
        Stmt::Region {
            name,
            init,
            body,
            span,
        } => Stmt::Region {
            name: name.clone(),
            init: subst_expr(init, subst),
            body: subst_block(body, subst),
            span: *span,
        },
        Stmt::Unsafe { body, span } => Stmt::Unsafe {
            body: subst_block(body, subst),
            span: *span,
        },
        Stmt::Expr(e, span) => Stmt::Expr(subst_expr(e, subst), *span),
        Stmt::Break(_) | Stmt::Continue(_) => s.clone(),
    }
}

fn subst_expr(e: &Expr, subst: &HashMap<String, TypeExpr>) -> Expr {
    match e {
        Expr::Tuple(items) => Expr::Tuple(items.iter().map(|x| subst_expr(x, subst)).collect()),
        Expr::Array(items) => Expr::Array(items.iter().map(|x| subst_expr(x, subst)).collect()),
        Expr::StructLit { name, args, fields } => Expr::StructLit {
            name: name.clone(),
            args: args
                .iter()
                .map(|a| match a {
                    TypeArg::Type(t) => TypeArg::Type(subst_type(t, subst)),
                    TypeArg::Int(n) => TypeArg::Int(n.clone()),
                })
                .collect(),
            fields: fields
                .iter()
                .map(|(k, v)| (k.clone(), subst_expr(v, subst)))
                .collect(),
        },
        Expr::Closure { params, ret, body } => Expr::Closure {
            params: params
                .iter()
                .map(|p| Param {
                    intent: p.intent,
                    name: p.name.clone(),
                    ty: p.ty.as_ref().map(|t| subst_type(t, subst)),
                    span: p.span,
                })
                .collect(),
            ret: ret.as_ref().map(|r| subst_type(r, subst)),
            body: subst_block(body, subst),
        },
        Expr::Match { scrutinee, arms } => Expr::Match {
            scrutinee: Box::new(subst_expr(scrutinee, subst)),
            arms: arms
                .iter()
                .map(|a| MatchArm {
                    pattern: a.pattern.clone(),
                    body: match &a.body {
                        MatchBody::Expr(ex) => MatchBody::Expr(subst_expr(ex, subst)),
                        MatchBody::Block(b) => MatchBody::Block(subst_block(b, subst)),
                    },
                    span: a.span,
                })
                .collect(),
        },
        Expr::FString(parts) => Expr::FString(
            parts
                .iter()
                .map(|p| match p {
                    FStringPart::Literal(s) => FStringPart::Literal(s.clone()),
                    FStringPart::Expr(e) => FStringPart::Expr(subst_expr(e, subst)),
                })
                .collect(),
        ),
        Expr::If {
            cond,
            then_block,
            else_expr,
        } => Expr::If {
            cond: Box::new(subst_expr(cond, subst)),
            then_block: subst_block(then_block, subst),
            else_expr: else_expr.as_ref().map(|el| Box::new(subst_expr(el, subst))),
        },
        Expr::Block(b) => Expr::Block(subst_block(b, subst)),
        Expr::Unary { op, expr } => Expr::Unary {
            op: op.clone(),
            expr: Box::new(subst_expr(expr, subst)),
        },
        Expr::Binary { left, op, right } => Expr::Binary {
            left: Box::new(subst_expr(left, subst)),
            op: op.clone(),
            right: Box::new(subst_expr(right, subst)),
        },
        Expr::Range {
            start,
            end,
            inclusive,
        } => Expr::Range {
            start: Box::new(subst_expr(start, subst)),
            end: Box::new(subst_expr(end, subst)),
            inclusive: *inclusive,
        },
        Expr::Cast { expr, ty } => Expr::Cast {
            expr: Box::new(subst_expr(expr, subst)),
            ty: subst_type(ty, subst),
        },
        Expr::Try(inner) => Expr::Try(Box::new(subst_expr(inner, subst))),
        Expr::Field { obj, name } => Expr::Field {
            obj: Box::new(subst_expr(obj, subst)),
            name: name.clone(),
        },
        Expr::Index { obj, index } => Expr::Index {
            obj: Box::new(subst_expr(obj, subst)),
            index: Box::new(subst_expr(index, subst)),
        },
        Expr::Call {
            callee,
            type_args,
            args,
        } => Expr::Call {
            callee: Box::new(subst_expr(callee, subst)),
            type_args: type_args
                .iter()
                .map(|a| match a {
                    TypeArg::Type(t) => TypeArg::Type(subst_type(t, subst)),
                    TypeArg::Int(n) => TypeArg::Int(n.clone()),
                })
                .collect(),
            args: args
                .iter()
                .map(|a| CallArg {
                    label: a.label.clone(),
                    intent: a.intent,
                    value: subst_expr(&a.value, subst),
                })
                .collect(),
        },
        Expr::GenericRef { obj, name, args } => Expr::GenericRef {
            obj: obj.as_ref().map(|o| Box::new(subst_expr(o, subst))),
            name: name.clone(),
            args: args
                .iter()
                .map(|a| match a {
                    TypeArg::Type(t) => TypeArg::Type(subst_type(t, subst)),
                    TypeArg::Int(n) => TypeArg::Int(n.clone()),
                })
                .collect(),
        },
        other => other.clone(),
    }
}
