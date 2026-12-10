use std::fmt::Write;

use zev_syntax::ast::*;

use super::{split_llvm_tuple_types, LlvmEmitter};

impl LlvmEmitter {
    pub(super) fn emit_ensures_checks(&mut self, ret_val: &str, ret_ty: &str) -> Result<(), String> {
        if self.current_ensures.is_empty() {
            return Ok(());
        }
        let rslot = self.next_tmp();
        let _ = writeln!(self.out, "  {rslot} = alloca {ret_ty}");
        let _ = writeln!(self.out, "  store {ret_ty} {ret_val}, ptr {rslot}");
        let prev_res = self.vars.insert("result".to_string(), (rslot, ret_ty.to_string()));
        let ensures = self.current_ensures.clone();
        for cond in &ensures {
            self.uses_rt = true;
            let (cr, ct) = self.emit_expr(cond)?;
            let cb = self.coerce(&cr, &ct, "i1");
            let ok_lbl = self.next_lbl("ens_ok");
            let fail_lbl = self.next_lbl("ens_fail");
            let _ = writeln!(self.out, "  br i1 {cb}, label %{ok_lbl}, label %{fail_lbl}");
            self.emit_lbl(&fail_lbl);
            let (gmsg, _) = self.add_global_str("ensures");
            let _ = writeln!(self.out, "  call void @zev_contract_fail(ptr {gmsg})");
            self.out.push_str("  unreachable\n");
            self.emit_lbl(&ok_lbl);
        }
        if let Some(p) = prev_res {
            self.vars.insert("result".to_string(), p);
        } else {
            self.vars.remove("result");
        }
        Ok(())
    }

    pub(super) fn emit_checked_int_op(
        &mut self,
        op: &str,
        ty: &str,
        lhs: &str,
        rhs: &str,
        is_unsigned: bool,
    ) -> Result<String, String> {
        let res = self.next_tmp();
        if matches!(op, "+" | "-" | "*") && matches!(ty, "i8" | "i16" | "i32" | "i64") {
            let prefix = if is_unsigned { "u" } else { "s" };
            let kind = match op {
                "+" => "add",
                "-" => "sub",
                "*" => "mul",
                _ => unreachable!(),
            };
            if !self.overflow_checks {
                let _ = writeln!(self.out, "  {res} = {kind} {ty} {lhs}, {rhs}");
                return Ok(res);
            }
            let intr = format!("{prefix}{kind}");
            self.overflow_intrinsics
                .insert((intr.clone(), ty.to_string()));
            let pair = self.next_tmp();
            let _ = writeln!(
                self.out,
                "  {pair} = call {{ {ty}, i1 }} @llvm.{intr}.with.overflow.{ty}({ty} {lhs}, {ty} {rhs})"
            );
            let ov = self.next_tmp();
            let _ = writeln!(self.out, "  {ov} = extractvalue {{ {ty}, i1 }} {pair}, 1");
            self.emit_trap_if(&ov, true, "ov");
            let _ = writeln!(self.out, "  {res} = extractvalue {{ {ty}, i1 }} {pair}, 0");
            return Ok(res);
        }
        if op == "/" || op == "%" {
            let is_zero = self.next_tmp();
            let _ = writeln!(self.out, "  {is_zero} = icmp eq {ty} {rhs}, 0");
            self.emit_trap_if(&is_zero, true, "div0");
            if !is_unsigned
                && let Some(min_lit) = match ty {
                    "i8" => Some("-128"),
                    "i16" => Some("-32768"),
                    "i32" => Some("-2147483648"),
                    "i64" => Some("-9223372036854775808"),
                    _ => None,
                } {
                    let is_min = self.next_tmp();
                    let _ = writeln!(self.out, "  {is_min} = icmp eq {ty} {lhs}, {min_lit}");
                    let is_neg1 = self.next_tmp();
                    let _ = writeln!(self.out, "  {is_neg1} = icmp eq {ty} {rhs}, -1");
                    let both = self.next_tmp();
                    let _ = writeln!(self.out, "  {both} = and i1 {is_min}, {is_neg1}");
                    self.emit_trap_if(&both, true, "ov");
                }
            let llvm_op = match (op, is_unsigned) {
                ("/", true) => "udiv",
                ("/", false) => "sdiv",
                ("%", true) => "urem",
                ("%", false) => "srem",
                _ => unreachable!(),
            };
            let _ = writeln!(self.out, "  {res} = {llvm_op} {ty} {lhs}, {rhs}");
            return Ok(res);
        }
        let llvm_op = match op {
            "+" => "add",
            "-" => "sub",
            "*" => "mul",
            _ => return Err(format!("unsupported op `{op}` in LLVM IR")),
        };
        let _ = writeln!(self.out, "  {res} = {llvm_op} {ty} {lhs}, {rhs}");
        Ok(res)
    }

