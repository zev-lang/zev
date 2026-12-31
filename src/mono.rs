use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::diag::{Diagnostic, Span};

struct MonoCtx {
    func_templates: HashMap<String, FuncDecl>,
    struct_templates: HashMap<String, StructDecl>,
    enum_templates: HashMap<String, EnumDecl>,
    traits: HashSet<String>,
    trait_impls: HashSet<(String, String)>,
    inst_funcs: HashSet<String>,
    inst_structs: HashSet<String>,
    inst_enums: HashSet<String>,
    concrete_structs: Vec<StructDecl>,
    concrete_enums: Vec<EnumDecl>,
    queue: Vec<FuncDecl>,
    diags: Vec<Diagnostic>,
}

/// Monomorphize generic structs (`struct S[T]`), generic enums (`enum E[T]`),
/// and generic functions (`fn f[T]`) into concrete mangled definitions before sema/codegen.
pub fn monomorphize(program: &mut Program) -> Result<(), Vec<Diagnostic>> {
    let mut ctx = MonoCtx {
        func_templates: HashMap::new(),
        struct_templates: HashMap::new(),
        enum_templates: HashMap::new(),
        traits: program.traits.iter().map(|t| t.name.clone()).collect(),
        trait_impls: program
            .trait_impls
            .iter()
            .map(|ti| (ti.trait_name.clone(), ti.type_name.clone()))
            .collect(),
        inst_funcs: HashSet::new(),
        inst_structs: HashSet::new(),
        inst_enums: HashSet::new(),
        concrete_structs: Vec::new(),
        concrete_enums: Vec::new(),
        queue: Vec::new(),
        diags: Vec::new(),
    };

    for s in program.structs.drain(..) {
        if s.type_params.is_empty() {
            ctx.concrete_structs.push(s);
        } else {
            ctx.struct_templates.insert(s.name.clone(), s);
        }
    }
    for e in program.enums.drain(..) {
        if e.type_params.is_empty() {
            ctx.concrete_enums.push(e);
        } else {
            ctx.enum_templates.insert(e.name.clone(), e);
        }
    }

    let mut concrete_funcs: Vec<FuncDecl> = Vec::new();
    for f in program.functions.drain(..) {
        if f.type_params.is_empty() {
            concrete_funcs.push(f);
        } else {
            ctx.func_templates.insert(f.name.clone(), f);
        }
    }

    if ctx.func_templates.is_empty()
        && ctx.struct_templates.is_empty()
        && ctx.enum_templates.is_empty()
    {
        program.structs = ctx.concrete_structs;
        program.enums = ctx.concrete_enums;
        program.functions = concrete_funcs;
        return Ok(());
    }

    for f in &mut concrete_funcs {
        rewrite_func(&mut ctx, f);
    }
    let mut i = 0;
    while i < ctx.queue.len() {
        let mut f = ctx.queue[i].clone();
        rewrite_func(&mut ctx, &mut f);
        ctx.queue[i] = f;
        i += 1;
    }

    concrete_funcs.extend(ctx.queue);
    program.structs = ctx.concrete_structs;
    program.enums = ctx.concrete_enums;
    program.functions = concrete_funcs;

    if ctx.diags.is_empty() {
        Ok(())
    } else {
        Err(ctx.diags)
    }
}

fn mangle(name: &str, type_args: &[Type]) -> String {
    let args: Vec<String> = type_args.iter().map(mangle_ty).collect();
    format!("{}__{}", name, args.join("_"))
}

fn mangle_ty(ty: &Type) -> String {
    match ty {
        Type::I64 => "i64".to_string(),
        Type::Isize => "isize".to_string(),
        Type::I32 => "i32".to_string(),
        Type::I16 => "i16".to_string(),
        Type::I8 => "i8".to_string(),
        Type::U64 => "u64".to_string(),
        Type::Usize => "usize".to_string(),
        Type::U32 => "u32".to_string(),
        Type::U16 => "u16".to_string(),
        Type::U8 => "u8".to_string(),
        Type::F64 => "f64".to_string(),
        Type::F32 => "f32".to_string(),
        Type::Bool => "bool".to_string(),
        Type::Str => "str".to_string(),
        Type::Unit => "unit".to_string(),
        Type::Vec(elem) => format!("Vec_{}", mangle_ty(elem)),
        Type::Slice(elem) => format!("Slice_{}", mangle_ty(elem)),
        Type::StrBuf => "StrBuf".to_string(),
        Type::Option(t) => format!("Option_{}", mangle_ty(t)),
        Type::Result(ok, err) => format!("Result_{}_{}", mangle_ty(ok), mangle_ty(err)),
        Type::Struct(n) | Type::Enum(n) | Type::TypeParam(n) => n.clone(),
        Type::Ref(t) => format!("ref_{}", mangle_ty(t)),
        Type::Mut(t) => format!("mut_{}", mangle_ty(t)),
        Type::Fn(params, ret) => {
            let ps: Vec<String> = params.iter().map(mangle_ty).collect();
            format!("fn_{}_to_{}", ps.join("_"), mangle_ty(ret))
        }
    }
}

