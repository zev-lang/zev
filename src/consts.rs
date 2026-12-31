use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::diag::Diagnostic;

/// Validate module-level `const` declarations (duplicates, acyclicity, constant-only exprs)
/// and substitute non-shadowed `const` identifiers in all function bodies with their
/// resolved constant expression trees so IR lowering and optimizer see pure literals/exprs.
pub(crate) fn expand_consts(program: &mut Program) -> Result<(), Vec<Diagnostic>> {
    if program.consts.is_empty() {
        return Ok(());
    }
    let mut diags = Vec::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    for (i, c) in program.consts.iter().enumerate() {
        if by_name.contains_key(&c.name) {
            diags.push(Diagnostic::new(
                "Z1001",
                format!("duplicate const '{}'", c.name),
                c.span,
            ));
        } else {
            by_name.insert(c.name.clone(), i);
        }
    }
    if !diags.is_empty() {
        return Err(diags);
    }

    let raw_consts: Vec<ConstDecl> = program.consts.clone();
    let mut resolved: HashMap<String, Expr> = HashMap::new();
    let mut visiting: HashSet<String> = HashSet::new();

    for c in &raw_consts {
        resolve_one(
            &c.name,
            &raw_consts,
            &by_name,
            &mut visiting,
            &mut resolved,
            &mut diags,
        );
    }
    if !diags.is_empty() {
        return Err(diags);
    }

    // Store resolved RHS back on ConstDecl (for sema type-checking against declared type).
    for c in &mut program.consts {
        if let Some(expr) = resolved.get(&c.name) {
            c.value = expr.clone();
        }
    }

    // Substitute non-shadowed references to consts inside every function body & contract.
    let meta: HashMap<String, (bool, Option<String>, Expr)> = program
        .consts
        .iter()
        .map(|c| {
            (
                c.name.clone(),
                (c.is_pub, c.file.clone(), c.value.clone()),
            )
        })
        .collect();

    for f in &mut program.functions {
        let mut scopes: Vec<HashSet<String>> = vec![f.params.iter().map(|p| p.name.clone()).collect()];
        let f_file = f.file.clone();
        for req in &mut f.requires {
            subst_expr(req, &scopes, &meta, &f_file, &mut diags);
        }
        subst_block(&mut f.body, &mut scopes, &meta, &f_file, &mut diags);
        scopes.push(HashSet::from(["result".to_string()]));
        for ens in &mut f.ensures {
            subst_expr(ens, &scopes, &meta, &f_file, &mut diags);
        }
    }

    if diags.is_empty() {
        Ok(())
    } else {
        Err(diags)
    }
}

