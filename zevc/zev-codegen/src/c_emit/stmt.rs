use std::collections::HashSet;
use std::fmt::Write;

use zev_syntax::ast::*;

use crate::c_emit::CEmitter;

impl CEmitter {
    fn bind_tuple_pattern(
        &mut self,
        pattern: &Pattern,
        val_expr: &str,
        c_ty: &str,
        ty_opt: Option<&TypeExpr>,
    ) {
        match pattern {
            Pattern::Wildcard => {}
            Pattern::Ident(vname) => {
                let ety = ty_opt.cloned().unwrap_or(TypeExpr::Named {
                    name: "i64".to_string(),
                    args: Vec::new(),
                });
                let ec = self.c_type(&ety);
                self.var_types.insert(vname.clone(), ety);
                self.write_indent();
                let _ = writeln!(self.out, "{ec} {vname} = {val_expr};");
            }
            Pattern::Tuple(pats) => {
                let tmp = self.next_tmp("tup");
                self.write_indent();
                let _ = writeln!(self.out, "{c_ty} {tmp} = {val_expr};");
                let elem_tys: Vec<TypeExpr> = match ty_opt {
                    Some(TypeExpr::Tuple(ts)) => ts.clone(),
                    _ => Vec::new(),
                };
                for (idx, p) in pats.iter().enumerate() {
                    let sub_ty = elem_tys.get(idx);
                    let sub_c = sub_ty
                        .map(|t| self.c_type(t))
                        .unwrap_or_else(|| "int64_t".to_string());
                    let sub_val = format!("{tmp}.f{idx}");
                    self.bind_tuple_pattern(p, &sub_val, &sub_c, sub_ty);
                }
            }
            Pattern::Variant { .. } => {}
        }
    }

    pub(super) fn emit_block(&mut self, block: &Block) -> Result<(), String> {
        self.out.push_str("{\n");
        self.indent += 1;
        self.defer_stack.push(Vec::new());
        for stmt in &block.stmts {
            self.emit_stmt(stmt)?;
        }
        self.emit_defers_for_current_scope()?;
        self.defer_stack.pop();
        self.indent -= 1;
        self.write_indent();
        self.out.push('}');
        Ok(())
    }

    pub(super) fn emit_defers_for_current_scope(&mut self) -> Result<(), String> {
        if let Some(defers) = self.defer_stack.last().cloned() {
            for stmt_str in defers.iter().rev() {
                self.write_indent();
                let _ = writeln!(self.out, "{stmt_str};");
            }
        }
        Ok(())
    }

    pub(super) fn emit_all_defers_on_return(&mut self) -> Result<(), String> {
        let all: Vec<Vec<String>> = self.defer_stack.clone();
        for scope in all.iter().rev() {
            for stmt_str in scope.iter().rev() {
                self.write_indent();
                let _ = writeln!(self.out, "{stmt_str};");
            }
        }
        Ok(())
    }

