use std::collections::HashSet;
use std::fmt::Write;

use zev_syntax::ast::*;

use super::LlvmEmitter;

impl LlvmEmitter {
    fn collect_pattern_bound(pat: &Pattern, bound: &mut HashSet<String>) {
        match pat {
            Pattern::Ident(n) => {
                bound.insert(n.clone());
            }
            Pattern::Tuple(elems) => {
                for elem in elems {
                    Self::collect_pattern_bound(elem, bound);
                }
            }
            Pattern::Variant { args, .. } => {
                for arg in args {
                    Self::collect_pattern_bound(arg, bound);
                }
            }
            Pattern::Wildcard => {}
        }
    }

    fn collect_captures_block(
        &self,
        block: &Block,
        bound: &mut HashSet<String>,
        seen: &mut HashSet<String>,
        out: &mut Vec<(String, String)>,
    ) {
        let mut block_bound = bound.clone();
        for s in &block.stmts {
            self.collect_captures_stmt(s, &mut block_bound, seen, out);
        }
    }

    fn collect_captures_stmt(
        &self,
        stmt: &Stmt,
        bound: &mut HashSet<String>,
        seen: &mut HashSet<String>,
        out: &mut Vec<(String, String)>,
    ) {
        match stmt {
            Stmt::Binding { pattern, value, .. } => {
                self.collect_captures_expr(value, bound, seen, out);
                Self::collect_pattern_bound(pattern, bound);
            }
            Stmt::Assign { target, value, .. } => {
                self.collect_captures_expr(target, bound, seen, out);
                self.collect_captures_expr(value, bound, seen, out);
            }
            Stmt::Return(Some(e), _) | Stmt::Expr(e, _) => {
                self.collect_captures_expr(e, bound, seen, out);
            }
            Stmt::If {
                cond,
                then_block,
                else_branch,
                ..
            } => {
                self.collect_captures_expr(cond, bound, seen, out);
                self.collect_captures_block(then_block, bound, seen, out);
                if let Some(eb) = else_branch {
                    self.collect_captures_stmt(eb, bound, seen, out);
                }
            }
            Stmt::While { cond, body, .. } => {
                self.collect_captures_expr(cond, bound, seen, out);
                self.collect_captures_block(body, bound, seen, out);
            }
            Stmt::For {
                var_name,
                iter,
                body,
                ..
            } => {
                self.collect_captures_expr(iter, bound, seen, out);
                let mut loop_bound = bound.clone();
                loop_bound.insert(var_name.clone());
                self.collect_captures_block(body, &mut loop_bound, seen, out);
            }
            Stmt::Loop { body: b, .. } | Stmt::Unsafe { body: b, .. } => {
                self.collect_captures_block(b, bound, seen, out);
            }
            Stmt::Region {
                name, init, body, ..
            } => {
                self.collect_captures_expr(init, bound, seen, out);
                let mut reg_bound = bound.clone();
                reg_bound.insert(name.clone());
                self.collect_captures_block(body, &mut reg_bound, seen, out);
            }
            Stmt::Defer(e, _) => {
                self.collect_captures_expr(e, bound, seen, out);
            }
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                self.collect_captures_expr(scrutinee, bound, seen, out);
                for arm in arms {
                    let mut arm_bound = bound.clone();
                    Self::collect_pattern_bound(&arm.pattern, &mut arm_bound);
                    match &arm.body {
                        MatchBody::Expr(e) => self.collect_captures_expr(e, &mut arm_bound, seen, out),
                        MatchBody::Block(b) => self.collect_captures_block(b, &mut arm_bound, seen, out),
                    }
                }
            }
            _ => {}
        }
    }

    fn collect_captures_expr(
        &self,
        expr: &Expr,
        bound: &mut HashSet<String>,
        seen: &mut HashSet<String>,
        out: &mut Vec<(String, String)>,
    ) {
        match expr {
            Expr::Ident(n) => {
                if !bound.contains(n) && seen.insert(n.clone())
                    && let Some((_, ty)) = self.vars.get(n) {
                        out.push((n.clone(), ty.clone()));
                    }
            }
            Expr::Binary { left, right, .. } => {
                self.collect_captures_expr(left, bound, seen, out);
                self.collect_captures_expr(right, bound, seen, out);
            }
            Expr::Unary { expr: inner, .. }
            | Expr::Cast { expr: inner, .. }
            | Expr::Try(inner)
            | Expr::Field { obj: inner, .. } => {
                self.collect_captures_expr(inner, bound, seen, out);
            }
            Expr::Index { obj, index } => {
                self.collect_captures_expr(obj, bound, seen, out);
                self.collect_captures_expr(index, bound, seen, out);
            }
            Expr::Call { callee, args, .. } => {
                self.collect_captures_expr(callee, bound, seen, out);
                for a in args {
                    self.collect_captures_expr(&a.value, bound, seen, out);
                }
            }
            Expr::StructLit { fields, .. } => {
                for (_, v) in fields {
                    self.collect_captures_expr(v, bound, seen, out);
                }
            }
            Expr::Tuple(items) | Expr::Array(items) => {
                for it in items {
                    self.collect_captures_expr(it, bound, seen, out);
                }
            }
            Expr::Range { start, end, .. } => {
                self.collect_captures_expr(start, bound, seen, out);
                self.collect_captures_expr(end, bound, seen, out);
            }
            Expr::Closure { params, body, .. } => {
                let mut inner_bound = bound.clone();
                for p in params {
                    inner_bound.insert(p.name.clone());
                }
                self.collect_captures_block(body, &mut inner_bound, seen, out);
            }
            Expr::Match { scrutinee, arms } => {
                self.collect_captures_expr(scrutinee, bound, seen, out);
                for arm in arms {
                    let mut arm_bound = bound.clone();
                    Self::collect_pattern_bound(&arm.pattern, &mut arm_bound);
                    match &arm.body {
                        MatchBody::Expr(e) => self.collect_captures_expr(e, &mut arm_bound, seen, out),
                        MatchBody::Block(b) => self.collect_captures_block(b, &mut arm_bound, seen, out),
                    }
                }
            }
            Expr::If {
                cond,
                then_block,
                else_expr,
            } => {
                self.collect_captures_expr(cond, bound, seen, out);
                self.collect_captures_block(then_block, bound, seen, out);
                if let Some(el) = else_expr {
                    self.collect_captures_expr(el, bound, seen, out);
                }
            }
            Expr::Block(b) => self.collect_captures_block(b, bound, seen, out),
            Expr::FString(parts) => {
                for p in parts {
                    if let FStringPart::Expr(e) = p {
                        self.collect_captures_expr(e, bound, seen, out);
                    }
                }
            }
            _ => {}
        }
    }

    fn root_ident_of_lvalue(expr: &Expr) -> Option<&str> {
        match expr {
            Expr::Ident(n) => Some(n.as_str()),
            Expr::Field { obj, .. } | Expr::Index { obj, .. } => Self::root_ident_of_lvalue(obj),
            _ => None,
        }
    }

    fn collect_mut_captures_block(&self, block: &Block, out: &mut HashSet<String>) {
        for s in &block.stmts {
            self.collect_mut_captures_stmt(s, out);
        }
    }

    fn collect_mut_captures_stmt(&self, stmt: &Stmt, out: &mut HashSet<String>) {
        match stmt {
            Stmt::Assign { target, value, .. } => {
                if let Some(root) = Self::root_ident_of_lvalue(target) {
                    out.insert(root.to_string());
                }
                self.collect_mut_captures_expr(value, out);
            }
            Stmt::Binding { value, .. } | Stmt::Return(Some(value), _) | Stmt::Expr(value, _) | Stmt::Defer(value, _) => {
                self.collect_mut_captures_expr(value, out);
            }
            Stmt::If { cond, then_block, else_branch, .. } => {
                self.collect_mut_captures_expr(cond, out);
                self.collect_mut_captures_block(then_block, out);
                if let Some(eb) = else_branch {
                    self.collect_mut_captures_stmt(eb, out);
                }
            }
            Stmt::While { cond, body, .. } => {
                self.collect_mut_captures_expr(cond, out);
                self.collect_mut_captures_block(body, out);
            }
            Stmt::For { iter, body, .. } => {
                self.collect_mut_captures_expr(iter, out);
                self.collect_mut_captures_block(body, out);
            }
            Stmt::Loop { body: b, .. } | Stmt::Unsafe { body: b, .. } => {
                self.collect_mut_captures_block(b, out);
            }
            Stmt::Region { init, body, .. } => {
                self.collect_mut_captures_expr(init, out);
                self.collect_mut_captures_block(body, out);
            }
            Stmt::Match { scrutinee, arms, .. } => {
                self.collect_mut_captures_expr(scrutinee, out);
                for arm in arms {
                    match &arm.body {
                        MatchBody::Expr(e) => self.collect_mut_captures_expr(e, out),
                        MatchBody::Block(b) => self.collect_mut_captures_block(b, out),
                    }
                }
            }
            _ => {}
        }
    }

    fn collect_mut_captures_expr(&self, expr: &Expr, out: &mut HashSet<String>) {
        match expr {
            Expr::Call { callee, args, .. } => {
                self.collect_mut_captures_expr(callee, out);
                for a in args {
                    if a.intent == Intent::Mut
                        && let Some(root) = Self::root_ident_of_lvalue(&a.value)
                    {
                        out.insert(root.to_string());
                    }
                    self.collect_mut_captures_expr(&a.value, out);
                }
            }
            Expr::Binary { left, right, .. } | Expr::Index { obj: left, index: right } | Expr::Range { start: left, end: right, .. } => {
                self.collect_mut_captures_expr(left, out);
                self.collect_mut_captures_expr(right, out);
            }
            Expr::Unary { expr: inner, .. } | Expr::Cast { expr: inner, .. } | Expr::Try(inner) | Expr::Field { obj: inner, .. } => {
                self.collect_mut_captures_expr(inner, out);
            }
            Expr::Block(b) | Expr::Closure { body: b, .. } => self.collect_mut_captures_block(b, out),
            Expr::If { cond, then_block, else_expr } => {
                self.collect_mut_captures_expr(cond, out);
                self.collect_mut_captures_block(then_block, out);
                if let Some(el) = else_expr {
                    self.collect_mut_captures_expr(el, out);
                }
            }
            Expr::Match { scrutinee, arms } => {
                self.collect_mut_captures_expr(scrutinee, out);
                for arm in arms {
                    match &arm.body {
                        MatchBody::Expr(e) => self.collect_mut_captures_expr(e, out),
                        MatchBody::Block(b) => self.collect_mut_captures_block(b, out),
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn emit_closure_expr(
        &mut self,
        params: &[Param],
        ret: Option<&TypeExpr>,
        body: &Block,
    ) -> Result<(String, String), String> {
        let mut bound: HashSet<String> = params.iter().map(|p| p.name.clone()).collect();
        let mut seen = HashSet::new();
        let mut captures = Vec::new();
        self.collect_captures_block(body, &mut bound, &mut seen, &mut captures);

        let cid = self.closure_id;
        self.closure_id += 1;
        let fn_name = format!("__zev_closure_{cid}");
        let env_struct = format!("%env.{cid}");

        let mut mut_caps = HashSet::new();
        self.collect_mut_captures_block(body, &mut mut_caps);
        let cap_is_mut: Vec<bool> = captures
            .iter()
            .map(|(cname, _)| mut_caps.contains(cname) || self.mut_vars.contains(cname))
            .collect();

        // Allocate and populate environment struct in the caller if there are captures
        let env_ptr = if captures.is_empty() {
            "null".to_string()
        } else {
            let cap_tys: Vec<String> = captures
                .iter()
                .zip(cap_is_mut.iter())
                .map(|((_, t), &is_mut)| if is_mut { "ptr".to_string() } else { t.clone() })
                .collect();
            let env_struct_ty = format!("{{ {} }}", cap_tys.join(", "));
            let _ = writeln!(self.globals, "{env_struct} = type {env_struct_ty}");
            let alloc_sz = self.llvm_sizeof(&env_struct_ty).max(1);
            let ep = self.next_tmp();
            let _ = writeln!(self.out, "  {ep} = call ptr @malloc(i64 {alloc_sz})");
            for (idx, ((cname, cty), &is_mut)) in captures.iter().zip(cap_is_mut.iter()).enumerate() {
                let (vptr, vty) = self.vars.get(cname).cloned().unwrap();
                let gep = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {gep} = getelementptr inbounds {env_struct}, ptr {ep}, i32 0, i32 {idx}"
                );
                if is_mut {
                    if self.mut_vars.contains(cname) && vty == "ptr" {
                        let inner_ptr = self.next_tmp();
                        let _ = writeln!(self.out, "  {inner_ptr} = load ptr, ptr {vptr}");
                        let _ = writeln!(self.out, "  store ptr {inner_ptr}, ptr {gep}");
                    } else {
                        let _ = writeln!(self.out, "  store ptr {vptr}, ptr {gep}");
                    }
                } else {
                    let val = self.next_tmp();
                    let _ = writeln!(self.out, "  {val} = load {cty}, ptr {vptr}");
                    let _ = writeln!(self.out, "  store {cty} {val}, ptr {gep}");
                }
            }
            ep
        };

        // Determine return type
        let ret_ty = if let Some(rt) = ret {
            self.llvm_ty(rt)
        } else if let Some(TypeExpr::Fn { ret: fr, .. }) = &self.current_ret_type_expr {
            self.llvm_ty(fr)
        } else {
            let has_ret_val = body
                .stmts
                .iter()
                .any(|s| matches!(s, Stmt::Return(Some(_), _)))
                || matches!(body.stmts.last(), Some(Stmt::Expr(_, _)));
            if has_ret_val {
                "i32".to_string()
            } else {
                "void".to_string()
            }
        };

        // Save emitter state while generating the closure function body
        let saved_out = std::mem::take(&mut self.out);
        let saved_vars = std::mem::take(&mut self.vars);
        let saved_var_te = self.var_type_exprs.clone();
        let saved_slice_elems = std::mem::take(&mut self.var_slice_elems);
        let saved_fn_sigs = std::mem::take(&mut self.fn_var_sigs);
        let saved_unsigned = std::mem::take(&mut self.unsigned_vars);
        let saved_mut = std::mem::take(&mut self.mut_vars);
        for (cname, _) in &captures {
            if saved_mut.contains(cname) {
                self.mut_vars.insert(cname.clone());
            }
        }
        let saved_tmp = self.tmp_id;
        let saved_lbl = std::mem::replace(&mut self.current_lbl, "entry".to_string());
        let saved_ret_te = self.current_ret_type_expr.take();
        let saved_loops = std::mem::take(&mut self.loop_stack);
        let saved_defers = std::mem::take(&mut self.defer_stack);
        let saved_rfrees = std::mem::take(&mut self.region_frees);
        let saved_drops = std::mem::take(&mut self.drop_vars);
        let saved_drop_flags = std::mem::take(&mut self.drop_flags);
        let saved_moved = std::mem::take(&mut self.moved_vars);
        self.defer_stack.push(Vec::new());
        self.region_frees.push(Vec::new());
        self.drop_vars.push(Vec::new());
        self.tmp_id = 0;
        self.current_ret_type_expr = ret.cloned();

        let mut sig_params = vec!["ptr %__zev_env".to_string()];
        let mut param_tys = Vec::new();
        for p in params {
            let pty = p
                .ty
                .as_ref()
                .map(|t| self.llvm_ty(t))
                .unwrap_or_else(|| "i64".to_string());
            param_tys.push(pty.clone());
            sig_params.push(format!("{pty} %arg_{}", p.name));
        }

        let _ = writeln!(
            self.out,
            "define internal {ret_ty} @{fn_name}({}) {{\nentry:",
            sig_params.join(", ")
        );

        for (idx, ((cname, cty), &is_mut)) in captures.iter().zip(cap_is_mut.iter()).enumerate() {
            let gep = self.next_tmp();
            let _ = writeln!(
                self.out,
                "  {gep} = getelementptr inbounds {env_struct}, ptr %__zev_env, i32 0, i32 {idx}"
            );
            if is_mut {
                let cap_ptr = self.next_tmp();
                let _ = writeln!(self.out, "  {cap_ptr} = load ptr, ptr {gep}");
                self.vars.insert(cname.clone(), (cap_ptr, cty.clone()));
            } else {
                let loaded = self.next_tmp();
                let _ = writeln!(self.out, "  {loaded} = load {cty}, ptr {gep}");
                let aptr = self.next_tmp();
                let _ = writeln!(self.out, "  {aptr} = alloca {cty}");
                let _ = writeln!(self.out, "  store {cty} {loaded}, ptr {aptr}");
                self.vars.insert(cname.clone(), (aptr, cty.clone()));
            }
        }

        for (p, pty) in params.iter().zip(param_tys.iter()) {
            let aptr = self.next_tmp();
            let _ = writeln!(self.out, "  {aptr} = alloca {pty}");
            let _ = writeln!(self.out, "  store {pty} %arg_{}, ptr {aptr}", p.name);
            self.vars.insert(p.name.clone(), (aptr, pty.clone()));
        }

        let mut terminated = false;
        let len = body.stmts.len();
        for (i, s) in body.stmts.iter().enumerate() {
            if i + 1 == len && ret_ty != "void"
                && let Stmt::Expr(e, _) = s {
                    self.mark_expr_moved(e);
                    let (vr, vt) = self.emit_expr(e)?;
                    let c = self.coerce(&vr, &vt, &ret_ty);
                    self.emit_all_defers(&ret_ty)?;
                    let _ = writeln!(self.out, "  ret {ret_ty} {c}");
                    terminated = true;
                    break;
                }
            if self.emit_stmt(s, &ret_ty)? {
                terminated = true;
                break;
            }
        }
        if !terminated {
            let defers = self.defer_stack.pop().unwrap_or_default();
            let rfrees = self.region_frees.pop().unwrap_or_default();
            let drops = self.drop_vars.pop().unwrap_or_default();
            for d in defers.iter().rev() {
                let _ = self.emit_stmt(d, &ret_ty)?;
            }
            for (_vname, vptr, dfn, df_ptr) in drops.iter().rev() {
                self.emit_drop_if_alive(vptr, dfn, df_ptr);
            }
            for buf in rfrees.iter().rev() {
                let _ = writeln!(self.out, "  call void @free(ptr {buf})");
            }
            if ret_ty == "void" {
                self.out.push_str("  ret void\n");
            } else {
                let z = Self::zero_val_for(&ret_ty);
                let _ = writeln!(self.out, "  ret {ret_ty} {z}");
            }
        }
        self.out.push_str("}\n\n");

        let fn_code = std::mem::replace(&mut self.out, saved_out);
        self.extra_fns.push_str(&Self::hoist_entry_allocas(&fn_code));

        self.vars = saved_vars;
        self.var_type_exprs = saved_var_te;
        self.var_slice_elems = saved_slice_elems;
        self.fn_var_sigs = saved_fn_sigs;
        self.unsigned_vars = saved_unsigned;
        self.mut_vars = saved_mut;
        self.tmp_id = saved_tmp;
        self.current_lbl = saved_lbl;
        self.current_ret_type_expr = saved_ret_te;
        self.loop_stack = saved_loops;
        self.defer_stack = saved_defers;
        self.region_frees = saved_rfrees;
        self.drop_vars = saved_drops;
        self.drop_flags = saved_drop_flags;
        self.moved_vars = saved_moved;

        let c0 = self.next_tmp();
        let _ = writeln!(
            self.out,
            "  {c0} = insertvalue {{ ptr, ptr }} undef, ptr @{fn_name}, 0"
        );
        let c1 = self.next_tmp();
        let _ = writeln!(
            self.out,
            "  {c1} = insertvalue {{ ptr, ptr }} {c0}, ptr {env_ptr}, 1"
        );
        Ok((c1, "{ ptr, ptr }".to_string()))
    }
}