fn is_visible(item_pub: bool, item_file: &Option<String>, cur_file: &Option<String>) -> bool {
    if item_pub {
        return true;
    }
    match (cur_file, item_file) {
        (None, None) => true,
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn resolve_one(
    name: &str,
    all: &[ConstDecl],
    by_name: &HashMap<String, usize>,
    visiting: &mut HashSet<String>,
    resolved: &mut HashMap<String, Expr>,
    diags: &mut Vec<Diagnostic>,
) -> Option<Expr> {
    if let Some(e) = resolved.get(name) {
        return Some(e.clone());
    }
    let idx = *by_name.get(name)?;
    let decl = &all[idx];
    if !visiting.insert(name.to_string()) {
        diags.push(Diagnostic::new(
            "Z1009",
            format!("cyclic const dependency involving '{}'", name),
            decl.span,
        ));
        return None;
    }
    let mut val = decl.value.clone();
    resolve_const_expr(&mut val, &decl.file, all, by_name, visiting, resolved, diags);
    visiting.remove(name);
    resolved.insert(name.to_string(), val.clone());
    Some(val)
}

fn resolve_const_expr(
    expr: &mut Expr,
    cur_file: &Option<String>,
    all: &[ConstDecl],
    by_name: &HashMap<String, usize>,
    visiting: &mut HashSet<String>,
    resolved: &mut HashMap<String, Expr>,
    diags: &mut Vec<Diagnostic>,
) {
    match &mut expr.kind {
        ExprKind::Int(_) | ExprKind::FloatBits(_) | ExprKind::Bool(_) | ExprKind::Str(_) => {}
        ExprKind::Ident(n) => {
            let Some(&idx) = by_name.get(n.as_str()) else {
                diags.push(Diagnostic::new(
                    "Z1005",
                    format!("non-constant identifier '{}' in const initializer", n),
                    expr.span,
                ));
                return;
            };
            let target = &all[idx];
            if !is_visible(target.is_pub, &target.file, cur_file) {
                diags.push(
                    Diagnostic::new(
                        "Z1013",
                        format!("const '{}' is private to its module", n),
                        expr.span,
                    )
                    .with_help(format!("mark '{}' as 'pub' in its defining module", n)),
                );
                return;
            }
            let n_clone = n.clone();
            if let Some(sub) = resolve_one(&n_clone, all, by_name, visiting, resolved, diags) {
                let sp = expr.span;
                *expr = sub;
                expr.span = sp;
            }
        }
        ExprKind::Unary { expr: inner, .. } => {
            resolve_const_expr(inner, cur_file, all, by_name, visiting, resolved, diags);
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            resolve_const_expr(lhs, cur_file, all, by_name, visiting, resolved, diags);
            resolve_const_expr(rhs, cur_file, all, by_name, visiting, resolved, diags);
        }
        ExprKind::Cast { expr: inner, .. } => {
            resolve_const_expr(inner, cur_file, all, by_name, visiting, resolved, diags);
        }
        ExprKind::If {
            cond,
            then_expr,
            else_expr,
        } => {
            resolve_const_expr(cond, cur_file, all, by_name, visiting, resolved, diags);
            resolve_const_expr(then_expr, cur_file, all, by_name, visiting, resolved, diags);
            resolve_const_expr(else_expr, cur_file, all, by_name, visiting, resolved, diags);
        }
        _ => {
            diags.push(Diagnostic::new(
                "Z1005",
                "const initializer must be a compile-time constant expression",
                expr.span,
            ));
        }
    }
}

fn is_shadowed(name: &str, scopes: &[HashSet<String>]) -> bool {
    scopes.iter().rev().any(|s| s.contains(name))
}

fn subst_block(
    block: &mut Block,
    scopes: &mut Vec<HashSet<String>>,
    meta: &HashMap<String, (bool, Option<String>, Expr)>,
    cur_file: &Option<String>,
    diags: &mut Vec<Diagnostic>,
) {
    scopes.push(HashSet::new());
    for stmt in &mut block.stmts {
        subst_stmt(stmt, scopes, meta, cur_file, diags);
    }
    scopes.pop();
}

fn subst_stmt(
    stmt: &mut Stmt,
    scopes: &mut Vec<HashSet<String>>,
    meta: &HashMap<String, (bool, Option<String>, Expr)>,
    cur_file: &Option<String>,
    diags: &mut Vec<Diagnostic>,
) {
    match stmt {
        Stmt::Let { name, init, .. } => {
            subst_expr(init, scopes, meta, cur_file, diags);
            if let Some(top) = scopes.last_mut() {
                top.insert(name.clone());
            }
        }
        Stmt::Assign { value, .. } => {
            subst_expr(value, scopes, meta, cur_file, diags);
        }
        Stmt::If {
            cond,
            then_bb,
            else_bb,
            ..
        } => {
            subst_expr(cond, scopes, meta, cur_file, diags);
            subst_block(then_bb, scopes, meta, cur_file, diags);
            if let Some(eb) = else_bb {
                subst_block(eb, scopes, meta, cur_file, diags);
            }
        }
        Stmt::While { cond, body, .. } => {
            subst_expr(cond, scopes, meta, cur_file, diags);
            subst_block(body, scopes, meta, cur_file, diags);
        }
        Stmt::ForRange {
            var,
            start,
            end,
            body,
            ..
        } => {
            subst_expr(start, scopes, meta, cur_file, diags);
            subst_expr(end, scopes, meta, cur_file, diags);
            scopes.push(HashSet::from([var.clone()]));
            subst_block(body, scopes, meta, cur_file, diags);
            scopes.pop();
        }
        Stmt::Match { expr, arms, .. } => {
            subst_expr(expr, scopes, meta, cur_file, diags);
            for arm in arms {
                scopes.push(HashSet::new());
                if let Pattern::Variant {
                    binding: Some(b), ..
                } = &arm.pattern
                    && let Some(top) = scopes.last_mut()
                {
                    top.insert(b.clone());
                }
                subst_block(&mut arm.body, scopes, meta, cur_file, diags);
                scopes.pop();
            }
        }
        Stmt::Region { body, .. } | Stmt::Unsafe { body, .. } | Stmt::Defer { body, .. } => {
            subst_block(body, scopes, meta, cur_file, diags);
        }
        Stmt::Return { value: Some(v), .. } => subst_expr(v, scopes, meta, cur_file, diags),
        Stmt::Return { value: None, .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {}
        Stmt::Expr { expr, .. } => subst_expr(expr, scopes, meta, cur_file, diags),
    }
}

fn subst_expr(
    expr: &mut Expr,
    scopes: &[HashSet<String>],
    meta: &HashMap<String, (bool, Option<String>, Expr)>,
    cur_file: &Option<String>,
    diags: &mut Vec<Diagnostic>,
) {
    match &mut expr.kind {
        ExprKind::Ident(name) => {
            if !is_shadowed(name, scopes)
                && let Some((is_pub, file, val)) = meta.get(name.as_str())
            {
                if !is_visible(*is_pub, file, cur_file) {
                    diags.push(
                        Diagnostic::new(
                            "Z1013",
                            format!("const '{}' is private to its module", name),
                            expr.span,
                        )
                        .with_help(format!("mark '{}' as 'pub' in its defining module", name)),
                    );
                    return;
                }
                let sp = expr.span;
                *expr = val.clone();
                expr.span = sp;
            }
        }
        ExprKind::StrInterp(parts) => {
            for p in parts {
                if let StrPart::Expr(e) = p {
                    subst_expr(e, scopes, meta, cur_file, diags);
                }
            }
        }
        ExprKind::StructInit { fields, .. } => {
            for (_, fe) in fields {
                subst_expr(fe, scopes, meta, cur_file, diags);
            }
        }
        ExprKind::Field { base, .. }
        | ExprKind::Unary { expr: base, .. }
        | ExprKind::Try(base)
        | ExprKind::Cast { expr: base, .. } => {
            subst_expr(base, scopes, meta, cur_file, diags);
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            subst_expr(lhs, scopes, meta, cur_file, diags);
            subst_expr(rhs, scopes, meta, cur_file, diags);
        }
        ExprKind::Call { args, .. } => {
            for a in args {
                subst_expr(a, scopes, meta, cur_file, diags);
            }
        }
        ExprKind::VariantInit {
            payload: Some(p), ..
        } => {
            subst_expr(p, scopes, meta, cur_file, diags);
        }
        ExprKind::If {
            cond,
            then_expr,
            else_expr,
        } => {
            subst_expr(cond, scopes, meta, cur_file, diags);
            subst_expr(then_expr, scopes, meta, cur_file, diags);
            subst_expr(else_expr, scopes, meta, cur_file, diags);
        }
        _ => {}
    }
}