    pub(super) fn emit_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match stmt {
            Stmt::Binding {
                is_const,
                pattern,
                ty,
                value,
                ..
            } => {
                if let Pattern::Tuple(pats) = pattern {
                    let is_split_once = matches!(
                        value,
                        Expr::Call { callee, .. }
                            if matches!(
                                callee.as_ref(),
                                Expr::Field { obj, name }
                                    if matches!(obj.as_ref(), Expr::Ident(m) if m == "bytes")
                                        && name == "split_once"
                            )
                    );
                    if pats.len() == 2 && is_split_once {
                        let val = self.emit_expr_str(value)?;
                        self.flush_pre_stmts();
                        let pair_tmp = self.next_tmp("pair");
                        self.write_indent();
                        let _ = writeln!(self.out, "ZevSplitPair {pair_tmp} = {val};");
                        let slice_c = self
                            .slice_types
                            .get("uint8_t")
                            .map(|s| s.c_name.clone())
                            .unwrap_or_else(|| "ZevSlice_uint8_t_0".to_string());
                        if let Pattern::Ident(n0) = &pats[0] {
                            self.var_types.insert(
                                n0.clone(),
                                TypeExpr::Named {
                                    name: "Slice".to_string(),
                                    args: vec![TypeArg::Type(TypeExpr::Named {
                                        name: "u8".to_string(),
                                        args: Vec::new(),
                                    })],
                                },
                            );
                            self.write_indent();
                            let _ = writeln!(self.out, "{slice_c} {n0} = {pair_tmp}.left;");
                        }
                        if let Pattern::Ident(n1) = &pats[1] {
                            self.var_types.insert(
                                n1.clone(),
                                TypeExpr::Named {
                                    name: "Slice".to_string(),
                                    args: vec![TypeArg::Type(TypeExpr::Named {
                                        name: "u8".to_string(),
                                        args: Vec::new(),
                                    })],
                                },
                            );
                            self.write_indent();
                            let _ = writeln!(self.out, "{slice_c} {n1} = {pair_tmp}.right;");
                        }
                        return Ok(());
                    }
                }
                if let Pattern::Tuple(_) = pattern {
                    let val = self.emit_expr_str(value)?;
                    self.flush_pre_stmts();
                    let inferred_ty = ty.clone().or_else(|| self.infer_type_expr(value));
                    let c_ty = inferred_ty
                        .as_ref()
                        .map(|t| self.c_type(t))
                        .unwrap_or_else(|| self.infer_c_type(value));
                    self.bind_tuple_pattern(pattern, &val, &c_ty, inferred_ty.as_ref());
                    return Ok(());
                }
                let name = match pattern {
                    Pattern::Ident(n) => n.clone(),
                    Pattern::Wildcard => self.next_tmp("discard"),
                    _ => return Err("Stage 1 codegen supports identifier bindings only".into()),
                };
                if let Expr::Call {
                    callee, type_args, ..
                } = value
                {
                    if let Expr::Field { obj, name: mname } = callee.as_ref() {
                        if matches!(obj.as_ref(), Expr::Ident(m) if m == "gpu") && mname == "shared" {
                            let elem_c = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.c_type(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "float".to_string());
                            let sz = type_args
                                .get(1)
                                .and_then(|a| match a {
                                    TypeArg::Int(n) => Some(n.as_str()),
                                    _ => None,
                                })
                                .unwrap_or("64");
                            self.write_indent();
                            let _ = writeln!(self.out, "{elem_c} {name}[{sz}] = {{0}};");
                            return Ok(());
                        }
                    }
                }
                let inferred_ty = ty.clone().or_else(|| self.infer_type_expr(value));
                self.var_types.insert(
                    name.clone(),
                    inferred_ty.clone().unwrap_or(TypeExpr::Named {
                        name: "i64".to_string(),
                        args: Vec::new(),
                    }),
                );
                let val = self.emit_expr_str(value)?;
                self.flush_pre_stmts();
                let c_ty = if matches!(value, Expr::Closure { .. }) {
                    if let Some(cinfo) = self.last_closure_info.take() {
                        let cn = cinfo.c_name.clone();
                        self.closure_vars.insert(name.clone(), cinfo);
                        cn
                    } else {
                        inferred_ty
                            .as_ref()
                            .map(|t| self.c_type(t))
                            .unwrap_or_else(|| self.infer_c_type(value))
                    }
                } else {
                    self.last_closure_info = None;
                    if let Some(TypeExpr::Fn { params: fp, ret: fr }) = &inferred_ty {
                        let pcs: Vec<String> = fp.iter().map(|t| self.c_type(t)).collect();
                        let rc = self.c_type(fr);
                        let finfo = self.get_or_register_fn_type(&pcs, &rc);
                        self.closure_vars.insert(
                            name.clone(),
                            crate::c_emit::ClosureInfo {
                                c_name: finfo.c_name,
                                ret_ty: Some((**fr).clone()),
                            },
                        );
                    }
                    inferred_ty
                        .as_ref()
                        .map(|t| self.c_type(t))
                        .unwrap_or_else(|| self.infer_c_type(value))
                };
                self.write_indent();
                let qual = if *is_const { "const " } else { "" };
                let _ = writeln!(self.out, "{qual}{c_ty} {name} = {val};");
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                let lhs = self.emit_expr_str(target)?;
                let rhs = self.emit_expr_str(value)?;
                self.flush_pre_stmts();
                self.write_indent();
                let _ = writeln!(self.out, "{lhs} {op} {rhs};");
            }
            Stmt::Return(val, _) => {
                let rendered_ret = self.emit_return_value(val.as_ref())?;
                self.flush_pre_stmts();
                if !self.current_ensures.is_empty() {
                    match rendered_ret {
                        Some(v) => {
                            let ret_c = self
                                .current_fn_ret
                                .as_ref()
                                .map(|t| self.c_type(t))
                                .unwrap_or_else(|| "int64_t".to_string());
                            let res_var = self.next_tmp("ret");
                            self.write_indent();
                            let _ = writeln!(self.out, "{ret_c} {res_var} = {v};");
                            self.write_indent();
                            let _ = writeln!(self.out, "{ret_c} result = {res_var};");
                            self.emit_ensures_checks()?;
                            self.emit_all_defers_on_return()?;
                            self.write_indent();
                            let _ = writeln!(self.out, "return {res_var};");
                        }
                        None => {
                            self.emit_ensures_checks()?;
                            self.emit_all_defers_on_return()?;
                            self.write_indent();
                            self.out.push_str("return;\n");
                        }
                    }
                } else {
                    self.emit_all_defers_on_return()?;
                    self.write_indent();
                    match rendered_ret {
                        Some(v) => {
                            let _ = writeln!(self.out, "return {v};");
                        }
                        None => self.out.push_str("return;\n"),
                    }
                }
            }
            Stmt::Defer(expr, _) => {
                let s = self.emit_expr_str(expr)?;
                self.flush_pre_stmts();
                if let Some(top) = self.defer_stack.last_mut() {
                    top.push(s);
                }
            }
            Stmt::Break(_) => {
                self.emit_defers_for_current_scope()?;
                self.write_indent();
                self.out.push_str("break;\n");
            }
            Stmt::Continue(_) => {
                self.emit_defers_for_current_scope()?;
                self.write_indent();
                self.out.push_str("continue;\n");
            }
            Stmt::If {
                cond,
                then_block,
                else_branch,
                ..
            } => {
                let c = self.emit_expr_str(cond)?;
                self.flush_pre_stmts();
                self.write_indent();
                self.emit_if_with_cond(&c, then_block, else_branch.as_deref())?;
                self.out.push('\n');
            }
            Stmt::For {
                var_name,
                iter,
                body,
                ..
            } => {
                if let Expr::Range {
                    start,
                    end,
                    inclusive,
                } = iter
                {
                    let s = self.emit_expr_str(start)?;
                    let e = self.emit_expr_str(end)?;
                    self.flush_pre_stmts();
                    self.var_types.insert(
                        var_name.clone(),
                        TypeExpr::Named {
                            name: "i64".to_string(),
                            args: Vec::new(),
                        },
                    );
                    let cmp = if *inclusive { "<=" } else { "<" };
                    self.write_indent();
                    let _ = write!(
                        self.out,
                        "for (int64_t {var_name} = {s}; {var_name} {cmp} {e}; {var_name}++) "
                    );
                    self.emit_block(body)?;
                    self.out.push('\n');
                } else if let Some(elem_c) = self.slice_elem_c_of_expr(iter) {
                    let iter_s = self.emit_expr_str(iter)?;
                    self.flush_pre_stmts();
                    let s_var = self.next_tmp("slice");
                    let idx_var = self.next_tmp("i");
                    self.write_indent();
                    let slice_info = self.slice_types.get(&elem_c).cloned().unwrap();
                    let _ = writeln!(self.out, "{} {s_var} = {iter_s};", slice_info.c_name);
                    self.write_indent();
                    let _ = write!(
                        self.out,
                        "for (size_t {idx_var} = 0; {idx_var} < {s_var}.len; {idx_var}++) {{ {elem_c} {var_name} = {s_var}.ptr[{idx_var}]; "
                    );
                    self.indent += 1;
                    self.defer_stack.push(Vec::new());
                    for stmt in &body.stmts {
                        self.emit_stmt(stmt)?;
                    }
                    self.emit_defers_for_current_scope()?;
                    self.defer_stack.pop();
                    self.indent -= 1;
                    self.write_indent();
                    self.out.push_str("}\n");
                } else {
                    return Err("Stage 1 `for` codegen supports integer ranges `a..b` / `a..=b` and `Slice<T>`".into());
                }
            }
            Stmt::While { cond, body, .. } => {
                let c = self.emit_expr_str(cond)?;
                self.flush_pre_stmts();
                self.write_indent();
                let _ = write!(self.out, "while ({c}) ");
                self.emit_block(body)?;
                self.out.push('\n');
            }
            Stmt::Loop { body, .. } => {
                self.write_indent();
                self.out.push_str("while (1) ");
                self.emit_block(body)?;
                self.out.push('\n');
            }
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                self.emit_match_stmt(scrutinee, arms, None)?;
            }
            Stmt::Region {
                name, init, body, ..
            } => {
                let cap_expr = Self::extract_arena_cap(init);
                let cap_str = self.emit_expr_str(cap_expr)?;
                self.flush_pre_stmts();
                self.write_indent();
                self.out.push_str("{\n");
                self.indent += 1;
                self.write_indent();
                let _ = writeln!(self.out, "ZevArena {name} = zev_arena_new((size_t)({cap_str}));");
                self.active_regions.insert(name.clone());
                self.defer_stack.push(vec![format!("zev_arena_free(&{name})")]);
                for stmt in &body.stmts {
                    self.emit_stmt(stmt)?;
                }
                self.emit_defers_for_current_scope()?;
                self.defer_stack.pop();
                self.active_regions.remove(name);
                self.indent -= 1;
                self.write_indent();
                self.out.push_str("}\n");
            }
            Stmt::Unsafe { body, .. } => {
                self.write_indent();
                self.emit_block(body)?;
                self.out.push('\n');
            }
            Stmt::Expr(expr, _) => {
                if self.try_emit_task_scope_or_spawn(expr)? {
                    return Ok(());
                }
                let s = self.emit_expr_str(expr)?;
                self.flush_pre_stmts();
                self.write_indent();
                let _ = writeln!(self.out, "{s};");
            }
        }
        Ok(())
    }

    pub(super) fn emit_return_value(&mut self, val: Option<&Expr>) -> Result<Option<String>, String> {
        let Some(TypeExpr::ErrorUnion { ok, err }) = self.current_fn_ret.clone() else {
            return match val {
                Some(e) => Ok(Some(self.emit_expr_str(e)?)),
                None => Ok(None),
            };
        };

        let res_c = self.c_type(&TypeExpr::ErrorUnion {
            ok: ok.clone(),
            err: err.clone(),
        });

        let Some(expr) = val else {
            return Ok(Some(format!("({res_c}){{ .is_ok = true }}")));
        };

        // Explicit `ok(v)` or `err(e)`
        if let Expr::Call { callee, args, .. } = expr {
            if let Expr::Ident(name) = callee.as_ref() {
                if name == "ok" {
                    if let Some(a) = args.first() {
                        let v = self.emit_expr_str(&a.value)?;
                        return Ok(Some(format!(
                            "({res_c}){{ .is_ok = true, .data.ok = {v} }}"
                        )));
                    }
                    return Ok(Some(format!("({res_c}){{ .is_ok = true }}")));
                }
                if name == "err" {
                    if let Some(a) = args.first() {
                        let v = self.emit_expr_str(&a.value)?;
                        return Ok(Some(format!(
                            "({res_c}){{ .is_ok = false, .data.err = {v} }}"
                        )));
                    }
                }
            }
        }

        // Heuristic: if expr produces the error type `err`, wrap as error; otherwise wrap as ok
        if self.expr_is_of_type(expr, &err) {
            let v = self.emit_expr_str(expr)?;
            Ok(Some(format!(
                "({res_c}){{ .is_ok = false, .data.err = {v} }}"
            )))
        } else if matches!(*ok, TypeExpr::Unit) {
            let _ = self.emit_expr_str(expr)?;
            Ok(Some(format!("({res_c}){{ .is_ok = true }}")))
        } else {
            let v = self.emit_expr_str(expr)?;
            Ok(Some(format!(
                "({res_c}){{ .is_ok = true, .data.ok = {v} }}"
            )))
        }
    }

    pub(super) fn expr_is_of_type(&self, expr: &Expr, target: &TypeExpr) -> bool {
        if let TypeExpr::Named { name: target_name, .. } = target {
            match expr {
                Expr::Field { obj, .. } => {
                    if let Expr::Ident(enum_name) = obj.as_ref() {
                        return enum_name == target_name;
                    }
                }
                Expr::Call { callee, .. } => {
                    if let Expr::Field { obj, .. } = callee.as_ref() {
                        if let Expr::Ident(enum_name) = obj.as_ref() {
                            return enum_name == target_name;
                        }
                    }
                }
                Expr::Ident(vname) => {
                    if let Some(TypeExpr::Named { name, .. }) = self.var_types.get(vname) {
                        return name == target_name;
                    }
                }
                _ => {}
            }
        }
        false
    }

    pub(super) fn emit_match_stmt(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        assign_to: Option<&str>,
    ) -> Result<(), String> {
        let scr_ty = self.infer_type_expr(scrutinee);
        let scr_c_ty = scr_ty
            .as_ref()
            .map(|t| self.c_type(t))
            .unwrap_or_else(|| self.infer_c_type(scrutinee));
        let scr_str = self.emit_expr_str(scrutinee)?;
        self.flush_pre_stmts();

        let scr_var = self.next_tmp("match");
        self.write_indent();
        let _ = writeln!(self.out, "{scr_c_ty} {scr_var} = {scr_str};");

        let mut first = true;
        for arm in arms {
            let mut cond = String::new();
            let mut bindings: Vec<String> = Vec::new();

            match &arm.pattern {
                Pattern::Wildcard => {
                    cond.push_str("1");
                }
                Pattern::Ident(name) => {
                    if let Some(TypeExpr::ErrorUnion { ok, .. }) = &scr_ty {
                        if !matches!(**ok, TypeExpr::Unit) {
                            let ok_c = self.c_type(ok);
                            bindings.push(format!("{ok_c} {name} = {scr_var}.data.ok;"));
                        }
                    } else {
                        bindings.push(format!("{scr_c_ty} {name} = {scr_var};"));
                    }
                    cond.push_str("1");
                }
                Pattern::Variant { path, args } => {
                    if path.len() == 1 && path[0] == "ok" {
                        cond.push_str(&format!("{scr_var}.is_ok"));
                        if let Some(Pattern::Ident(vname)) = args.first() {
                            if let Some(TypeExpr::ErrorUnion { ok, .. }) = &scr_ty {
                                let ok_c = self.c_type(ok);
                                bindings.push(format!("{ok_c} {vname} = {scr_var}.data.ok;"));
                                self.var_types.insert(vname.clone(), (**ok).clone());
                            } else {
                                bindings.push(format!("int64_t {vname} = (int64_t){scr_var}.data.ok;"));
                            }
                        }
                    } else if path.len() == 1 && path[0] == "err" {
                        cond.push_str(&format!("!{scr_var}.is_ok"));
                        if let Some(Pattern::Ident(ename)) = args.first() {
                            if let Some(TypeExpr::ErrorUnion { err, .. }) = &scr_ty {
                                let err_c = self.c_type(err);
                                bindings.push(format!("{err_c} {ename} = {scr_var}.data.err;"));
                                self.var_types.insert(ename.clone(), (**err).clone());
                            }
                        }
                    } else if path.len() == 2 || path.len() == 1 {
                        let (ename_opt, vname) = if path.len() == 2 {
                            (Some(path[0].clone()), &path[1])
                        } else {
                            let en = match &scr_ty {
                                Some(TypeExpr::Named { name, .. }) => Some(name.clone()),
                                _ => None,
                            };
                            (en, &path[0])
                        };
                        if let Some(ename) = ename_opt {
                            if let Some(einfo) = self.enums.get(&ename).cloned() {
                                if let Some(vinfo) = einfo.variants.get(vname) {
                                    if !einfo.has_payload {
                                        cond.push_str(&format!("{scr_var} == {ename}_{vname}"));
                                    } else {
                                        cond.push_str(&format!("{scr_var}.tag == {}", vinfo.tag));
                                        for (idx, pat) in args.iter().enumerate() {
                                            if let Pattern::Ident(bname) = pat {
                                                if let Some((Some(fname), f_c_ty)) = vinfo.payload.get(idx) {
                                                    bindings.push(format!(
                                                        "{f_c_ty} {bname} = {scr_var}.data.{vname}.{fname};"
                                                    ));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Pattern::Tuple(pats) => {
                    let elem_tys: Vec<TypeExpr> = match &scr_ty {
                        Some(TypeExpr::Tuple(ts)) => ts.clone(),
                        _ => Vec::new(),
                    };
                    for (idx, p) in pats.iter().enumerate() {
                        if let Pattern::Ident(bname) = p {
                            let ety = elem_tys.get(idx).cloned().unwrap_or(TypeExpr::Named {
                                name: "i64".to_string(),
                                args: Vec::new(),
                            });
                            let ec = self.c_type(&ety);
                            self.var_types.insert(bname.clone(), ety);
                            bindings.push(format!("{ec} {bname} = {scr_var}.f{idx};"));
                        }
                    }
                    cond.push_str("1");
                }
            }

            if cond.is_empty() {
                cond.push('0');
            }

            self.write_indent();
            if first {
                let _ = writeln!(self.out, "if ({cond}) {{");
                first = false;
            } else if cond == "1" {
                let _ = writeln!(self.out, "else {{");
            } else {
                let _ = writeln!(self.out, "else if ({cond}) {{");
            }

            self.indent += 1;
            for b in bindings {
                self.write_indent();
                self.out.push_str(&b);
                self.out.push('\n');
            }
            match &arm.body {
                MatchBody::Block(blk) => {
                    for s in &blk.stmts {
                        self.emit_stmt(s)?;
                    }
                }
                MatchBody::Expr(e) => {
                    let es = self.emit_expr_str(e)?;
                    self.flush_pre_stmts();
                    self.write_indent();
                    if let Some(dst) = assign_to {
                        let _ = writeln!(self.out, "{dst} = {es};");
                    } else {
                        let _ = writeln!(self.out, "{es};");
                    }
                }
            }
            self.indent -= 1;
            self.write_indent();
            self.out.push_str("}\n");
        }

        Ok(())
    }

    pub(super) fn emit_if_with_cond(
        &mut self,
        cond_str: &str,
        then_block: &Block,
        else_branch: Option<&Stmt>,
    ) -> Result<(), String> {
        let _ = write!(self.out, "if ({cond_str}) ");
        self.emit_block(then_block)?;
        if let Some(Stmt::If {
            cond: e_cond,
            then_block: e_then,
            else_branch: e_else,
            ..
        }) = else_branch
        {
            if matches!(e_cond, Expr::Bool(true)) && e_else.is_none() {
                self.out.push_str(" else ");
                self.emit_block(e_then)?;
            } else {
                let ec = self.emit_expr_str(e_cond)?;
                self.out.push_str(" else ");
                self.emit_if_with_cond(&ec, e_then, e_else.as_deref())?;
            }
        }
        Ok(())
    }


    pub(super) fn try_emit_task_scope_or_spawn(&mut self, expr: &Expr) -> Result<bool, String> {
        let inner = match expr {
            Expr::Try(e) => e.as_ref(),
            other => other,
        };
        let Expr::Call { callee, args, .. } = inner else {
            return Ok(false);
        };
        let Expr::Field { obj, name } = callee.as_ref() else {
            return Ok(false);
        };
        let Expr::Ident(obj_name) = obj.as_ref() else {
            return Ok(false);
        };

        // 1. task.scope(|s| { ... })
        if obj_name == "task" && name == "scope" {
            if let Some(arg0) = args.first() {
                if let Expr::Closure { params, body, .. } = &arg0.value {
                    let scope_param = params
                        .first()
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| "_s".to_string());
                    let scope_var = self.next_tmp("scope");
                    let prev_scope = self.task_scope_var.replace(scope_var.clone());

                    self.write_indent();
                    self.out.push_str("{\n");
                    self.indent += 1;
                    self.write_indent();
                    let _ = writeln!(self.out, "ZevTaskScope {scope_var} = {{ .count = 0 }};");
                    self.defer_stack.push(Vec::new());
                    self.var_types.insert(
                        scope_param,
                        TypeExpr::Named {
                            name: "TaskScope".to_string(),
                            args: Vec::new(),
                        },
                    );
                    for s in &body.stmts {
                        self.emit_stmt(s)?;
                    }
                    self.emit_defers_for_current_scope()?;
                    self.defer_stack.pop();
                    let join_idx = self.next_tmp("join");
                    self.write_indent();
                    let _ = writeln!(
                        self.out,
                        "for (size_t {join_idx} = 0; {join_idx} < {scope_var}.count; {join_idx}++) {{ pthread_join({scope_var}.threads[{join_idx}], NULL); }}"
                    );
                    self.indent -= 1;
                    self.write_indent();
                    self.out.push_str("}\n");

                    self.task_scope_var = prev_scope;
                    return Ok(true);
                }
            }
        }

        // 2. s.spawn(|| { ... })
        if name == "spawn" {
            if let Some(scope_var) = self.task_scope_var.clone() {
                if let Some(arg0) = args.first() {
                    if let Expr::Closure { body, .. } = &arg0.value {
                        let mut free_vars = Vec::new();
                        let mut seen = HashSet::new();
                        self.collect_idents_in_block(body, &mut seen, &mut free_vars);

                        let task_id = self.task_fns.len();
                        let env_struct = format!("__ZevTaskEnv_{task_id}");
                        let task_fn = format!("__zev_task_fn_{task_id}");

                        let mut tfn = String::new();
                        let _ = writeln!(tfn, "typedef struct {{");
                        for v in &free_vars {
                            let ty = self
                                .var_types
                                .get(v)
                                .map(|t| self.c_type(t))
                                .unwrap_or_else(|| "int64_t".to_string());
                            let _ = writeln!(tfn, "    {ty} {v};");
                        }
                        if free_vars.is_empty() {
                            let _ = writeln!(tfn, "    int _dummy;");
                        }
                        let _ = writeln!(tfn, "}} {env_struct};");
                        let _ = writeln!(tfn, "static void* {task_fn}(void* __arg) {{");
                        let _ = writeln!(tfn, "    {env_struct}* __env = ({env_struct}*)__arg;");
                        for v in &free_vars {
                            let ty = self
                                .var_types
                                .get(v)
                                .map(|t| self.c_type(t))
                                .unwrap_or_else(|| "int64_t".to_string());
                            let _ = writeln!(tfn, "    {ty} {v} = __env->{v};");
                        }
                        let _ = writeln!(tfn, "    free(__env);");

                        let saved_out = std::mem::take(&mut self.out);
                        let saved_indent = self.indent;
                        self.indent = 1;
                        self.defer_stack.push(Vec::new());
                        for s in &body.stmts {
                            self.emit_stmt(s)?;
                        }
                        self.emit_defers_for_current_scope()?;
                        self.defer_stack.pop();
                        let body_code = std::mem::replace(&mut self.out, saved_out);
                        self.indent = saved_indent;

                        tfn.push_str(&body_code);
                        let _ = writeln!(tfn, "    return NULL;");
                        let _ = writeln!(tfn, "}}");
                        self.task_fns.push(tfn);

                        let env_var = self.next_tmp("env");
                        self.write_indent();
                        let _ = writeln!(
                            self.out,
                            "{env_struct}* {env_var} = ({env_struct}*)malloc(sizeof({env_struct}));"
                        );
                        for v in &free_vars {
                            self.write_indent();
                            let _ = writeln!(self.out, "{env_var}->{v} = {v};");
                        }
                        self.write_indent();
                        let _ = writeln!(
                            self.out,
                            "pthread_create(&{scope_var}.threads[{scope_var}.count++], NULL, {task_fn}, {env_var});"
                        );
                        return Ok(true);
                    }
                }
            }
        }

        Ok(false)
    }

    pub(super) fn collect_idents_in_block(
        &self,
        block: &Block,
        seen: &mut HashSet<String>,
        out: &mut Vec<String>,
    ) {
        for s in &block.stmts {
            match s {
                Stmt::Binding { value, .. } | Stmt::Defer(value, _) | Stmt::Expr(value, _) => {
                    self.collect_idents_in_expr(value, seen, out);
                }
                Stmt::Assign { target, value, .. } => {
                    self.collect_idents_in_expr(target, seen, out);
                    self.collect_idents_in_expr(value, seen, out);
                }
                Stmt::Return(Some(e), _) => self.collect_idents_in_expr(e, seen, out),
                Stmt::If {
                    cond,
                    then_block,
                    else_branch,
                    ..
                } => {
                    self.collect_idents_in_expr(cond, seen, out);
                    self.collect_idents_in_block(then_block, seen, out);
                    if let Some(eb) = else_branch {
                        if let Stmt::If { then_block: b, .. } = eb.as_ref() {
                            self.collect_idents_in_block(b, seen, out);
                        }
                    }
                }
                Stmt::For { iter, body, .. } => {
                    self.collect_idents_in_expr(iter, seen, out);
                    self.collect_idents_in_block(body, seen, out);
                }
                Stmt::While { cond, body, .. } => {
                    self.collect_idents_in_expr(cond, seen, out);
                    self.collect_idents_in_block(body, seen, out);
                }
                Stmt::Loop { body, .. } | Stmt::Unsafe { body, .. } => {
                    self.collect_idents_in_block(body, seen, out);
                }
                _ => {}
            }
        }
    }

    pub(super) fn collect_idents_in_expr(
        &self,
        expr: &Expr,
        seen: &mut HashSet<String>,
        out: &mut Vec<String>,
    ) {
        match expr {
            Expr::Ident(n) => {
                if self.var_types.contains_key(n) && seen.insert(n.clone()) {
                    out.push(n.clone());
                }
            }
            Expr::Unary { expr, .. } | Expr::Try(expr) | Expr::Cast { expr, .. } => {
                self.collect_idents_in_expr(expr, seen, out);
            }
            Expr::Binary { left, right, .. } => {
                self.collect_idents_in_expr(left, seen, out);
                self.collect_idents_in_expr(right, seen, out);
            }
            Expr::Field { obj, .. } => self.collect_idents_in_expr(obj, seen, out),
            Expr::Index { obj, index } => {
                self.collect_idents_in_expr(obj, seen, out);
                self.collect_idents_in_expr(index, seen, out);
            }
            Expr::Call { callee, args, .. } => {
                self.collect_idents_in_expr(callee, seen, out);
                for a in args {
                    self.collect_idents_in_expr(&a.value, seen, out);
                }
            }
            _ => {}
        }
    }

}