fn subst_type(ty: &Type, map: &HashMap<String, Type>) -> Type {
    match ty {
        Type::TypeParam(n) | Type::Struct(n) => {
            if let Some(t) = map.get(n) {
                return t.clone();
            }
            if let Some((base, rest)) = n.split_once("__") {
                let mut changed = false;
                let parts: Vec<String> = rest
                    .split('_')
                    .map(|seg| {
                        if let Some(t) = map.get(seg) {
                            changed = true;
                            mangle_ty(t)
                        } else {
                            seg.to_string()
                        }
                    })
                    .collect();
                if changed {
                    return Type::Struct(format!("{}__{}", base, parts.join("_")));
                }
            }
            ty.clone()
        }
        Type::Ref(inner) => Type::Ref(Box::new(subst_type(inner, map))),
        Type::Mut(inner) => Type::Mut(Box::new(subst_type(inner, map))),
        Type::Vec(inner) => Type::Vec(Box::new(subst_type(inner, map))),
        Type::Slice(inner) => Type::Slice(Box::new(subst_type(inner, map))),
        Type::Option(inner) => Type::Option(Box::new(subst_type(inner, map))),
        Type::Result(ok, err) => Type::Result(
            Box::new(subst_type(ok, map)),
            Box::new(subst_type(err, map)),
        ),
        Type::Fn(params, ret) => Type::Fn(
            params.iter().map(|t| subst_type(t, map)).collect(),
            Box::new(subst_type(ret, map)),
        ),
        other => other.clone(),
    }
}

fn ensure_type_instantiated(ctx: &mut MonoCtx, ty: &Type, span: Span) {
    match ty {
        Type::Struct(n) => {
            if let Some((base, rest)) = n.split_once("__") {
                if let Some(etpl) = ctx.enum_templates.get(base).cloned() {
                    if !ctx.inst_enums.contains(n) {
                        let args: Vec<Type> = rest.split('_').map(parse_mangled_scalar).collect();
                        instantiate_enum(ctx, &etpl, &args, n.clone(), span);
                    }
                } else if let Some(stpl) = ctx.struct_templates.get(base).cloned()
                    && !ctx.inst_structs.contains(n)
                {
                    let args: Vec<Type> = rest.split('_').map(parse_mangled_scalar).collect();
                    instantiate_struct(ctx, &stpl, &args, n.clone(), span);
                }
            }
        }
        Type::Ref(inner) | Type::Mut(inner) | Type::Vec(inner) => {
            ensure_type_instantiated(ctx, inner, span);
        }
        _ => {}
    }
}

fn parse_mangled_scalar(s: &str) -> Type {
    match s {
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
        "unit" => Type::Unit,
        other => Type::Struct(other.to_string()),
    }
}