    pub(super) fn emit_block(&mut self, block: &Block, ret_ty: &str) -> Result<bool, String> {
        let saved_vars = self.vars.clone();
        let saved_unsigned = self.unsigned_vars.clone();
        let saved_mut = self.mut_vars.clone();
        let saved_mut_tys = self.mut_var_types.clone();
        let saved_slice_elems = self.var_slice_elems.clone();
        let saved_drop_flags = self.drop_flags.clone();
        self.defer_stack.push(Vec::new());
        self.region_frees.push(Vec::new());
        self.drop_vars.push(Vec::new());
        let mut terminated = false;
        for s in &block.stmts {
            if self.emit_stmt(s, ret_ty)? {
                terminated = true;
                break;
            }
        }
        let defers = self.defer_stack.pop().unwrap_or_default();
        let rfrees = self.region_frees.pop().unwrap_or_default();
        let drops = self.drop_vars.pop().unwrap_or_default();
        if !terminated {
            for d in defers.iter().rev() {
                let _ = self.emit_stmt(d, ret_ty)?;
            }
            for (_vname, vptr, dfn, df_ptr) in drops.iter().rev() {
                self.emit_drop_if_alive(vptr, dfn, df_ptr);
            }
            for buf in rfrees.iter().rev() {
                let _ = writeln!(self.out, "  call void @free(ptr {buf})");
            }
        }
        // Restore lexical variable bindings; keep outer drop_flags updates unless shadowed.
        let current_vars = std::mem::replace(&mut self.vars, saved_vars);
        let current_drop_flags = std::mem::replace(&mut self.drop_flags, saved_drop_flags);
        for (k, old_binding) in &self.vars {
            if current_vars.get(k) == Some(old_binding)
                && let Some(df) = current_drop_flags.get(k) {
                    self.drop_flags.insert(k.clone(), df.clone());
                }
        }
        self.unsigned_vars = saved_unsigned;
        self.mut_vars = saved_mut;
        self.mut_var_types = saved_mut_tys;
        self.var_slice_elems = saved_slice_elems;
        Ok(terminated)
    }

    pub(super) fn emit_unwind_to_depth(
        &mut self,
        target_depth: usize,
        ret_ty: &str,
    ) -> Result<(), String> {
        let len = self.defer_stack.len();
        for idx in (target_depth..len).rev() {
            let scope = self.defer_stack[idx].clone();
            let drops = self.drop_vars.get(idx).cloned().unwrap_or_default();
            let rfrees = self.region_frees.get(idx).cloned().unwrap_or_default();
            for d in scope.iter().rev() {
                let _ = self.emit_stmt(d, ret_ty)?;
            }
            for (_vname, vptr, dfn, df_ptr) in drops.iter().rev() {
                self.emit_drop_if_alive(vptr, dfn, df_ptr);
            }
            for buf in rfrees.iter().rev() {
                let _ = writeln!(self.out, "  call void @free(ptr {buf})");
            }
        }
        Ok(())
    }

    pub(super) fn emit_all_defers(&mut self, ret_ty: &str) -> Result<(), String> {
        self.emit_unwind_to_depth(0, ret_ty)
    }

    pub(super) fn mark_var_moved(&mut self, name: &str) {
        if let Some(df) = self.drop_flags.get(name).cloned() {
            let _ = writeln!(self.out, "  store i1 0, ptr {df}");
        }
        self.moved_vars.insert(name.to_string());
    }

    pub(super) fn mark_expr_moved(&mut self, expr: &Expr) {
        match expr {
            Expr::Try(inner) => self.mark_expr_moved(inner),
            Expr::Ident(name) => self.mark_var_moved(name),
            Expr::StructLit { fields, .. } => {
                for (_, val) in fields {
                    self.mark_expr_moved(val);
                }
            }
            Expr::Tuple(elems) | Expr::Array(elems) => {
                for e in elems {
                    self.mark_expr_moved(e);
                }
            }
            Expr::Call { callee, args, .. } => {
                let is_wrapping_ctor = matches!(
                    callee.as_ref(),
                    Expr::Ident(n) if n == "ok" || n == "err" || n == "Some" || n.chars().next().is_some_and(|c| c.is_uppercase())
                );
                for a in args {
                    if is_wrapping_ctor || a.intent == Intent::Move {
                        self.mark_expr_moved(&a.value);
                    }
                }
            }
            _ => {}
        }
    }

    fn struct_needs_drop_inner(&self, sname: &str, visited: &mut std::collections::HashSet<String>) -> bool {
        if !visited.insert(sname.to_string()) {
            return false;
        }
        if self
            .impl_methods
            .contains_key(&(sname.to_string(), "drop".to_string()))
        {
            return true;
        }
        if let Some(fields) = self.structs.get(sname) {
            for (_, fty) in fields {
                if let Some(fsname) = fty.strip_prefix("%struct.")
                    && self.struct_needs_drop_inner(fsname, visited) {
                        return true;
                    }
            }
        }
        false
    }

    pub(super) fn struct_needs_drop(&self, sname: &str) -> bool {
        let mut visited = std::collections::HashSet::new();
        self.struct_needs_drop_inner(sname, &mut visited)
    }

