use zev_diag::codes;
use zev_syntax::ast::*;

use crate::checker::Checker;
use crate::env::VarInfo;
use crate::types::{Target, Type};

impl<'a> Checker<'a> {
    fn resolve_method_ret(&self, recv_ty: &Type, method: &str) -> Option<Type> {
        let Type::Struct {
            name, type_args, ..
        } = recv_ty
        else {
            return None;
        };
        let msig = self.env.methods.get(&(name.clone(), method.to_string()))?;
        let mut subst = std::collections::HashMap::new();
        if let Some(sinfo) = self.env.structs.get(name) {
            for (gp, arg) in sinfo.generics.iter().zip(type_args.iter()) {
                subst.insert(gp.clone(), arg.clone());
            }
        }
        Some(super::expr::calls::subst_type_map(&msig.ret, &subst))
    }

    fn extract_option_inner(ty: &Type) -> Option<Type> {
        match ty {
            Type::Option(inner) => Some((**inner).clone()),
            Type::Struct {
                name, type_args, ..
            } if name == "Option" && type_args.len() == 1 => Some(type_args[0].clone()),
            _ => None,
        }
    }

    fn resolve_for_elem_ty(&self, iter_ty: &Type) -> Option<Type> {
        if let Some(next_ret) = self.resolve_method_ret(iter_ty, "next")
            && let Some(inner) = Self::extract_option_inner(&next_ret)
        {
            return Some(inner);
        }
        if let Some(it_ty) = self.resolve_method_ret(iter_ty, "iter")
            && let Some(next_ret) = self.resolve_method_ret(&it_ty, "next")
            && let Some(inner) = Self::extract_option_inner(&next_ret)
        {
            return Some(inner);
        }
        None
    }

    pub(super) fn check_block(&mut self, block: &Block) {
        self.env.push_scope();
        let mut defers: Vec<(&Expr, zev_diag::Span)> = Vec::new();
        for stmt in &block.stmts {
            if let Stmt::Defer(expr, span) = stmt {
                defers.push((expr, *span));
            } else {
                self.check_stmt(stmt);
            }
        }
        let prev_defer = std::mem::replace(&mut self.in_defer, true);
        for (expr, span) in defers.into_iter().rev() {
            self.check_expr(expr, span);
        }
        self.in_defer = prev_defer;
        self.env.pop_scope();
    }