fn instantiate_struct(
    ctx: &mut MonoCtx,
    stpl: &StructDecl,
    type_args: &[Type],
    mangled: String,
    span: Span,
) {
    if type_args.len() != stpl.type_params.len() {
        ctx.diags.push(Diagnostic::new(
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
    if !ctx.inst_structs.insert(mangled.clone()) {
        return;
    }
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
    ctx.concrete_structs.push(s);

    // Monomorphize any generic `impl[T...] StructName[T...] { fn method(...) }` methods
    // under the concrete mangled receiver name (`StructName__args__method`).
    let prefix = format!("{}__", stpl.name);
    let method_tpls: Vec<(String, FuncDecl)> = ctx
        .func_templates
        .iter()
        .filter(|(k, tpl)| k.starts_with(&prefix) && tpl.type_params.len() == type_args.len())
        .map(|(k, tpl)| (k[prefix.len()..].to_string(), tpl.clone()))
        .collect();
    for (method_name, tpl) in method_tpls {
        let method_mangled = format!("{}__{}", mangled, method_name);
        instantiate_func(ctx, &tpl, type_args, method_mangled, span);
    }
}

fn instantiate_enum(
    ctx: &mut MonoCtx,
    etpl: &EnumDecl,
    type_args: &[Type],
    mangled: String,
    span: Span,
) {
    if type_args.len() != etpl.type_params.len() {
        ctx.diags.push(Diagnostic::new(
            "Z1006",
            format!(
                "generic enum '{}' expects {} type argument(s), found {}",
                etpl.name,
                etpl.type_params.len(),
                type_args.len()
            ),
            span,
        ));
    }
    if !ctx.inst_enums.insert(mangled.clone()) {
        return;
    }
    let map: HashMap<String, Type> = etpl
        .type_params
        .iter()
        .zip(type_args.iter())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let mut e = etpl.clone();
    e.name = mangled;
    e.type_params.clear();
    for v in &mut e.variants {
        if let Some(p) = &mut v.payload {
            *p = subst_type(p, &map);
        }
    }
    ctx.concrete_enums.push(e);
}

fn instantiate_func(
    ctx: &mut MonoCtx,
    tpl: &FuncDecl,
    type_args: &[Type],
    mangled: String,
    span: Span,
) {
    if type_args.len() != tpl.type_params.len() {
        ctx.diags.push(Diagnostic::new(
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
    for (tp, tr) in &tpl.type_bounds {
        if !ctx.traits.contains(tr) {
            ctx.diags.push(Diagnostic::new(
                "Z1004",
                format!("unknown trait '{}' in bound on '{}'", tr, tpl.name),
                span,
            ));
            continue;
        }
        if let Some(concrete_ty) = map.get(tp) {
            let ty_name = concrete_ty.name();
            if !ctx.trait_impls.contains(&(tr.clone(), ty_name.clone())) {
                ctx.diags.push(
                    Diagnostic::new(
                        "Z1005",
                        format!(
                            "type '{}' does not implement trait '{}' required by '{}'",
                            ty_name, tr, tpl.name
                        ),
                        span,
                    )
                    .with_help(format!("add `impl {} for {} {{ ... }}`", tr, ty_name)),
                );
            }
        }
    }
    let mut f = tpl.clone();
    f.name = mangled;
    f.type_params.clear();
    f.type_bounds.clear();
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
    ctx.queue.push(f);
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
            Stmt::Region { body, .. } | Stmt::Unsafe { body, .. } | Stmt::Defer { body, .. } => {
                subst_block(body, map)
            }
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
        ExprKind::If {
            cond,
            then_expr,
            else_expr,
        } => {
            subst_expr(cond, map);
            subst_expr(then_expr, map);
            subst_expr(else_expr, map);
        }
        ExprKind::Closure {
            params,
            ret_ty,
            body,
        } => {
            for p in params {
                p.ty = subst_type(&p.ty, map);
            }
            if let Some(rt) = ret_ty {
                *rt = subst_type(rt, map);
            }
            subst_block(body, map);
        }
        ExprKind::StrInterp(parts) => {
            for p in parts {
                if let StrPart::Expr(e) = p {
                    subst_expr(e, map);
                }
            }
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
        ExprKind::VariantInit {
            type_args, payload, ..
        } => {
            for ta in type_args {
                *ta = subst_type(ta, map);
            }
            if let Some(p) = payload {
                subst_expr(p, map);
            }
        }
        _ => {}
    }
}

fn rewrite_func(ctx: &mut MonoCtx, func: &mut FuncDecl) {
    for p in &func.params {
        ensure_type_instantiated(ctx, &p.ty, p.span);
    }
    ensure_type_instantiated(ctx, &func.ret_ty, func.span);
    rewrite_block(ctx, &mut func.body);
    for r in &mut func.requires {
        rewrite_expr(ctx, r);
    }
    for e in &mut func.ensures {
        rewrite_expr(ctx, e);
    }
}

fn rewrite_block(ctx: &mut MonoCtx, block: &mut Block) {
    for stmt in &mut block.stmts {
        match stmt {
            Stmt::Let { ty, init, span, .. } => {
                if let Some(t) = ty {
                    ensure_type_instantiated(ctx, t, *span);
                }
                rewrite_expr(ctx, init);
            }
            Stmt::Assign { value, .. } => rewrite_expr(ctx, value),
            Stmt::If {
                cond,
                then_bb,
                else_bb,
                ..
            } => {
                rewrite_expr(ctx, cond);
                rewrite_block(ctx, then_bb);
                if let Some(eb) = else_bb {
                    rewrite_block(ctx, eb);
                }
            }
            Stmt::While { cond, body, .. } => {
                rewrite_expr(ctx, cond);
                rewrite_block(ctx, body);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                rewrite_expr(ctx, start);
                rewrite_expr(ctx, end);
                rewrite_block(ctx, body);
            }
            Stmt::Match { expr, arms, .. } => {
                rewrite_expr(ctx, expr);
                for arm in arms {
                    rewrite_block(ctx, &mut arm.body);
                }
            }
            Stmt::Region { body, .. } | Stmt::Unsafe { body, .. } | Stmt::Defer { body, .. } => {
                rewrite_block(ctx, body)
            }
            Stmt::Return { value, .. } => {
                if let Some(e) = value {
                    rewrite_expr(ctx, e);
                }
            }
            Stmt::Expr { expr, .. } => rewrite_expr(ctx, expr),
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

fn rewrite_expr(ctx: &mut MonoCtx, expr: &mut Expr) {
    let span = expr.span;
    match &mut expr.kind {
        ExprKind::Call {
            callee,
            type_args,
            args,
        } => {
            for a in args.iter_mut() {
                rewrite_expr(ctx, a);
            }
            if !type_args.is_empty()
                && callee != "vec_new"
                && callee != "vec_filled"
                && callee != "vec_from"
            {
                if let Some(tpl) = ctx.func_templates.get(callee.as_str()).cloned() {
                    let mangled = mangle(callee, type_args);
                    if ctx.inst_funcs.insert(mangled.clone()) {
                        instantiate_func(ctx, &tpl, type_args, mangled.clone(), span);
                    }
                    *callee = mangled;
                    type_args.clear();
                } else {
                    ctx.diags.push(Diagnostic::new(
                        "Z1004",
                        format!("unknown generic function '{}'", callee),
                        span,
                    ));
                }
            }
        }
        ExprKind::Cast { expr: inner, .. }
        | ExprKind::Unary { expr: inner, .. }
        | ExprKind::Try(inner) => rewrite_expr(ctx, inner),
        ExprKind::Binary { lhs, rhs, .. } => {
            rewrite_expr(ctx, lhs);
            rewrite_expr(ctx, rhs);
        }
        ExprKind::If {
            cond,
            then_expr,
            else_expr,
        } => {
            rewrite_expr(ctx, cond);
            rewrite_expr(ctx, then_expr);
            rewrite_expr(ctx, else_expr);
        }
        ExprKind::Closure {
            params,
            ret_ty,
            body,
        } => {
            for p in params {
                ensure_type_instantiated(ctx, &p.ty, p.span);
            }
            if let Some(rt) = ret_ty {
                ensure_type_instantiated(ctx, rt, span);
            }
            rewrite_block(ctx, body);
        }
        ExprKind::StrInterp(parts) => {
            for p in parts {
                if let StrPart::Expr(e) = p {
                    rewrite_expr(ctx, e);
                }
            }
        }
        ExprKind::Field { base, .. } => rewrite_expr(ctx, base),
        ExprKind::StructInit {
            name,
            type_args,
            fields,
        } => {
            for (_, fe) in fields.iter_mut() {
                rewrite_expr(ctx, fe);
            }
            if !type_args.is_empty() {
                if let Some(stpl) = ctx.struct_templates.get(name.as_str()).cloned() {
                    let mangled = mangle(name, type_args);
                    instantiate_struct(ctx, &stpl, type_args, mangled.clone(), span);
                    *name = mangled;
                    type_args.clear();
                } else {
                    ctx.diags.push(Diagnostic::new(
                        "Z1003",
                        format!("unknown generic struct '{}'", name),
                        span,
                    ));
                }
            }
        }
        ExprKind::VariantInit {
            enum_name,
            type_args,
            payload,
            ..
        } => {
            if let Some(p) = payload {
                rewrite_expr(ctx, p);
            }
            if !type_args.is_empty() {
                if let Some(etpl) = ctx.enum_templates.get(enum_name.as_str()).cloned() {
                    let mangled = mangle(enum_name, type_args);
                    instantiate_enum(ctx, &etpl, type_args, mangled.clone(), span);
                    *enum_name = mangled;
                    type_args.clear();
                } else {
                    ctx.diags.push(Diagnostic::new(
                        "Z1003",
                        format!("unknown generic enum '{}'", enum_name),
                        span,
                    ));
                }
            }
        }
        _ => {}
    }
}