    fn emit_drop_value(&mut self, vptr: &str, sname: &str) {
        if sname == "__zev_closure_env" {
            let pair = self.next_tmp();
            let _ = writeln!(self.out, "  {pair} = load {{ ptr, ptr }}, ptr {vptr}");
            let env = self.next_tmp();
            let _ = writeln!(self.out, "  {env} = extractvalue {{ ptr, ptr }} {pair}, 1");
            let _ = writeln!(self.out, "  call void @free(ptr {env})");
            return;
        }
        if let Some(dinfo) = self
            .impl_methods
            .get(&(sname.to_string(), "drop".to_string()))
            .cloned()
        {
            let _ = writeln!(self.out, "  call void @{}(ptr {vptr})", dinfo.ir_name);
        }
        if let Some(fields) = self.structs.get(sname).cloned() {
            for (idx, (_, fty)) in fields.iter().enumerate() {
                if let Some(fsname) = fty.strip_prefix("%struct.")
                    && self.struct_needs_drop(fsname) {
                        let gep = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {gep} = getelementptr inbounds %struct.{sname}, ptr {vptr}, i32 0, i32 {idx}"
                        );
                        self.emit_drop_value(&gep, fsname);
                    }
            }
        }
    }

    pub(super) fn register_drop_var(&mut self, name: &str, ptr: &str, target_ty: &str) {
        if let Some(sname) = target_ty.strip_prefix("%struct.")
            && self.struct_needs_drop(sname) {
                let df = self.next_tmp();
                let _ = writeln!(self.out, "  {df} = alloca i1");
                let _ = writeln!(self.out, "  store i1 1, ptr {df}");
                self.drop_flags.insert(name.to_string(), df.clone());
                if let Some(top_d) = self.drop_vars.last_mut() {
                    top_d.push((name.to_string(), ptr.to_string(), sname.to_string(), df));
                }
            }
    }

    pub(super) fn emit_drop_if_alive(&mut self, vptr: &str, sname: &str, df_ptr: &str) {
        let alive = self.next_tmp();
        let drop_lbl = self.next_lbl("drop_ok");
        let skip_lbl = self.next_lbl("drop_skip");
        let _ = writeln!(self.out, "  {alive} = load i1, ptr {df_ptr}");
        let _ = writeln!(self.out, "  br i1 {alive}, label %{drop_lbl}, label %{skip_lbl}");
        self.emit_lbl(&drop_lbl);
        self.emit_drop_value(vptr, sname);
        let _ = writeln!(self.out, "  br label %{skip_lbl}");
        self.emit_lbl(&skip_lbl);
    }

    fn bind_tuple_pattern(&mut self, pattern: &Pattern, val_reg: &str, val_ty: &str) {
        match pattern {
            Pattern::Wildcard => {}
            Pattern::Ident(name) => {
                let ptr = self.next_tmp();
                let _ = writeln!(self.out, "  {ptr} = alloca {val_ty}");
                let _ = writeln!(self.out, "  store {val_ty} {val_reg}, ptr {ptr}");
                self.vars.insert(name.clone(), (ptr.clone(), val_ty.to_string()));
                self.register_drop_var(name, &ptr, val_ty);
                if val_ty == "{ ptr, i64 }" {
                    self.var_slice_elems.insert(name.clone(), "i8".to_string());
                }
            }
            Pattern::Tuple(pats) => {
                let elem_tys = split_llvm_tuple_types(val_ty);
                for (idx, p) in pats.iter().enumerate() {
                    let sub_ty = elem_tys.get(idx).cloned().unwrap_or_else(|| "i64".to_string());
                    let ext = self.next_tmp();
                    let _ = writeln!(self.out, "  {ext} = extractvalue {val_ty} {val_reg}, {idx}");
                    self.bind_tuple_pattern(p, &ext, &sub_ty);
                }
            }
            Pattern::Variant { .. } => {}
        }
    }

    pub(super) fn emit_stmt(&mut self, stmt: &Stmt, ret_ty: &str) -> Result<bool, String> {
        match stmt {
            Stmt::Binding {
                pattern, ty, value, ..
            } => {
                let (val_reg, val_ty) = self.emit_expr(value)?;
                let target_ty = ty.as_ref().map(|t| self.llvm_ty(t)).unwrap_or(val_ty.clone());
                let coerced = self.coerce(&val_reg, &val_ty, &target_ty);
                let name = match pattern {
                    Pattern::Ident(n) => n.clone(),
                    Pattern::Wildcard => return Ok(false),
                    Pattern::Tuple(_) => {
                        self.bind_tuple_pattern(pattern, &coerced, &target_ty);
                        self.mark_expr_moved(value);
                        return Ok(false);
                    }
                    Pattern::Variant { .. } => {
                        return Err("LLVM IR emitter does not support variant bindings".into());
                    }
                };
                let ptr = self.next_tmp();
                let _ = writeln!(self.out, "  {ptr} = alloca {target_ty}");
                let _ = writeln!(self.out, "  store {target_ty} {coerced}, ptr {ptr}");
                self.vars.insert(name.clone(), (ptr.clone(), target_ty.clone()));
                self.mark_expr_moved(value);
                if let Some(sname) = target_ty.strip_prefix("%struct.")
                    && self.struct_needs_drop(sname) {
                        let df = self.next_tmp();
                        let _ = writeln!(self.out, "  {df} = alloca i1");
                        let _ = writeln!(self.out, "  store i1 1, ptr {df}");
                        self.drop_flags.insert(name.clone(), df.clone());
                        if let Some(top_d) = self.drop_vars.last_mut() {
                            top_d.push((name.clone(), ptr.clone(), sname.to_string(), df));
                        }
                    } else if target_ty == "{ ptr, ptr }"
                    && (matches!(value, Expr::Closure { .. })
                        || matches!(ty.as_ref(), Some(TypeExpr::Fn { .. }))
                        || matches!(value, Expr::Ident(v) if self.fn_var_sigs.contains_key(v)))
                {
                    let df = self.next_tmp();
                    let _ = writeln!(self.out, "  {df} = alloca i1");
                    let _ = writeln!(self.out, "  store i1 1, ptr {df}");
                    self.drop_flags.insert(name.clone(), df.clone());
                    if let Some(top_d) = self.drop_vars.last_mut() {
                        top_d.push((name.clone(), ptr, "__zev_closure_env".to_string(), df));
                    }
                }
                if let Some(TypeExpr::RawPtr { inner, .. }) = ty.as_ref() {
                    self.var_ptr_elems.insert(name.clone(), self.llvm_ty(inner));
                } else if let Expr::Cast { ty: cty, .. } = value
                    && let TypeExpr::RawPtr { inner, .. } = cty {
                        self.var_ptr_elems.insert(name.clone(), self.llvm_ty(inner));
                    }
                if let Some(te) = ty.clone().or_else(|| match value {
                    Expr::Call { callee, .. } => {
                        if let Expr::Ident(fname) = callee.as_ref() {
                            self.fn_ret_type_exprs.get(fname).cloned()
                        } else if let Expr::Field { obj, name: mname } = callee.as_ref() {
                            if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
                                if gname == "Channel" && mname == "new" {
                                    Some(TypeExpr::Named {
                                        name: "Channel".to_string(),
                                        args: gargs.clone(),
                                    })
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                    Expr::Closure { params, ret, .. } => Some(TypeExpr::Fn {
                        params: params
                            .iter()
                            .map(|p| {
                                p.ty.clone().unwrap_or(TypeExpr::Named {
                                    name: "i64".to_string(),
                                    args: Vec::new(),
                                })
                            })
                            .collect(),
                        ret: Box::new(ret.clone().unwrap_or(TypeExpr::Named {
                            name: "i32".to_string(),
                            args: Vec::new(),
                        })),
                    }),
                    _ => None,
                }) {
                    if let TypeExpr::Fn { params: fp, ret: fr } = &te {
                        let ptys: Vec<String> = fp.iter().map(|t| self.llvm_ty(t)).collect();
                        let rty = self.llvm_ty(fr);
                        self.fn_var_sigs.insert(name.clone(), (ptys, rty));
                    }
                    self.var_type_exprs.insert(name.clone(), te);
                }
                if let Some(elem) = ty
                    .as_ref()
                    .and_then(|t| self.slice_elem_llvm(t))
                    .or_else(|| self.infer_slice_elem_expr(value))
                {
                    self.var_slice_elems.insert(name.clone(), elem);
                }
                if ty.as_ref().is_some_and(Self::is_unsigned_ty)
                    || (ty.is_none() && self.expr_is_unsigned(value))
                {
                    self.unsigned_vars.insert(name.clone());
                }
                Ok(false)
            }
            Stmt::Region {
                name, init, body, ..
            } => {
                let sz_reg = if let Expr::Call { args, .. } = init {
                    if let Some(a) = args.first() {
                        let (sr, st) = self.emit_expr(&a.value)?;
                        self.coerce(&sr, &st, "i64")
                    } else {
                        "4096".to_string()
                    }
                } else {
                    "4096".to_string()
                };
                let buf = self.next_tmp();
                let _ = writeln!(self.out, "  {buf} = call ptr @malloc(i64 {sz_reg})");
                let is_null = self.next_tmp();
                let _ = writeln!(self.out, "  {is_null} = icmp eq ptr {buf}, null");
                self.emit_trap_if(&is_null, true, "region_oom");
                let off = self.next_tmp();
                let _ = writeln!(self.out, "  {off} = alloca i64");
                let _ = writeln!(self.out, "  store i64 0, ptr {off}");
                let prev_region = self.regions.insert(name.clone(), (buf.clone(), off, sz_reg));
                self.defer_stack.push(Vec::new());
                self.region_frees.push(vec![buf]);
                self.drop_vars.push(Vec::new());
                let term = self.emit_block(body, ret_ty)?;
                let _ = self.defer_stack.pop();
                let rfrees = self.region_frees.pop().unwrap_or_default();
                let _ = self.drop_vars.pop();
                if !term {
                    for rbuf in rfrees.iter().rev() {
                        let _ = writeln!(self.out, "  call void @free(ptr {rbuf})");
                    }
                }
                if let Some(prev) = prev_region {
                    self.regions.insert(name.clone(), prev);
                } else {
                    self.regions.remove(name);
                }
                Ok(term)
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                if let Expr::Index { obj, index } = target {
                    let (sr, st) = self.emit_expr(obj)?;
                    let (elem_ty, sptr) = if st == "ptr" {
                        (self.infer_ptr_elem(obj), sr.clone())
                    } else {
                        let et = self
                            .infer_slice_elem_expr(obj)
                            .unwrap_or_else(|| "i32".to_string());
                        let p = self.next_tmp();
                        let _ = writeln!(self.out, "  {p} = extractvalue {{ ptr, i64 }} {sr}, 0");
                        (et, p)
                    };
                    let (ir, it) = self.emit_expr(index)?;
                    let i64_reg = self.coerce(&ir, &it, "i64");
                    if st != "ptr" {
                        self.emit_slice_bounds_check(&sr, &i64_reg);
                    }
                    let gep = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {gep} = getelementptr inbounds {elem_ty}, ptr {sptr}, i64 {i64_reg}"
                    );
                    let (vr, vt) = self.emit_expr(value)?;
                    let coerced = self.coerce(&vr, &vt, &elem_ty);
                    let _ = writeln!(self.out, "  store {elem_ty} {coerced}, ptr {gep}");
                    return Ok(false);
                }
                if let Expr::Field { obj, name } = target {
                    let obj_ptr_and_ty = match obj.as_ref() {
                        Expr::SelfVal => self.vars.get("self").cloned().and_then(|(p, t)| {
                            if self.mut_vars.contains("self") {
                                let loaded = self.next_tmp();
                                let _ = writeln!(self.out, "  {loaded} = load {t}, ptr {p}");
                                self.current_impl_type
                                    .as_ref()
                                    .map(|sn| (loaded, format!("%struct.{sn}")))
                            } else {
                                Some((p, t))
                            }
                        }),
                        Expr::Ident(vname) => self.vars.get(vname).cloned().and_then(|(p, t)| {
                            if self.mut_vars.contains(vname) && t == "ptr" {
                                let loaded = self.next_tmp();
                                let _ = writeln!(self.out, "  {loaded} = load ptr, ptr {p}");
                                self.mut_var_types
                                    .get(vname)
                                    .cloned()
                                    .map(|it| (loaded, it))
                            } else {
                                Some((p, t))
                            }
                        }),
                        _ => None,
                    };
                    if let Some((ptr, vty)) = obj_ptr_and_ty
                        && let Some(sname) = vty.strip_prefix("%struct.")
                            && let Some(fdefs) = self.structs.get(sname).cloned()
                                && let Some((idx, (_, fty))) =
                                    fdefs.iter().enumerate().find(|(_, (n, _))| n == name)
                                {
                                    let gep = self.next_tmp();
                                    let _ = writeln!(
                                        self.out,
                                        "  {gep} = getelementptr inbounds {vty}, ptr {ptr}, i32 0, i32 {idx}"
                                    );
                                    let (vr, vt) = self.emit_expr(value)?;
                                    let rhs = self.coerce(&vr, &vt, fty);
                                    if op == "=" {
                                        let _ = writeln!(self.out, "  store {fty} {rhs}, ptr {gep}");
                                    } else {
                                        let cur = self.next_tmp();
                                        let _ = writeln!(self.out, "  {cur} = load {fty}, ptr {gep}");
                                        let base_op = op.trim_end_matches('=');
                                        let res = self.emit_checked_int_op(base_op, fty, &cur, &rhs, false)?;
                                        let _ = writeln!(self.out, "  store {fty} {res}, ptr {gep}");
                                    }
                                    return Ok(false);
                                }
                }
                let Expr::Ident(name) = target else {
                    return Err("LLVM IR emitter supports variable/index/field assignment only".into());
                };
                let (ptr_slot, mut var_ty) = self
                    .vars
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("unknown variable `{name}`"))?;
                let ptr = if self.mut_vars.contains(name) && var_ty == "ptr" {
                    if let Some(inner_ty) = self.mut_var_types.get(name).cloned() {
                        var_ty = inner_ty;
                        let deref_p = self.next_tmp();
                        let _ = writeln!(self.out, "  {deref_p} = load ptr, ptr {ptr_slot}");
                        deref_p
                    } else {
                        ptr_slot
                    }
                } else {
                    ptr_slot
                };
                let (rhs_reg, rhs_ty) = self.emit_expr(value)?;
                let rhs = self.coerce(&rhs_reg, &rhs_ty, &var_ty);
                if op == "=" {
                    self.mark_expr_moved(value);
                    if let Some(df_ptr) = self.drop_flags.get(name).cloned() {
                        if let Some(sname) = var_ty.strip_prefix("%struct.")
                            && self.struct_needs_drop(sname) {
                                self.emit_drop_if_alive(&ptr, sname, &df_ptr);
                            }
                        let _ = writeln!(self.out, "  store i1 1, ptr {df_ptr}");
                    }
                    let _ = writeln!(self.out, "  store {var_ty} {rhs}, ptr {ptr}");
                } else {
                    let cur = self.next_tmp();
                    let _ = writeln!(self.out, "  {cur} = load {var_ty}, ptr {ptr}");
                    let base_op = op.trim_end_matches('=');
                    let is_uns = self.unsigned_vars.contains(name);
                    let res = self.emit_checked_int_op(base_op, &var_ty, &cur, &rhs, is_uns)?;
                    let _ = writeln!(self.out, "  store {var_ty} {res}, ptr {ptr}");
                }
                Ok(false)
            }
            Stmt::Return(expr_opt, _) => {
                if let Some(e) = expr_opt {
                    self.mark_expr_moved(e);
                    let (r, t) = self.emit_expr(e)?;
                    let mut c = self.coerce(&r, &t, ret_ty);
                    if ret_ty.starts_with("{ i1, [") && t != ret_ty
                        && let Some(TypeExpr::ErrorUnion { ok, err }) = self.current_ret_type_expr.clone() {
                            let ok_llvm = self.llvm_ty(&ok);
                            let err_llvm = self.llvm_ty(&err);
                            let is_explicit_err = matches!(
                                e,
                                Expr::Call { callee, .. } if matches!(callee.as_ref(), Expr::Ident(n) if n == "err")
                            );
                            let is_explicit_ok = matches!(
                                e,
                                Expr::Call { callee, .. } if matches!(callee.as_ref(), Expr::Ident(n) if n == "ok")
                            );
                            let (tag_val, pay_ty) = if is_explicit_err {
                                ("1", err_llvm)
                            } else if is_explicit_ok {
                                ("0", ok_llvm)
                            } else if t == err_llvm && t != ok_llvm {
                                ("1", err_llvm)
                            } else {
                                ("0", ok_llvm)
                            };
                            let tmp = self.next_tmp();
                            let _ = writeln!(self.out, "  {tmp} = alloca {ret_ty}");
                            let _ = writeln!(self.out, "  store {ret_ty} zeroinitializer, ptr {tmp}");
                            let tp = self.next_tmp();
                            let _ = writeln!(self.out, "  {tp} = getelementptr inbounds {ret_ty}, ptr {tmp}, i32 0, i32 0");
                            let _ = writeln!(self.out, "  store i1 {tag_val}, ptr {tp}");
                            let pp = self.next_tmp();
                            let _ = writeln!(self.out, "  {pp} = getelementptr inbounds {ret_ty}, ptr {tmp}, i32 0, i32 1");
                            let cv = self.coerce(&r, &t, &pay_ty);
                            let _ = writeln!(self.out, "  store {pay_ty} {cv}, ptr {pp}");
                            let lv = self.next_tmp();
                            let _ = writeln!(self.out, "  {lv} = load {ret_ty}, ptr {tmp}");
                            c = lv;
                        }
                    self.emit_ensures_checks(&c, ret_ty)?;
                    self.emit_all_defers(ret_ty)?;
                    let _ = writeln!(self.out, "  ret {ret_ty} {c}");
                } else {
                    self.emit_all_defers(ret_ty)?;
                    if ret_ty == "void" {
                        self.out.push_str("  ret void\n");
                    } else {
                        let z = Self::zero_val_for(ret_ty);
                        let _ = writeln!(self.out, "  ret {ret_ty} {z}");
                    }
                }
                Ok(true)
            }
            Stmt::If {
                cond,
                then_block,
                else_branch,
                ..
            } => {
                let (cr, ct) = self.emit_expr(cond)?;
                let cbool = self.coerce(&cr, &ct, "i1");
                let then_lbl = self.next_lbl("then");
                let else_lbl = self.next_lbl("else");
                let merge_lbl = self.next_lbl("merge");
                let target_else = if else_branch.is_some() {
                    &else_lbl
                } else {
                    &merge_lbl
                };
                let _ = writeln!(
                    self.out,
                    "  br i1 {cbool}, label %{then_lbl}, label %{target_else}"
                );
                self.emit_lbl(&then_lbl);
                let then_term = self.emit_block(then_block, ret_ty)?;
                if !then_term {
                    let _ = writeln!(self.out, "  br label %{merge_lbl}");
                }
                let mut else_term = false;
                if let Some(eb) = else_branch {
                    self.emit_lbl(&else_lbl);
                    else_term = self.emit_stmt(eb, ret_ty)?;
                    if !else_term {
                        let _ = writeln!(self.out, "  br label %{merge_lbl}");
                    }
                }
                if then_term && else_term {
                    Ok(true)
                } else {
                    self.emit_lbl(&merge_lbl);
                    Ok(false)
                }
            }
            Stmt::While { cond, body, .. } => {
                let cond_lbl = self.next_lbl("wcond");
                let body_lbl = self.next_lbl("wbody");
                let end_lbl = self.next_lbl("wend");
                let _ = writeln!(self.out, "  br label %{cond_lbl}");
                self.emit_lbl(&cond_lbl);
                let (cr, ct) = self.emit_expr(cond)?;
                let cbool = self.coerce(&cr, &ct, "i1");
                let _ = writeln!(
                    self.out,
                    "  br i1 {cbool}, label %{body_lbl}, label %{end_lbl}"
                );
                self.emit_lbl(&body_lbl);
                let loop_depth = self.defer_stack.len();
                self.loop_stack.push((cond_lbl.clone(), end_lbl.clone(), loop_depth));
                let term = self.emit_block(body, ret_ty)?;
                self.loop_stack.pop();
                if !term {
                    let _ = writeln!(self.out, "  br label %{cond_lbl}");
                }
                self.emit_lbl(&end_lbl);
                Ok(false)
            }
            Stmt::Loop { body, .. } => {
                let body_lbl = self.next_lbl("loop_body");
                let end_lbl = self.next_lbl("loop_end");
                let _ = writeln!(self.out, "  br label %{body_lbl}");
                self.emit_lbl(&body_lbl);
                let loop_depth = self.defer_stack.len();
                self.loop_stack.push((body_lbl.clone(), end_lbl.clone(), loop_depth));
                let term = self.emit_block(body, ret_ty)?;
                self.loop_stack.pop();
                if !term {
                    let _ = writeln!(self.out, "  br label %{body_lbl}");
                }
                self.emit_lbl(&end_lbl);
                Ok(false)
            }
            Stmt::Break(_) => {
                if let Some((_, end_lbl, loop_depth)) = self.loop_stack.last().cloned() {
                    self.emit_unwind_to_depth(loop_depth, ret_ty)?;
                    let _ = writeln!(self.out, "  br label %{end_lbl}");
                }
                Ok(true)
            }
            Stmt::Continue(_) => {
                if let Some((cond_lbl, _, loop_depth)) = self.loop_stack.last().cloned() {
                    self.emit_unwind_to_depth(loop_depth, ret_ty)?;
                    let _ = writeln!(self.out, "  br label %{cond_lbl}");
                }
                Ok(true)
            }
            Stmt::Defer(inner, span) => {
                if let Some(top) = self.defer_stack.last_mut() {
                    top.push(Stmt::Expr(inner.clone(), *span));
                }
                Ok(false)
            }
            Stmt::Unsafe { body, .. } => self.emit_block(body, ret_ty),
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
                    let (sr, st) = self.emit_expr(start)?;
                    let (er, et) = self.emit_expr(end)?;
                    let idx_ty = if st == "i64" || et == "i64" { "i64" } else { "i32" };
                    let s_val = self.coerce(&sr, &st, idx_ty);
                    let e_val = self.coerce(&er, &et, idx_ty);
                    let iv_ptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {iv_ptr} = alloca {idx_ty}");
                    let _ = writeln!(self.out, "  store {idx_ty} {s_val}, ptr {iv_ptr}");
                    let saved_vars = self.vars.clone();
                    self.vars.insert(var_name.clone(), (iv_ptr.clone(), idx_ty.to_string()));

                    let cond_lbl = self.next_lbl("for_cond");
                    let body_lbl = self.next_lbl("for_body");
                    let step_lbl = self.next_lbl("for_step");
                    let inc_lbl = self.next_lbl("for_inc");
                    let end_lbl = self.next_lbl("for_end");
                    let _ = writeln!(self.out, "  br label %{cond_lbl}");
                    self.emit_lbl(&cond_lbl);
                    let cur = self.next_tmp();
                    let _ = writeln!(self.out, "  {cur} = load {idx_ty}, ptr {iv_ptr}");
                    let pred = if *inclusive { "sle" } else { "slt" };
                    let cmp = self.next_tmp();
                    let _ = writeln!(self.out, "  {cmp} = icmp {pred} {idx_ty} {cur}, {e_val}");
                    let _ = writeln!(
                        self.out,
                        "  br i1 {cmp}, label %{body_lbl}, label %{end_lbl}"
                    );
                    self.emit_lbl(&body_lbl);
                    let loop_depth = self.defer_stack.len();
                    self.loop_stack.push((step_lbl.clone(), end_lbl.clone(), loop_depth));
                    let term = self.emit_block(body, ret_ty)?;
                    self.loop_stack.pop();
                    self.vars = saved_vars;
                    if !term {
                        let _ = writeln!(self.out, "  br label %{step_lbl}");
                    }
                    self.emit_lbl(&step_lbl);
                    let cur2 = self.next_tmp();
                    let _ = writeln!(self.out, "  {cur2} = load {idx_ty}, ptr {iv_ptr}");
                    if *inclusive {
                        let at_end = self.next_tmp();
                        let _ = writeln!(self.out, "  {at_end} = icmp eq {idx_ty} {cur2}, {e_val}");
                        let _ = writeln!(
                            self.out,
                            "  br i1 {at_end}, label %{end_lbl}, label %{inc_lbl}"
                        );
                        self.emit_lbl(&inc_lbl);
                    }
                    let nxt = self.next_tmp();
                    let _ = writeln!(self.out, "  {nxt} = add {idx_ty} {cur2}, 1");
                    let _ = writeln!(self.out, "  store {idx_ty} {nxt}, ptr {iv_ptr}");
                    let _ = writeln!(self.out, "  br label %{cond_lbl}");
                    self.emit_lbl(&end_lbl);
                    Ok(false)
                } else if let Some(elem_ty) = match iter {
                    Expr::Ident(vn) => self.var_type_exprs.get(vn).and_then(|te| match te {
                        TypeExpr::Named { name: tn, args: ta } if tn == "Channel" => {
                            ta.first().and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                _ => None,
                            })
                        }
                        _ => None,
                    }),
                    _ => None,
                } {
                    self.uses_rt = true;
                    let (ch_ptr, _) = self.emit_expr(iter)?;
                    let elem_ptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {elem_ptr} = alloca {elem_ty}");
                    let saved_vars = self.vars.clone();
                    self.vars.insert(var_name.clone(), (elem_ptr.clone(), elem_ty.clone()));

                    let cond_lbl = self.next_lbl("for_ch_cond");
                    let body_lbl = self.next_lbl("for_ch_body");
                    let end_lbl = self.next_lbl("for_ch_end");
                    let _ = writeln!(self.out, "  br label %{cond_lbl}");
                    self.emit_lbl(&cond_lbl);
                    let ok = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {ok} = call zeroext i1 @zev_chan_recv_opt(ptr {ch_ptr}, ptr {elem_ptr})"
                    );
                    let _ = writeln!(
                        self.out,
                        "  br i1 {ok}, label %{body_lbl}, label %{end_lbl}"
                    );
                    self.emit_lbl(&body_lbl);
                    let loop_depth = self.defer_stack.len();
                    self.loop_stack.push((cond_lbl.clone(), end_lbl.clone(), loop_depth));
                    let term = self.emit_block(body, ret_ty)?;
                    self.loop_stack.pop();
                    self.vars = saved_vars;
                    if !term {
                        let _ = writeln!(self.out, "  br label %{cond_lbl}");
                    }
                    self.emit_lbl(&end_lbl);
                    Ok(false)
                } else {
                    let (mut recv_reg, mut recv_ty) = self.emit_expr(iter)?;
                    if let Some(sname) = recv_ty.strip_prefix("%struct.").map(str::to_string) {
                        if let Some(iter_info) =
                            self.impl_methods.get(&(sname.clone(), "iter".to_string())).cloned()
                        {
                            let by_ptr = iter_info.mut_self;
                            let it_val = self.next_tmp();
                            if by_ptr {
                                let rp = self.next_tmp();
                                let _ = writeln!(self.out, "  {rp} = alloca {recv_ty}");
                                let _ = writeln!(self.out, "  store {recv_ty} {recv_reg}, ptr {rp}");
                                let _ = writeln!(
                                    self.out,
                                    "  {it_val} = call {} @{}(ptr {rp})",
                                    iter_info.ret_ty, iter_info.ir_name
                                );
                            } else {
                                let _ = writeln!(
                                    self.out,
                                    "  {it_val} = call {} @{}({recv_ty} {recv_reg})",
                                    iter_info.ret_ty, iter_info.ir_name
                                );
                            }
                            recv_reg = it_val;
                            recv_ty = iter_info.ret_ty;
                        }
                        if let Some(it_sname) = recv_ty.strip_prefix("%struct.").map(str::to_string)
                            && let Some(next_info) =
                                self.impl_methods.get(&(it_sname, "next".to_string())).cloned()
                        {
                            let elem_te = next_info.ret_type_expr.as_ref().and_then(|te| match te {
                                TypeExpr::Named { name, args } if name == "Option" => {
                                    args.first().and_then(|a| match a {
                                        TypeArg::Type(t) => Some(t.clone()),
                                        _ => None,
                                    })
                                }
                                _ => None,
                            });
                            let opt_ty = next_info.ret_ty.clone();
                            let elem_ty = elem_te
                                .as_ref()
                                .map(|t| self.llvm_ty(t))
                                .or_else(|| {
                                    opt_ty
                                        .strip_prefix("%enum.")
                                        .and_then(|ename| self.enums.get(ename))
                                        .and_then(|vs| vs.iter().find(|v| v.name == "Some"))
                                        .and_then(|v| v.payload_tys.first().cloned())
                                })
                                .unwrap_or_else(|| "i64".to_string());
                            let elem_te = elem_te.or_else(|| {
                                elem_ty.strip_prefix("%struct.").map(|s| TypeExpr::Named {
                                    name: s.to_string(),
                                    args: Vec::new(),
                                })
                            });
                            let it_ptr = self.next_tmp();
                            let _ = writeln!(self.out, "  {it_ptr} = alloca {recv_ty}");
                            let _ = writeln!(self.out, "  store {recv_ty} {recv_reg}, ptr {it_ptr}");
                            let elem_ptr = self.next_tmp();
                            let _ = writeln!(self.out, "  {elem_ptr} = alloca {elem_ty}");

                            let saved_vars = self.vars.clone();
                            let saved_var_te = self.var_type_exprs.clone();
                            self.vars
                                .insert(var_name.clone(), (elem_ptr.clone(), elem_ty.clone()));
                            if let Some(ete) = elem_te {
                                self.var_type_exprs.insert(var_name.clone(), ete);
                            }

                            let next_by_ptr = next_info.mut_self;

                            let cond_lbl = self.next_lbl("for_it_cond");
                            let body_lbl = self.next_lbl("for_it_body");
                            let end_lbl = self.next_lbl("for_it_end");
                            let _ = writeln!(self.out, "  br label %{cond_lbl}");
                            self.emit_lbl(&cond_lbl);

                            let opt_reg = self.next_tmp();
                            if next_by_ptr {
                                let _ = writeln!(
                                    self.out,
                                    "  {opt_reg} = call {opt_ty} @{}(ptr {it_ptr})",
                                    next_info.ir_name
                                );
                            } else {
                                let it_val = self.next_tmp();
                                let _ = writeln!(self.out, "  {it_val} = load {recv_ty}, ptr {it_ptr}");
                                let _ = writeln!(
                                    self.out,
                                    "  {opt_reg} = call {opt_ty} @{}({recv_ty} {it_val})",
                                    next_info.ir_name
                                );
                            }
                            let tag_reg = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {tag_reg} = extractvalue {opt_ty} {opt_reg}, 0"
                            );
                            let has_val = self.next_tmp();
                            let _ = writeln!(self.out, "  {has_val} = icmp eq i32 {tag_reg}, 0");
                            let _ = writeln!(
                                self.out,
                                "  br i1 {has_val}, label %{body_lbl}, label %{end_lbl}"
                            );

                            self.emit_lbl(&body_lbl);
                            let opt_ptr = self.next_tmp();
                            let _ = writeln!(self.out, "  {opt_ptr} = alloca {opt_ty}");
                            let _ = writeln!(self.out, "  store {opt_ty} {opt_reg}, ptr {opt_ptr}");
                            let pay_ptr = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {pay_ptr} = getelementptr inbounds {opt_ty}, ptr {opt_ptr}, i32 0, i32 1"
                            );
                            let item = self.next_tmp();
                            let _ = writeln!(self.out, "  {item} = load {elem_ty}, ptr {pay_ptr}");
                            let _ = writeln!(self.out, "  store {elem_ty} {item}, ptr {elem_ptr}");

                            let loop_depth = self.defer_stack.len();
                            self.loop_stack
                                .push((cond_lbl.clone(), end_lbl.clone(), loop_depth));
                            let term = self.emit_block(body, ret_ty)?;
                            self.loop_stack.pop();
                            self.vars = saved_vars;
                            self.var_type_exprs = saved_var_te;
                            if !term {
                                let _ = writeln!(self.out, "  br label %{cond_lbl}");
                            }
                            self.emit_lbl(&end_lbl);
                            return Ok(false);
                        }
                    }

                    let elem_ty = self
                        .infer_slice_elem_expr(iter)
                        .unwrap_or_else(|| "i8".to_string());
                    let sr = recv_reg;
                    let sptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {sptr} = extractvalue {{ ptr, i64 }} {sr}, 0");
                    let slen = self.next_tmp();
                    let _ = writeln!(self.out, "  {slen} = extractvalue {{ ptr, i64 }} {sr}, 1");
                    let idx_ptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {idx_ptr} = alloca i64");
                    let _ = writeln!(self.out, "  store i64 0, ptr {idx_ptr}");
                    let elem_ptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {elem_ptr} = alloca {elem_ty}");
                    let saved_vars = self.vars.clone();
                    self.vars.insert(var_name.clone(), (elem_ptr.clone(), elem_ty.clone()));

                    let cond_lbl = self.next_lbl("for_cond");
                    let body_lbl = self.next_lbl("for_body");
                    let step_lbl = self.next_lbl("for_step");
                    let end_lbl = self.next_lbl("for_end");
                    let _ = writeln!(self.out, "  br label %{cond_lbl}");
                    self.emit_lbl(&cond_lbl);
                    let cur = self.next_tmp();
                    let _ = writeln!(self.out, "  {cur} = load i64, ptr {idx_ptr}");
                    let cmp = self.next_tmp();
                    let _ = writeln!(self.out, "  {cmp} = icmp ult i64 {cur}, {slen}");
                    let _ = writeln!(
                        self.out,
                        "  br i1 {cmp}, label %{body_lbl}, label %{end_lbl}"
                    );
                    self.emit_lbl(&body_lbl);
                    let gep = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {gep} = getelementptr inbounds {elem_ty}, ptr {sptr}, i64 {cur}"
                    );
                    let item = self.next_tmp();
                    let _ = writeln!(self.out, "  {item} = load {elem_ty}, ptr {gep}");
                    let _ = writeln!(self.out, "  store {elem_ty} {item}, ptr {elem_ptr}");
                    let loop_depth = self.defer_stack.len();
                    self.loop_stack.push((step_lbl.clone(), end_lbl.clone(), loop_depth));
                    let term = self.emit_block(body, ret_ty)?;
                    self.loop_stack.pop();
                    self.vars = saved_vars;
                    if !term {
                        let _ = writeln!(self.out, "  br label %{step_lbl}");
                    }
                    self.emit_lbl(&step_lbl);
                    let cur2 = self.next_tmp();
                    let _ = writeln!(self.out, "  {cur2} = load i64, ptr {idx_ptr}");
                    let nxt = self.next_tmp();
                    let _ = writeln!(self.out, "  {nxt} = add i64 {cur2}, 1");
                    let _ = writeln!(self.out, "  store i64 {nxt}, ptr {idx_ptr}");
                    let _ = writeln!(self.out, "  br label %{cond_lbl}");
                    self.emit_lbl(&end_lbl);
                    Ok(false)
                }
            }
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                let (_, all_term) = self.emit_match(scrutinee, arms, ret_ty, false)?;
                Ok(all_term)
            }
            Stmt::Expr(e, _) => {
                let _ = self.emit_expr(e)?;
                Ok(false)
            }
        }
    }

}