    pub(super) fn check_block_expr(&mut self, block: &Block) -> Type {
        self.env.push_scope();
        let mut defers: Vec<(&Expr, zev_diag::Span)> = Vec::new();
        let mut result_ty = Type::Unit;
        let len = block.stmts.len();
        for (idx, stmt) in block.stmts.iter().enumerate() {
            if let Stmt::Defer(expr, span) = stmt {
                defers.push((expr, *span));
            } else if idx + 1 == len {
                if let Stmt::Expr(tail_expr, tail_span) = stmt {
                    result_ty = self.check_expr(tail_expr, *tail_span);
                } else {
                    self.check_stmt(stmt);
                    if Self::stmt_terminates(stmt) {
                        result_ty = Type::Never;
                    }
                }
            } else {
                self.check_stmt(stmt);
            }
        }
        let prev_defer = std::mem::replace(&mut self.in_defer, true);
        for (expr, span) in defers.into_iter().rev() {
            self.check_expr(expr, span);
        }
        self.in_defer = prev_defer;
        if let Some(Stmt::Expr(tail_expr, _)) = block.stmts.last() {
            let origins = self.collect_region_origins(tail_expr, &result_ty);
            if !origins.is_empty() {
                self.block_region_origins
                    .insert((block as *const Block) as usize, origins);
            }
        }
        self.env.pop_scope();
        result_ty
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
                let decl_ty = ty.as_ref().map(|t| self.resolve_type(t));
                let prev_expected = self.expected_type.clone();
                if decl_ty.is_some() {
                    self.expected_type = decl_ty.clone();
                }
                let val_ty = self.check_expr(value, *span);
                self.expected_type = prev_expected;
                self.consume_expr_moves(value, &val_ty, *span);

                if let Some(expected) = &decl_ty
                    && !val_ty.is_compatible_with(expected) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            *span,
                            format!("type mismatch: expected `{expected}`, found `{val_ty}`"),
                        );
                    }

                let final_ty = decl_ty.unwrap_or(val_ty);
                let region_origins = self.collect_region_origins(value, &final_ty);
                self.bind_pattern(pattern, final_ty.clone(), *is_var, region_origins);
                self.register_pattern_borrows(pattern, value, &final_ty, *span);
            }
            Stmt::Assign {
                target,
                value,
                span,
                ..
            } => {
                let val_ty = self.check_expr(value, *span);
                self.consume_expr_moves(value, &val_ty, *span);
                let origins = if self.can_carry_region(&val_ty) {
                    self.collect_region_origins(value, &val_ty)
                } else {
                    Vec::new()
                };
                for val_region in &origins {
                    if let Some(root_name) = Self::place_root_ident(target)
                        && let Some(info) = self.env.lookup_var(root_name)
                            && let Some(r_depth) = self.env.region_depth(val_region)
                                && info.scope_depth < r_depth {
                                    self.error(
                                        codes::MEMORY_ESCAPE,
                                        *span,
                                        format!(
                                            "cannot assign value from region `{val_region}` into outer variable `{root_name}`"
                                        ),
                                    );
                                }
                }
                if let Some(mut_caps) = self.closure_mut_captures.get(&((value as *const Expr) as usize)).cloned()
                    && let Some(root_name) = Self::place_root_ident(target)
                    && let Some(target_depth) = self.env.lookup_var(root_name).map(|i| i.scope_depth)
                {
                    for (cname, cap_depth) in mut_caps {
                        if target_depth < cap_depth {
                            self.error(
                                codes::MEMORY_ESCAPE,
                                *span,
                                format!(
                                    "closure captures mutable stack variable `{cname}` and cannot be assigned to outer `{root_name}`"
                                ),
                            );
                        }
                    }
                }

                let is_whole_var = matches!(target, Expr::Ident(_));
                if let Some(root_name) = Self::place_root_ident(target)
                    && root_name != "_"
                        && let Some(info) = self.env.lookup_var(root_name).cloned() {
                            let allow_mut_slice_elem = matches!(target, Expr::Index { .. })
                                && matches!(
                                    info.ty,
                                    Type::MutSlice(_)
                                        | Type::DeviceSlice(_)
                                        | Type::Unknown
                                        | Type::RawPtr { is_mut: true, .. }
                                );
                            if !info.is_mut && !allow_mut_slice_elem {
                                let diag = self
                                    .diag(
                                        codes::MUTATION_ERROR,
                                        *span,
                                        format!("cannot assign to immutable `let` binding `{root_name}`"),
                                    )
                                    .with_hint(format!(
                                        "declare `{root_name}` with `var` instead of `let`"
                                    ))
                                    .with_patch("replace_keyword", format!("var {root_name}"));
                                self.diagnostics.push(diag);
                            }
                            if info.moved && !is_whole_var {
                                self.error(
                                    codes::USE_AFTER_MOVE,
                                    *span,
                                    format!("cannot assign through moved variable `{root_name}`"),
                                );
                            }
                            if let Some(borrower) = self.env.active_borrower(root_name) {
                                self.error(
                                    codes::MUTATION_ERROR,
                                    *span,
                                    format!("cannot mutate `{root_name}` while borrowed by `{borrower}`"),
                                );
                            }
                        }

                let target_ty = if is_whole_var {
                    if let Expr::Ident(tname) = target {
                        let next_borrow_root = self
                            .resolve_borrow_root(value)
                            .map(str::to_string)
                            .filter(|r| r != tname);
                        self.env.release_borrower(tname);
                        if let Some(info) = self.env.lookup_var_mut(tname) {
                            info.moved = false;
                            info.moved_places.clear();
                            info.region_origins = origins.clone();
                            info.borrow_source = None;
                            let tty = info.ty.clone();
                            if matches!(tty, Type::Slice(_) | Type::MutSlice(_) | Type::View { .. })
                                && let Some(owner) = next_borrow_root {
                                    self.register_borrow_on_owner(tname, &owner, &tty, *span);
                                }
                            tty
                        } else {
                            self.check_expr(target, *span)
                        }
                    } else {
                        self.check_expr(target, *span)
                    }
                } else {
                    self.check_expr(target, *span)
                };
                if let Expr::Unary { op, expr: ptr_expr } = target
                    && op == "*" {
                        let ptr_ty = self.check_expr(ptr_expr, *span);
                        if matches!(ptr_ty, Type::RawPtr { is_mut: false, .. }) {
                            self.error(
                                codes::MUTATION_ERROR,
                                *span,
                                "cannot write through immutable raw pointer `*T`; use `*mut T`",
                            );
                        }
                    }
                if let Expr::Index { obj, .. } = target {
                    let obj_ty = self.check_expr(obj, *span);
                    if matches!(obj_ty, Type::RawPtr { is_mut: false, .. }) {
                        self.error(
                            codes::MUTATION_ERROR,
                            *span,
                            "cannot write through immutable raw pointer `*T`; use `*mut T`",
                        );
                    }
                }
                if is_whole_var && matches!(val_ty, Type::Slice(_) | Type::MutSlice(_) | Type::View { .. })
                    && let Expr::Ident(bname) = target {
                        self.register_borrow(bname, value, &val_ty, *span);
                    }
                if let Expr::Index { obj, .. } = target {
                    let obj_ty = self.check_expr(obj, *span);
                    if matches!(obj_ty, Type::Slice(_)) {
                        self.error(
                            codes::MUTATION_ERROR,
                            *span,
                            "cannot mutate elements of read-only `Slice`; use `MutSlice`",
                        );
                    }
                }
                if !val_ty.is_compatible_with(&target_ty) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!("cannot assign `{val_ty}` to `{target_ty}`"),
                    );
                }
            }
            Stmt::Return(val, span) => {
                let ret_ty = match val {
                    Some(e) => {
                        let prev_expected = self.expected_type.clone();
                        self.expected_type = Some(self.current_ret.clone());
                        let ty = self.check_expr(e, *span);
                        self.expected_type = prev_expected;
                        let saved_loop = self.loop_entry_depth.take();
                        self.consume_expr_moves(e, &ty, *span);
                        self.loop_entry_depth = saved_loop;
                        for origin in self.collect_region_origins(e, &ty) {
                            if self.env.is_region_active(&origin) {
                                self.error(
                                    codes::MEMORY_ESCAPE,
                                    *span,
                                    format!(
                                        "value borrows from region `{origin}` and cannot escape via `return`"
                                    ),
                                );
                            }
                        }
                        if let Some(mut_caps) = self.closure_mut_captures.get(&((e as *const Expr) as usize)).cloned() {
                            for (cname, _) in mut_caps {
                                self.error(
                                    codes::MEMORY_ESCAPE,
                                    *span,
                                    format!(
                                        "closure captures mutable stack variable `{cname}` and cannot escape via `return`"
                                    ),
                                );
                            }
                        }
                        if let Expr::Call { callee, .. } = e
                            && let Expr::Field { obj, name: mname } = callee.as_ref()
                            && matches!(
                                mname.as_str(),
                                "as_slice" | "as_mut_slice" | "as_bytes" | "as_str" | "as_view"
                            )
                            && let Some(root) = Self::place_root_ident(obj)
                            && let Some(vinfo) = self.env.lookup_var(root)
                            && !vinfo.is_param
                        {
                            self.error(
                                codes::MEMORY_ESCAPE,
                                *span,
                                format!(
                                    "cannot return `{mname}()` borrowing from local variable `{root}`"
                                ),
                            );
                        }
                        ty
                    }
                    None => Type::Unit,
                };

                let expected = self.current_ret.clone();
                let ok_ret = match &expected {
                    Type::ErrorUnion { ok, err } => {
                        if ret_ty.is_compatible_with(&expected) {
                            true
                        } else if ok.is_compatible_with(err) {
                            false
                        } else {
                            ret_ty.is_compatible_with(ok) || ret_ty.is_compatible_with(err)
                        }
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
                let prev_defer = self.in_defer;
                self.in_defer = true;
                self.check_expr(expr, *span);
                self.in_defer = prev_defer;
            }
            Stmt::Break(span) | Stmt::Continue(span) => {
                if self.loop_entry_depth.is_none() {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        "`break` / `continue` cannot be used outside of a loop",
                    );
                }
            }
            Stmt::If {
                cond,
                then_block,
                else_branch,
                span,
            } => {
                let cond_ty = self.check_expr(cond, *span);
                if cond_ty != Type::Bool && cond_ty != Type::Never && cond_ty != Type::Unknown {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!("`if` condition must be `bool`, found `{cond_ty}`"),
                    );
                }
                let pre = self.env.snapshot_moved();
                self.check_block(then_block);
                let then_term = Self::block_always_terminates(then_block);
                if let Some(eb) = else_branch {
                    let after_then = self.env.snapshot_moved();
                    self.env.restore_moved(&pre);
                    self.check_stmt(eb);
                    if !then_term {
                        self.env.merge_moved_from(&after_then);
                    }
                } else if then_term {
                    self.env.restore_moved(&pre);
                }
            }
            Stmt::For {
                var_name,
                iter,
                body,
                span,
            } => {
                let iter_ty = self.check_expr(iter, *span);
                self.consume_expr_moves(iter, &iter_ty, *span);
                let elem_ty = match &iter_ty {
                    Type::Slice(t)
                    | Type::MutSlice(t)
                    | Type::DeviceSlice(t)
                    | Type::Array(t) => (**t).clone(),
                    _ if matches!(iter, Expr::Range { .. }) => Type::IntLit,
                    Type::Channel(t) => (**t).clone(),
                    _ => self.resolve_for_elem_ty(&iter_ty).unwrap_or(Type::Unknown),
                };
                let iter_origins = if self.can_carry_region(&elem_ty) || self.can_carry_region(&iter_ty)
                {
                    self.collect_region_origins(iter, &iter_ty)
                } else {
                    Vec::new()
                };
                let prev_loop = self.loop_entry_depth;
                let outer_depth = self.env.scope_depth();
                self.loop_entry_depth = Some(prev_loop.map_or(outer_depth, |d| d.min(outer_depth)));
                self.env.push_scope();
                let depth = self.env.scope_depth();
                self.env.define_var(
                    var_name.clone(),
                    VarInfo {
                        ty: elem_ty,
                        is_mut: false,
                        is_param: false,
                        moved: false,
                        moved_places: std::collections::HashSet::new(),
                        region_origins: iter_origins,
                        borrow_source: None,
                        scope_depth: depth,
                    },
                );
                let mut defers: Vec<(&Expr, zev_diag::Span)> = Vec::new();
                for s in &body.stmts {
                    if let Stmt::Defer(expr, dspan) = s {
                        defers.push((expr, *dspan));
                    } else {
                        self.check_stmt(s);
                    }
                }
                let prev_defer = std::mem::replace(&mut self.in_defer, true);
                for (expr, dspan) in defers.into_iter().rev() {
                    self.check_expr(expr, dspan);
                }
                self.in_defer = prev_defer;
                self.env.pop_scope();
                self.loop_entry_depth = prev_loop;
            }
            Stmt::While { cond, body, span } => {
                let prev_loop = self.loop_entry_depth;
                let outer_depth = self.env.scope_depth();
                self.loop_entry_depth = Some(prev_loop.map_or(outer_depth, |d| d.min(outer_depth)));
                let cond_ty = self.check_expr(cond, *span);
                if cond_ty != Type::Bool && cond_ty != Type::Never && cond_ty != Type::Unknown {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!("`while` condition must be `bool`, found `{cond_ty}`"),
                    );
                }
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
                let init_ty = self.check_expr(init, *span);
                let valid_arena = match &init_ty {
                    Type::Unknown => true,
                    Type::Struct { name: sn, .. } if sn == "Arena" => true,
                    Type::ErrorUnion { ok, .. } => matches!(ok.as_ref(), Type::Struct { name: sn, .. } if sn == "Arena"),
                    _ => false,
                };
                if !valid_arena {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!("`region` initializer must be `Arena` or `Arena ! AllocError`, found `{init_ty}`"),
                    );
                }
                self.env.push_scope();
                let depth = self.env.scope_depth();
                self.env.active_regions.push((name.clone(), depth));
                self.env.define_var(
                    name.clone(),
                    VarInfo {
                        ty: Type::Unknown,
                        is_mut: false,
                        is_param: false,
                        moved: false,
                        moved_places: std::collections::HashSet::new(),
                        region_origins: vec![name.clone()],
                        borrow_source: None,
                        scope_depth: depth,
                    },
                );
                let mut defers: Vec<(&Expr, zev_diag::Span)> = Vec::new();
                for s in &body.stmts {
                    if let Stmt::Defer(expr, dspan) = s {
                        defers.push((expr, *dspan));
                    } else {
                        self.check_stmt(s);
                    }
                }
                let prev_defer = std::mem::replace(&mut self.in_defer, true);
                for (expr, dspan) in defers.into_iter().rev() {
                    self.check_expr(expr, dspan);
                }
                self.in_defer = prev_defer;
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

    fn stmt_contains_break(s: &Stmt) -> bool {
        match s {
            Stmt::Break(_) => true,
            Stmt::If {
                then_block,
                else_branch,
                ..
            } => {
                Self::block_contains_break(then_block)
                    || else_branch.as_deref().is_some_and(Self::stmt_contains_break)
            }
            Stmt::Match { arms, .. } => arms.iter().any(|a| match &a.body {
                MatchBody::Block(b) => Self::block_contains_break(b),
                MatchBody::Expr(_) => false,
            }),
            Stmt::Unsafe { body, .. } | Stmt::Region { body, .. } => {
                Self::block_contains_break(body)
            }
            _ => false,
        }
    }

    fn block_contains_break(b: &Block) -> bool {
        b.stmts.iter().any(Self::stmt_contains_break)
    }

    pub(super) fn stmt_terminates(s: &Stmt) -> bool {
        match s {
            Stmt::Return(_, _) => true,
            Stmt::Expr(Expr::Call { callee, .. }, _) => {
                matches!(callee.as_ref(), Expr::Ident(n) if n == "panic")
            }
            Stmt::Loop { body, .. } => !Self::block_contains_break(body),
            Stmt::Unsafe { body, .. } | Stmt::Region { body, .. } => {
                Self::block_always_terminates(body)
            }
            Stmt::If {
                then_block,
                else_branch: Some(eb),
                ..
            } => Self::block_always_terminates(then_block) && Self::stmt_terminates(eb),
            Stmt::Match { arms, .. } => {
                !arms.is_empty()
                    && arms.iter().all(|a| match &a.body {
                        MatchBody::Expr(Expr::Call { callee, .. }) => {
                            matches!(callee.as_ref(), Expr::Ident(n) if n == "panic")
                        }
                        MatchBody::Expr(_) => false,
                        MatchBody::Block(b) => Self::block_always_terminates(b),
                    })
            }
            _ => false,
        }
    }

    pub(super) fn block_always_terminates(b: &Block) -> bool {
        b.stmts.iter().any(Self::stmt_terminates)
    }

    fn register_pattern_borrows(
        &mut self,
        pat: &Pattern,
        value: &Expr,
        ty: &Type,
        span: zev_diag::Span,
    ) {
        match pat {
            Pattern::Ident(bname) => {
                if matches!(ty, Type::Slice(_) | Type::MutSlice(_) | Type::View { .. }) {
                    self.register_borrow(bname, value, ty, span);
                }
            }
            Pattern::Tuple(pats) => {
                let elem_tys = match ty {
                    Type::Tuple(ts) => Some(ts.as_slice()),
                    _ => None,
                };
                if let Expr::Tuple(vals) = value {
                    for (i, p) in pats.iter().enumerate() {
                        if let Some(v) = vals.get(i) {
                            let sub_ty = elem_tys.and_then(|ts| ts.get(i)).unwrap_or(&Type::Unknown);
                            self.register_pattern_borrows(p, v, sub_ty, span);
                        }
                    }
                }
            }
            Pattern::Variant { args, .. } => {
                if let Expr::Call { args: call_args, .. } = value
                    && args.len() == 1 && call_args.len() == 1 {
                        self.register_pattern_borrows(&args[0], &call_args[0].value, ty, span);
                    }
            }
            Pattern::Wildcard => {}
        }
    }

    fn resolve_borrow_root<'b>(&'b self, expr: &'b Expr) -> Option<&'b str> {
        let mut cur = Self::borrow_source_ident(expr)?;
        let mut hops = 0;
        while hops < 16 {
            if let Some(info) = self.env.lookup_var(cur)
                && let Some(parent) = &info.borrow_source {
                    cur = parent.as_str();
                    hops += 1;
                    continue;
                }
            break;
        }
        Some(cur)
    }

    fn register_borrow(&mut self, bname: &str, value: &Expr, borrow_ty: &Type, span: zev_diag::Span) {
        let Some(owner) = self.resolve_borrow_root(value).map(str::to_string) else {
            return;
        };
        if owner == bname {
            return;
        }
        self.register_borrow_on_owner(bname, &owner, borrow_ty, span);
    }

    fn register_borrow_on_owner(
        &mut self,
        bname: &str,
        owner: &str,
        borrow_ty: &Type,
        span: zev_diag::Span,
    ) {
        let is_mut_borrow = matches!(borrow_ty, Type::MutSlice(_));
        if is_mut_borrow {
            if let Some(existing) = self.env.active_borrower(owner)
                && existing != bname {
                    self.error(
                        codes::MUTATION_ERROR,
                        span,
                        format!("cannot mutably borrow `{owner}` as `{bname}` while already borrowed by `{existing}`"),
                    );
                }
        } else if let Some(existing) = self.env.active_mut_borrower(owner)
            && existing != bname {
                self.error(
                    codes::MUTATION_ERROR,
                    span,
                    format!("cannot borrow `{owner}` as `{bname}` while mutably borrowed by `{existing}`"),
                );
            }
        let mut owner_depth = self.env.scope_depth();
        if let (Some(owner_info), Some(b_info)) = (self.env.lookup_var(owner), self.env.lookup_var(bname)) {
            owner_depth = owner_info.scope_depth;
            if owner_info.scope_depth > b_info.scope_depth {
                self.error(
                    codes::MEMORY_ESCAPE,
                    span,
                    format!("borrow `{bname}` cannot outlive inner owner `{owner}`"),
                );
            }
        }
        if let Some(b_info) = self.env.lookup_var_mut(bname) {
            b_info.borrow_source = Some(owner.to_string());
        }
        let depth = self.env.scope_depth();
        self.env.add_borrow(
            owner.to_string(),
            owner_depth,
            bname.to_string(),
            depth,
            is_mut_borrow,
        );
    }

    fn borrow_source_ident(expr: &Expr) -> Option<&str> {
        match expr {
            Expr::Index { obj, index } if matches!(index.as_ref(), Expr::Range { .. }) => {
                Self::place_root_ident(obj)
            }
            Expr::Call { callee, .. } => {
                if let Expr::Field { obj, name } = callee.as_ref()
                    && matches!(
                        name.as_str(),
                        "as_slice" | "as_mut_slice" | "as_str" | "as_bytes" | "as_view"
                    ) {
                        return Self::place_root_ident(obj);
                    }
                None
            }
            Expr::Ident(n) => Some(n.as_str()),
            _ => None,
        }
    }

    fn place_root_ident(expr: &Expr) -> Option<&str> {
        match expr {
            Expr::Ident(name) => Some(name.as_str()),
            Expr::Field { obj, .. } | Expr::Index { obj, .. } => Self::place_root_ident(obj),
            _ => None,
        }
    }

    pub(super) fn can_carry_region(&self, ty: &Type) -> bool {
        match ty {
            Type::Unit
            | Type::Never
            | Type::Bool
            | Type::Char
            | Type::Str
            | Type::String
            | Type::Int(_)
            | Type::IntLit
            | Type::Float(_)
            | Type::FloatLit
            | Type::Enum(_)
            | Type::DeviceSlice(_)
            | Type::Channel(_) => false,
            Type::Struct {
                name,
                region_bound,
                type_args,
            } => {
                if region_bound.is_some() {
                    return true;
                }
                if let Some(info) = self.env.structs.get(name) {
                    info.fields.values().any(|ft| {
                        let concrete = ft.subst_generics(&info.generics, type_args);
                        self.can_carry_region(&concrete)
                    })
                } else {
                    false
                }
            }
            Type::ErrorUnion { ok, err } => self.can_carry_region(ok) || self.can_carry_region(err),
            Type::Option(inner) => self.can_carry_region(inner),
            _ => true,
        }
    }

    pub(super) fn collect_region_origins(&self, expr: &Expr, ty: &Type) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(r) = ty.view_region() {
            out.push(r.to_string());
        }
        if let Some(recorded) = self.expr_region_origins.get(&((expr as *const Expr) as usize)) {
            out.extend(recorded.iter().cloned());
        }
        match expr {
            Expr::Ident(name) => {
                if let Some(v) = self.env.lookup_var(name) {
                    out.extend(v.region_origins.iter().cloned());
                }
            }
            Expr::Try(inner) | Expr::Unary { expr: inner, .. } | Expr::Cast { expr: inner, .. } => {
                out.extend(self.collect_region_origins(inner, ty));
            }
            Expr::Binary { left, right, .. } => {
                out.extend(self.collect_region_origins(left, &Type::Unknown));
                out.extend(self.collect_region_origins(right, &Type::Unknown));
            }
            Expr::Index { obj, .. } | Expr::Field { obj, .. } => {
                out.extend(self.collect_region_origins(obj, &Type::Unknown));
            }
            Expr::Tuple(items) | Expr::Array(items) => {
                for it in items {
                    out.extend(self.collect_region_origins(it, &Type::Unknown));
                }
            }
            Expr::StructLit { fields, .. } => {
                for (_, val) in fields {
                    out.extend(self.collect_region_origins(val, &Type::Unknown));
                }
            }
            Expr::Block(b) => {
                if let Some(recorded) = self.block_region_origins.get(&((b as *const Block) as usize)) {
                    out.extend(recorded.iter().cloned());
                } else if let Some(Stmt::Expr(tail, _)) = b.stmts.last() {
                    out.extend(self.collect_region_origins(tail, ty));
                }
            }
            Expr::If {
                then_block,
                else_expr,
                ..
            } => {
                if let Some(recorded) =
                    self.block_region_origins.get(&((then_block as *const Block) as usize))
                {
                    out.extend(recorded.iter().cloned());
                } else if let Some(Stmt::Expr(tail, _)) = then_block.stmts.last() {
                    out.extend(self.collect_region_origins(tail, ty));
                }
                if let Some(eb) = else_expr {
                    out.extend(self.collect_region_origins(eb, ty));
                }
            }
            Expr::Match { arms, .. } => {
                for arm in arms {
                    match &arm.body {
                        MatchBody::Expr(e) => out.extend(self.collect_region_origins(e, ty)),
                        MatchBody::Block(b) => {
                            if let Some(recorded) =
                                self.block_region_origins.get(&((b as *const Block) as usize))
                            {
                                out.extend(recorded.iter().cloned());
                            } else if let Some(Stmt::Expr(tail, _)) = b.stmts.last() {
                                out.extend(self.collect_region_origins(tail, ty));
                            }
                        }
                    }
                }
            }
            Expr::Closure { params, body, .. } => {
                let mut bound: std::collections::HashSet<String> =
                    params.iter().map(|p| p.name.clone()).collect();
                let mut captured = Vec::new();
                crate::checker::expr::collect_free_idents_block(body, &mut bound, &mut captured);
                for cname in captured {
                    if let Some(v) = self.env.lookup_var(&cname) {
                        out.extend(v.region_origins.iter().cloned());
                    }
                }
            }
            Expr::Call { callee, args, .. } => {
                if let Expr::Field { obj, .. } = callee.as_ref() {
                    if let Expr::Ident(name) = obj.as_ref()
                        && self.env.is_region_active(name) {
                            out.push(name.clone());
                        }
                    out.extend(self.collect_region_origins(obj, &Type::Unknown));
                }
                for a in args {
                    out.extend(self.collect_region_origins(&a.value, &Type::Unknown));
                }
            }
            _ => {}
        }
        out
    }

    pub(super) fn check_match_arms(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        span: zev_diag::Span,
    ) -> Type {
        let scrut_ty = self.check_expr(scrutinee, span);
        let moves_scrutinee = !self.is_type_copy(&scrut_ty)
            && arms.iter().any(|a| Self::pattern_binds_value(&a.pattern));
        if moves_scrutinee {
            self.consume_expr_moves(scrutinee, &scrut_ty, span);
        }
        let scrut_origins = self.collect_region_origins(scrutinee, &scrut_ty);
        let pre = self.env.snapshot_moved();
        let mut merged = pre.clone();
        let mut arm_ty: Option<Type> = None;
        let mut has_wildcard = false;
        let mut covered_variants: std::collections::HashSet<String> = std::collections::HashSet::new();

        for arm in arms {
            match &arm.pattern {
                Pattern::Wildcard | Pattern::Ident(_) => has_wildcard = true,
                Pattern::Variant { path, .. } => {
                    if let Some(last) = path.last() {
                        covered_variants.insert(last.clone());
                    }
                }
                _ => {}
            }
            self.env.restore_moved(&pre);
            self.env.push_scope();
            let pat_ty = match (&arm.pattern, &scrut_ty) {
                (Pattern::Variant { path, .. }, Type::ErrorUnion { ok, err }) => {
                    match path.last().map(String::as_str) {
                        Some("ok") => (**ok).clone(),
                        Some("err") => (**err).clone(),
                        _ => Type::Unknown,
                    }
                }
                (Pattern::Variant { path, .. }, Type::Option(inner)) => {
                    match path.last().map(String::as_str) {
                        Some("Some") | Some("some") => (**inner).clone(),
                        _ => Type::Unknown,
                    }
                }
                (Pattern::Variant { path, .. }, Type::Enum(ename)) => {
                    let vname = path.last().map(String::as_str).unwrap_or("");
                    if let Some(einfo) = self.env.enums.get(ename)
                        && let Some(ptys) = einfo.variants.get(vname)
                    {
                        if ptys.len() == 1 {
                            ptys[0].clone()
                        } else if ptys.len() > 1 {
                            Type::Tuple(ptys.clone())
                        } else {
                            Type::Unit
                        }
                    } else {
                        Type::Unknown
                    }
                }
                _ => scrut_ty.clone(),
            };
            self.bind_pattern(&arm.pattern, pat_ty, false, scrut_origins.clone());
            let cur_arm_ty = match &arm.body {
                MatchBody::Expr(e) => {
                    let t = self.check_expr(e, arm.span);
                    let origins = self.collect_region_origins(e, &t);
                    if !origins.is_empty() {
                        self.expr_region_origins
                            .insert((e as *const Expr) as usize, origins);
                    }
                    t
                }
                MatchBody::Block(b) => self.check_block_expr(b),
            };
            if let Some(prev_ty) = &arm_ty {
                if !cur_arm_ty.is_compatible_with(prev_ty) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        arm.span,
                        format!("match arm type mismatch: expected `{prev_ty}`, found `{cur_arm_ty}`"),
                    );
                }
            } else if cur_arm_ty != Type::Never {
                arm_ty = Some(cur_arm_ty);
            }
            self.env.pop_scope();
            let arm_moved = self.env.snapshot_moved();
            for (m_scope, a_scope) in merged.iter_mut().zip(arm_moved.iter()) {
                for (k, (m, mp)) in a_scope {
                    let entry = m_scope
                        .entry(k.clone())
                        .or_insert_with(|| (false, std::collections::HashSet::new()));
                    if *m {
                        entry.0 = true;
                    }
                    entry.1.extend(mp.iter().cloned());
                }
            }
        }
        self.env.restore_moved(&merged);

        if !has_wildcard {
            match &scrut_ty {
                Type::ErrorUnion { .. } => {
                    if !covered_variants.contains("ok") || !covered_variants.contains("err") {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            "non-exhaustive `match` on error union: missing `ok` or `err` arm",
                        );
                    }
                }
                Type::Option(_) => {
                    let has_some = covered_variants.contains("Some") || covered_variants.contains("some");
                    let has_none = covered_variants.contains("None") || covered_variants.contains("none");
                    if !has_some || !has_none {
                        self.error(
                            codes::TYPE_MISMATCH,
                            span,
                            "non-exhaustive `match` on `Option`: missing `Some` or `None` arm",
                        );
                    }
                }
                Type::Enum(ename) => {
                    if let Some(einfo) = self.env.enums.get(ename).cloned() {
                        for v in &einfo.variant_order {
                            if !covered_variants.contains(v) {
                                self.error(
                                    codes::TYPE_MISMATCH,
                                    span,
                                    format!("non-exhaustive `match` on `{ename}`: missing variant `{v}`"),
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        arm_ty.unwrap_or(Type::Never)
    }

    fn pattern_binds_value(pat: &Pattern) -> bool {
        match pat {
            Pattern::Wildcard => false,
            Pattern::Ident(_) => true,
            Pattern::Tuple(ps) | Pattern::Variant { args: ps, .. } => {
                ps.iter().any(Self::pattern_binds_value)
            }
        }
    }

    pub(super) fn bind_pattern(
        &mut self,
        pat: &Pattern,
        ty: Type,
        is_mut: bool,
        region_origins: Vec<String>,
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
                        is_param: false,
                        moved: false,
                        moved_places: std::collections::HashSet::new(),
                        region_origins,
                        borrow_source: None,
                        scope_depth: depth,
                    },
                );
            }
            Pattern::Tuple(pats) => {
                let elem_tys = match &ty {
                    Type::Tuple(ts) => Some(ts.as_slice()),
                    _ => None,
                };
                for (i, p) in pats.iter().enumerate() {
                    let sub_ty = elem_tys
                        .and_then(|ts| ts.get(i))
                        .cloned()
                        .unwrap_or(Type::Unknown);
                    self.bind_pattern(p, sub_ty, is_mut, region_origins.clone());
                }
            }
            Pattern::Variant { args, .. } => {
                if args.len() == 1 {
                    self.bind_pattern(&args[0], ty, is_mut, region_origins);
                } else if let Type::Tuple(ts) = ty {
                    for (i, a) in args.iter().enumerate() {
                        let sub = ts.get(i).cloned().unwrap_or(Type::Unknown);
                        self.bind_pattern(a, sub, is_mut, region_origins.clone());
                    }
                } else {
                    for a in args {
                        self.bind_pattern(a, Type::Unknown, is_mut, region_origins.clone());
                    }
                }
            }
        }
    }
}
