use zev_diag::{codes, Span};
use zev_syntax::ast::*;

use crate::checker::Checker;
use crate::types::Type;

impl<'a> Checker<'a> {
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
        if let (Some((pa, ra)), Some((pb, rb))) = (a.split_once('['), b.split_once('['))
            && pa == pb {
                let ia = ra.split(']').next().unwrap_or("");
                let ib = rb.split(']').next().unwrap_or("");
                if ia.is_empty() || ib.is_empty() {
                    return true;
                }
            }
        false
    }

    pub(in crate::checker) fn consume_expr_moves(&mut self, expr: &Expr, val_ty: &Type, span: Span) {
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
            Expr::Try(inner) => {
                let inner_ty = self.check_expr(inner, span);
                self.consume_expr_moves(inner, &inner_ty, span);
            }
            Expr::Call { callee, args, .. } => {
                let is_ctor = match callee.as_ref() {
                    Expr::Ident(fname) => matches!(fname.as_str(), "Some" | "some" | "ok" | "err"),
                    Expr::Field { obj, .. } => matches!(
                        obj.as_ref(),
                        Expr::Ident(ename) if self.env.enums.contains_key(ename)
                    ),
                    _ => false,
                };
                if is_ctor {
                    for a in args {
                        let aty = self.check_expr(&a.value, span);
                        self.consume_expr_moves(&a.value, &aty, span);
                    }
                }
            }
            Expr::Tuple(items) | Expr::Array(items) => {
                for it in items {
                    let it_ty = self.check_expr(it, span);
                    self.consume_expr_moves(it, &it_ty, span);
                }
            }
            Expr::StructLit { fields, .. } => {
                for (_, fval) in fields {
                    let fty = self.check_expr(fval, span);
                    self.consume_expr_moves(fval, &fty, span);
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
        let is_field_move = pkey.contains('.');
        let root_needs_drop = is_field_move
            && self
                .env
                .lookup_var(root)
                .is_some_and(|info| self.needs_drop(&info.ty));
        if root_needs_drop {
            self.error(
                codes::USE_AFTER_MOVE,
                span,
                format!("cannot partially move `{pkey}` out of `Drop` struct `{root}`"),
            );
        }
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
                if let Some(ld) = loop_depth
                    && info.scope_depth <= ld {
                        self.error(
                            codes::USE_AFTER_MOVE,
                            span,
                            format!("cannot move outer place `{pkey}` inside a loop"),
                        );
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
            } else if let Some(ld) = loop_depth
                && scope_depth <= ld && !is_copy_var {
                    self.error(
                        codes::USE_AFTER_MOVE,
                        span,
                        format!("cannot move outer variable `{name}` inside a loop"),
                    );
                }
            return ty;
        }
        Type::Unknown
    }
}

pub(in crate::checker) fn collect_free_idents_block(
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
