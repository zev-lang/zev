use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::diag::{Diagnostic, Span};

/// Monomorphize all generic structs (`struct S[T]`) and generic functions (`fn f[T](...)`)
/// into concrete mangled definitions (`S__i64`, `f__i64`) before semantic analysis and codegen.
pub fn monomorphize(program: &mut Program) -> Result<(), Vec<Diagnostic>> {
    let mut struct_templates: HashMap<String, StructDecl> = HashMap::new();
    let mut concrete_structs: Vec<StructDecl> = Vec::new();
    let mut instantiated_structs: HashSet<String> = HashSet::new();
    let mut diags: Vec<Diagnostic> = Vec::new();

    for s in program.structs.drain(..) {
        if s.type_params.is_empty() {
            concrete_structs.push(s);
        } else {
            struct_templates.insert(s.name.clone(), s);
        }
    }

    let mut templates: HashMap<String, FuncDecl> = HashMap::new();
    let mut concrete: Vec<FuncDecl> = Vec::new();
    let mut instantiated: HashSet<String> = HashSet::new();

    for f in program.functions.drain(..) {
        if f.type_params.is_empty() {
            concrete.push(f);
        } else {
            templates.insert(f.name.clone(), f);
        }
    }

    if templates.is_empty() && struct_templates.is_empty() {
        program.structs = concrete_structs;
        program.functions = concrete;
        return Ok(());
    }

    let mut queue: Vec<FuncDecl> = Vec::new();
    for f in &mut concrete {
        rewrite_func_calls(
            f,
            &templates,
            &struct_templates,
            &mut instantiated,
            &mut instantiated_structs,
            &mut concrete_structs,
            &mut queue,
            &mut diags,
        );
    }

    let mut i = 0;
    while i < queue.len() {
        let mut f = queue[i].clone();
        rewrite_func_calls(
            &mut f,
            &templates,
            &struct_templates,
            &mut instantiated,
            &mut instantiated_structs,
            &mut concrete_structs,
            &mut queue,
            &mut diags,
        );
        queue[i] = f;
        i += 1;
    }

    concrete.extend(queue);
    program.structs = concrete_structs;
    program.functions = concrete;

    if diags.is_empty() {
        Ok(())
    } else {
        Err(diags)
    }
}

fn mangle(name: &str, type_args: &[Type]) -> String {
    let args: Vec<String> = type_args.iter().map(mangle_ty).collect();
    format!("{}__{}", name, args.join("_"))
}

fn mangle_ty(ty: &Type) -> String {
    match ty {
        Type::I64 => "i64".to_string(),
        Type::I32 => "i32".to_string(),
        Type::U64 => "u64".to_string(),
        Type::U8 => "u8".to_string(),
        Type::F64 => "f64".to_string(),
        Type::Bool => "bool".to_string(),
        Type::Str => "str".to_string(),
        Type::Unit => "unit".to_string(),
        Type::Vec(elem) => format!("Vec_{}", mangle_ty(elem)),
        Type::StrBuf => "StrBuf".to_string(),
        Type::OptionI64 => "Option_i64".to_string(),
        Type::ResultI64 => "Result_i64_i64".to_string(),
        Type::Struct(n) | Type::Enum(n) | Type::TypeParam(n) => n.clone(),
        Type::Ref(t) => format!("ref_{}", mangle_ty(t)),
        Type::Mut(t) => format!("mut_{}", mangle_ty(t)),
    }
}

fn subst_type(ty: &Type, map: &HashMap<String, Type>) -> Type {
    match ty {
        Type::TypeParam(n) => map.get(n).cloned().unwrap_or_else(|| ty.clone()),
        Type::Struct(n) => map.get(n).cloned().unwrap_or_else(|| ty.clone()),
        Type::Ref(inner) => Type::Ref(Box::new(subst_type(inner, map))),
        Type::Mut(inner) => Type::Mut(Box::new(subst_type(inner, map))),
        Type::Vec(inner) => Type::Vec(Box::new(subst_type(inner, map))),
        other => other.clone(),
    }
}

