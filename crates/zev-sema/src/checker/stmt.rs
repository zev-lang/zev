use zev_diag::codes;
use zev_syntax::ast::*;

use crate::checker::Checker;
use crate::env::VarInfo;
use crate::types::{Target, Type};

impl<'a> Checker<'a> {
    pub(super) fn check_block(&mut self, block: &Block) {
        self.env.push_scope();
        for stmt in &block.stmts {
            self.check_stmt(stmt);
        }
        self.env.pop_scope();
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Binding {
                is_var,
                pattern,
                ty,
                value,
                span,
                ..
            } => {
                let val_ty = self.check_expr(value, *span);
                let decl_ty = ty.as_ref().map(|t| self.resolve_type(t));

                if let Some(expected) = &decl_ty {
                    if !val_ty.is_compatible_with(expected) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            *span,
                            format!("type mismatch: expected `{expected}`, found `{val_ty}`"),
                        );
                    }
                }

                let final_ty = decl_ty.unwrap_or(val_ty);
                let region_origin = Self::infer_region_origin(value, &final_ty, &self.env);
                self.bind_pattern(pattern, final_ty, *is_var, region_origin);
            }
            Stmt::Assign {
                target,
                value,
                span,
                ..
            } => {
                if let Expr::Ident(name) = target {
                    if name != "_" {
                        if let Some(info) = self.env.lookup_var(name).cloned() {
                            if !info.is_mut {
                                let diag = self
                                    .diag(
                                        codes::MUTATION_ERROR,
                                        *span,
                                        format!("cannot assign to immutable `let` binding `{name}`"),
                                    )
                                    .with_hint(format!(
                                        "declare `{name}` with `var` instead of `let`"
                                    ))
                                    .with_patch("replace_keyword", format!("var {name}"));
                                self.diagnostics.push(diag);
                            }
                            if info.moved {
                                self.error(
                                    codes::USE_AFTER_MOVE,
                                    *span,
                                    format!("cannot assign through moved variable `{name}`"),
                                );
                            }
                            let val_ty = self.check_expr(value, *span);
                            if let Some(val_region) = Self::infer_region_origin(value, &val_ty, &self.env) {
                                if let Some(r_depth) = self.env.region_depth(&val_region) {
                                    if info.scope_depth < r_depth {
                                        self.error(
                                            codes::MEMORY_ESCAPE,
                                            *span,
                                            format!(
                                                "cannot assign value from region `{val_region}` into outer variable `{name}`"
                                            ),
                                        );
                                    }
                                }
                            }
                            if !val_ty.is_compatible_with(&info.ty) {
                                self.error(
                                    codes::TYPE_MISMATCH,
                                    *span,
                                    format!(
                                        "cannot assign `{val_ty}` to `{name}` of type `{}`",
                                        info.ty
                                    ),
                                );
                            }
                            return;
                        }
                    }
                }
                self.check_expr(target, *span);
                self.check_expr(value, *span);
            }
            Stmt::Return(val, span) => {
                let ret_ty = match val {
                    Some(e) => {
                        if let Expr::Ident(name) = e {
                            if let Some(v) = self.env.lookup_var(name) {
                                if let Some(origin) = &v.region_origin {
                                    if self.env.is_region_active(origin) {
                                        self.error(
                                            codes::MEMORY_ESCAPE,
                                            *span,
                                            format!(
                                                "`{name}` borrows from region `{origin}` and cannot escape via `return`"
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                        self.check_expr(e, *span)
                    }
                    None => Type::Unit,
                };

                let expected = self.current_ret.clone();
                let ok_ret = match &expected {
                    Type::ErrorUnion { ok, err } => {
                        ret_ty.is_compatible_with(ok)
                            || ret_ty.is_compatible_with(err)
                            || ret_ty.is_compatible_with(&expected)
                    }
                    other => ret_ty.is_compatible_with(other),
                };
                if !ok_ret {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!("return type mismatch: expected `{expected}`, found `{ret_ty}`"),
                    );
                }
            }
            Stmt::Defer(expr, span) => {
                self.check_expr(expr, *span);
            }
            Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::If {
                cond,
                then_block,
                else_branch,
                span,
            } => {
                let cond_ty = self.check_expr(cond, *span);
                if cond_ty != Type::Bool && cond_ty != Type::Unknown {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!("`if` condition must be `bool`, found `{cond_ty}`"),
                    );
                }
                let pre = self.env.snapshot_moved();
                self.check_block(then_block);
                if let Some(eb) = else_branch {
                    let after_then = self.env.snapshot_moved();
                    self.env.restore_moved(&pre);
                    self.check_stmt(eb);
                    self.env.merge_moved_from(&after_then);
                }
            }
            Stmt::For {
                var_name,
                iter,
                body,
                span,
            } => {
                self.check_expr(iter, *span);
                let prev_loop = self.loop_entry_depth;
                let outer_depth = self.env.scope_depth();
                self.loop_entry_depth = Some(prev_loop.map_or(outer_depth, |d| d.min(outer_depth)));
                self.env.push_scope();
                let depth = self.env.scope_depth();
                self.env.define_var(
                    var_name.clone(),
                    VarInfo {
                        ty: Type::Unknown,
                        is_mut: false,
                        moved: false,
                        region_origin: None,
                        scope_depth: depth,
                    },
                );
                for s in &body.stmts {
                    self.check_stmt(s);
                }
                self.env.pop_scope();
                self.loop_entry_depth = prev_loop;
            }
            Stmt::While { cond, body, span } => {
                let cond_ty = self.check_expr(cond, *span);
                if cond_ty != Type::Bool && cond_ty != Type::Unknown {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!("`while` condition must be `bool`, found `{cond_ty}`"),
                    );
                }
                let prev_loop = self.loop_entry_depth;
                let outer_depth = self.env.scope_depth();
                self.loop_entry_depth = Some(prev_loop.map_or(outer_depth, |d| d.min(outer_depth)));
                self.check_block(body);
                self.loop_entry_depth = prev_loop;
            }
            Stmt::Loop { body, .. } => {
                let prev_loop = self.loop_entry_depth;
                let outer_depth = self.env.scope_depth();
                self.loop_entry_depth = Some(prev_loop.map_or(outer_depth, |d| d.min(outer_depth)));
                self.check_block(body);
                self.loop_entry_depth = prev_loop;
            }
            Stmt::Match {
                scrutinee,
                arms,
                span,
            } => {
                self.check_match_arms(scrutinee, arms, *span);
            }
            Stmt::Region {
                name,
                init,
                body,
                span,
            } => {
                if self.current_target != Target::Cpu {
                    self.error(
                        codes::TARGET_ISOLATION,
                        *span,
                        "`region` arenas are only supported in `@cpu` functions",
                    );
                }
                self.check_expr(init, *span);
                self.env.push_scope();
                let depth = self.env.scope_depth();
                self.env.active_regions.push((name.clone(), depth));
                self.env.define_var(
                    name.clone(),
                    VarInfo {
                        ty: Type::Unknown,
                        is_mut: false,
                        moved: false,
                        region_origin: Some(name.clone()),
                        scope_depth: depth,
                    },
                );
                for s in &body.stmts {
                    self.check_stmt(s);
                }
                self.env.active_regions.pop();
                self.env.pop_scope();
            }
            Stmt::Unsafe { body, .. } => {
                let prev = self.in_unsafe;
                self.in_unsafe = true;
                self.check_block(body);
                self.in_unsafe = prev;
            }
            Stmt::Expr(expr, span) => {
                self.check_expr(expr, *span);
            }
        }
    }

    fn infer_region_origin(expr: &Expr, ty: &Type, env: &crate::env::Env) -> Option<String> {
        if let Some(r) = ty.view_region() {
            return Some(r.to_string());
        }
        match expr {
            Expr::Ident(name) => env
                .lookup_var(name)
                .and_then(|v| v.region_origin.clone()),
            Expr::Try(inner) => Self::infer_region_origin(inner, ty, env),
            Expr::Call { callee, args, .. } => {
                if let Expr::Field { obj, .. } = callee.as_ref() {
                    if let Expr::Ident(name) = obj.as_ref() {
                        if env.is_region_active(name) {
                            return Some(name.clone());
                        }
                    }
                }
                for a in args {
                    if let Expr::Ident(name) = &a.value {
                        if env.is_region_active(name) {
                            return Some(name.clone());
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    pub(super) fn check_match_arms(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        span: zev_diag::Span,
    ) {
        self.check_expr(scrutinee, span);
        let pre = self.env.snapshot_moved();
        let mut merged = pre.clone();
        for arm in arms {
            self.env.restore_moved(&pre);
            self.env.push_scope();
            self.bind_pattern(&arm.pattern, Type::Unknown, false, None);
            match &arm.body {
                MatchBody::Expr(e) => {
                    self.check_expr(e, arm.span);
                }
                MatchBody::Block(b) => self.check_block(b),
            }
            self.env.pop_scope();
            let arm_moved = self.env.snapshot_moved();
            for (m_scope, a_scope) in merged.iter_mut().zip(arm_moved.iter()) {
                for (k, &v) in a_scope {
                    if v {
                        m_scope.insert(k.clone(), true);
                    }
                }
            }
        }
        self.env.restore_moved(&merged);
    }

    pub(super) fn bind_pattern(
        &mut self,
        pat: &Pattern,
        ty: Type,
        is_mut: bool,
        region_origin: Option<String>,
    ) {
        match pat {
            Pattern::Wildcard => {}
            Pattern::Ident(name) => {
                let depth = self.env.scope_depth();
                self.env.define_var(
                    name.clone(),
                    VarInfo {
                        ty,
                        is_mut,
                        moved: false,
                        region_origin,
                        scope_depth: depth,
                    },
                );
            }
            Pattern::Tuple(pats) => {
                for p in pats {
                    self.bind_pattern(p, Type::Unknown, is_mut, region_origin.clone());
                }
            }
            Pattern::Variant { args, .. } => {
                for a in args {
                    self.bind_pattern(a, Type::Unknown, is_mut, region_origin.clone());
                }
            }
        }
    }
}