fn instantiate(
    tpl: &FuncDecl,
    type_args: &[Type],
    mangled: String,
    span: Span,
    diags: &mut Vec<Diagnostic>,
) -> FuncDecl {
    if type_args.len() != tpl.type_params.len() {
        diags.push(Diagnostic::new(
            "Z1006",
            format!(
                "generic function '{}' expects {} type argument(s), found {}",
                tpl.name,
                tpl.type_params.len(),
                type_args.len()
            ),
            span,
        ));
    }
    let map: HashMap<String, Type> = tpl
        .type_params
        .iter()
        .zip(type_args.iter())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    let mut f = tpl.clone();
    f.name = mangled;
    f.type_params.clear();
    for p in &mut f.params {
        p.ty = subst_type(&p.ty, &map);
    }
    f.ret_ty = subst_type(&f.ret_ty, &map);
    subst_block(&mut f.body, &map);
    for r in &mut f.requires {
        subst_expr(r, &map);
    }
    for e in &mut f.ensures {
        subst_expr(e, &map);
    }
    f
}

fn subst_block(block: &mut Block, map: &HashMap<String, Type>) {
    for stmt in &mut block.stmts {
        match stmt {
            Stmt::Let { ty, init, .. } => {
                if let Some(t) = ty {
                    *t = subst_type(t, map);
                }
                subst_expr(init, map);
            }
            Stmt::Assign { value, .. } => subst_expr(value, map),
            Stmt::If {
                cond,
                then_bb,
                else_bb,
                ..
            } => {
                subst_expr(cond, map);
                subst_block(then_bb, map);
                if let Some(eb) = else_bb {
                    subst_block(eb, map);
                }
            }
            Stmt::While { cond, body, .. } => {
                subst_expr(cond, map);
                subst_block(body, map);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                subst_expr(start, map);
                subst_expr(end, map);
                subst_block(body, map);
            }
            Stmt::Match { expr, arms, .. } => {
                subst_expr(expr, map);
                for arm in arms {
                    subst_block(&mut arm.body, map);
                }
            }
            Stmt::Region { body, .. } => subst_block(body, map),
            Stmt::Return { value, .. } => {
                if let Some(e) = value {
                    subst_expr(e, map);
                }
            }
            Stmt::Expr { expr, .. } => subst_expr(expr, map),
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

fn subst_expr(expr: &mut Expr, map: &HashMap<String, Type>) {
    match &mut expr.kind {
        ExprKind::Call {
            type_args, args, ..
        } => {
            for ta in type_args {
                *ta = subst_type(ta, map);
            }
            for a in args {
                subst_expr(a, map);
            }
        }
        ExprKind::Unary { expr: inner, .. }
        | ExprKind::Try(inner)
        | ExprKind::Cast { expr: inner, .. } => subst_expr(inner, map),
        ExprKind::Binary { lhs, rhs, .. } => {
            subst_expr(lhs, map);
            subst_expr(rhs, map);
        }
        ExprKind::Field { base, .. } => subst_expr(base, map),
        ExprKind::StructInit {
            type_args, fields, ..
        } => {
            for ta in type_args {
                *ta = subst_type(ta, map);
            }
            for (_, fe) in fields {
                subst_expr(fe, map);
            }
        }
        ExprKind::VariantInit { payload, .. } => {
            if let Some(p) = payload {
                subst_expr(p, map);
            }
        }
        _ => {}
    }
}

fn rewrite_func_calls(
    func: &mut FuncDecl,
    templates: &HashMap<String, FuncDecl>,
    struct_templates: &HashMap<String, StructDecl>,
    instantiated: &mut HashSet<String>,
    instantiated_structs: &mut HashSet<String>,
    concrete_structs: &mut Vec<StructDecl>,
    queue: &mut Vec<FuncDecl>,
    diags: &mut Vec<Diagnostic>,
) {
    rewrite_block(
        &mut func.body,
        templates,
        struct_templates,
        instantiated,
        instantiated_structs,
        concrete_structs,
        queue,
        diags,
    );
    for r in &mut func.requires {
        rewrite_expr(
            r,
            templates,
            struct_templates,
            instantiated,
            instantiated_structs,
            concrete_structs,
            queue,
            diags,
        );
    }
    for e in &mut func.ensures {
        rewrite_expr(
            e,
            templates,
            struct_templates,
            instantiated,
            instantiated_structs,
            concrete_structs,
            queue,
            diags,
        );
    }
}

fn rewrite_block(
    block: &mut Block,
    templates: &HashMap<String, FuncDecl>,
    struct_templates: &HashMap<String, StructDecl>,
    instantiated: &mut HashSet<String>,
    instantiated_structs: &mut HashSet<String>,
    concrete_structs: &mut Vec<StructDecl>,
    queue: &mut Vec<FuncDecl>,
    diags: &mut Vec<Diagnostic>,
) {
    for stmt in &mut block.stmts {
        match stmt {
            Stmt::Let { init, .. } | Stmt::Assign { value: init, .. } => {
                rewrite_expr(init, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
            }
            Stmt::If {
                cond,
                then_bb,
                else_bb,
                ..
            } => {
                rewrite_expr(cond, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
                rewrite_block(then_bb, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
                if let Some(eb) = else_bb {
                    rewrite_block(eb, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
                }
            }
            Stmt::While { cond, body, .. } => {
                rewrite_expr(cond, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
                rewrite_block(body, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                rewrite_expr(start, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
                rewrite_expr(end, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
                rewrite_block(body, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
            }
            Stmt::Match { expr, arms, .. } => {
                rewrite_expr(expr, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
                for arm in arms {
                    rewrite_block(&mut arm.body, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
                }
            }
            Stmt::Region { body, .. } => {
                rewrite_block(body, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
            }
            Stmt::Return { value, .. } => {
                if let Some(e) = value {
                    rewrite_expr(e, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
                }
            }
            Stmt::Expr { expr, .. } => {
                rewrite_expr(expr, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

fn rewrite_expr(
    expr: &mut Expr,
    templates: &HashMap<String, FuncDecl>,
    struct_templates: &HashMap<String, StructDecl>,
    instantiated: &mut HashSet<String>,
    instantiated_structs: &mut HashSet<String>,
    concrete_structs: &mut Vec<StructDecl>,
    queue: &mut Vec<FuncDecl>,
    diags: &mut Vec<Diagnostic>,
) {
    let span = expr.span;
    match &mut expr.kind {
        ExprKind::Call {
            callee,
            type_args,
            args,
        } => {
            for a in args.iter_mut() {
                rewrite_expr(a, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
            }
            if !type_args.is_empty() && callee != "vec_new" {
                if let Some(tpl) = templates.get(callee.as_str()) {
                    let mangled = mangle(callee, type_args);
                    if instantiated.insert(mangled.clone()) {
                        let inst = instantiate(tpl, type_args, mangled.clone(), span, diags);
                        queue.push(inst);
                    }
                    *callee = mangled;
                    type_args.clear();
                } else {
                    diags.push(Diagnostic::new(
                        "Z1004",
                        format!("unknown generic function '{}'", callee),
                        span,
                    ));
                }
            }
        }
        ExprKind::Cast { expr: inner, .. } => {
            rewrite_expr(inner, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
        }
        ExprKind::Unary { expr: inner, .. } | ExprKind::Try(inner) => {
            rewrite_expr(inner, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            rewrite_expr(lhs, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
            rewrite_expr(rhs, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
        }
        ExprKind::Field { base, .. } => {
            rewrite_expr(base, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
        }
        ExprKind::StructInit {
            name,
            type_args,
            fields,
        } => {
            for (_, fe) in fields.iter_mut() {
                rewrite_expr(fe, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
            }
            if !type_args.is_empty() {
                if let Some(stpl) = struct_templates.get(name.as_str()) {
                    if type_args.len() != stpl.type_params.len() {
                        diags.push(Diagnostic::new(
                            "Z1006",
                            format!(
                                "generic struct '{}' expects {} type argument(s), found {}",
                                stpl.name,
                                stpl.type_params.len(),
                                type_args.len()
                            ),
                            span,
                        ));
                    }
                    let mangled = mangle(name, type_args);
                    if instantiated_structs.insert(mangled.clone()) {
                        let map: HashMap<String, Type> = stpl
                            .type_params
                            .iter()
                            .zip(type_args.iter())
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect();
                        let mut s = stpl.clone();
                        s.name = mangled.clone();
                        s.type_params.clear();
                        for f in &mut s.fields {
                            f.ty = subst_type(&f.ty, &map);
                        }
                        concrete_structs.push(s);
                    }
                    *name = mangled;
                    type_args.clear();
                } else {
                    diags.push(Diagnostic::new(
                        "Z1003",
                        format!("unknown generic struct '{}'", name),
                        span,
                    ));
                }
            }
        }
        ExprKind::VariantInit { payload, .. } => {
            if let Some(p) = payload {
                rewrite_expr(p, templates, struct_templates, instantiated, instantiated_structs, concrete_structs, queue, diags);
            }
        }
        _ => {}
    }
}
