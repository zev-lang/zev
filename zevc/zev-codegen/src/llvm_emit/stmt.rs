use std::fmt::Write;

use zev_syntax::ast::*;

use super::{split_llvm_tuple_types, LlvmEmitter};

impl LlvmEmitter {
    pub(super) fn emit_block(&mut self, block: &Block, ret_ty: &str) -> Result<bool, String> {
        self.defer_stack.push(Vec::new());
        let mut terminated = false;
        for s in &block.stmts {
            if self.emit_stmt(s, ret_ty)? {
                terminated = true;
                break;
            }
        }
        let defers = self.defer_stack.pop().unwrap_or_default();
        if !terminated {
            for d in defers.iter().rev() {
                let _ = self.emit_stmt(d, ret_ty)?;
            }
        }
        Ok(terminated)
    }

    fn emit_all_defers(&mut self, ret_ty: &str) -> Result<(), String> {
        let all = self.defer_stack.clone();
        for scope in all.iter().rev() {
            for d in scope.iter().rev() {
                let _ = self.emit_stmt(d, ret_ty)?;
            }
        }
        Ok(())
    }

    fn bind_tuple_pattern(&mut self, pattern: &Pattern, val_reg: &str, val_ty: &str) {
        match pattern {
            Pattern::Wildcard => {}
            Pattern::Ident(name) => {
                let ptr = self.next_tmp();
                let _ = writeln!(self.out, "  {ptr} = alloca {val_ty}");
                let _ = writeln!(self.out, "  store {val_ty} {val_reg}, ptr {ptr}");
                self.vars.insert(name.clone(), (ptr, val_ty.to_string()));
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
                        return Ok(false);
                    }
                    Pattern::Variant { .. } => {
                        return Err("LLVM IR emitter does not support variant bindings".into());
                    }
                };
                let ptr = self.next_tmp();
                let _ = writeln!(self.out, "  {ptr} = alloca {target_ty}");
                let _ = writeln!(self.out, "  store {target_ty} {coerced}, ptr {ptr}");
                self.vars.insert(name.clone(), (ptr, target_ty));
                if let Some(TypeExpr::RawPtr { inner, .. }) = ty.as_ref() {
                    self.var_ptr_elems.insert(name.clone(), self.llvm_ty(inner));
                } else if let Expr::Cast { ty: cty, .. } = value {
                    if let TypeExpr::RawPtr { inner, .. } = cty {
                        self.var_ptr_elems.insert(name.clone(), self.llvm_ty(inner));
                    }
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
                                } else if gname == "Tensor" {
                                    Some(TypeExpr::Named {
                                        name: "Tensor".to_string(),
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
                let off = self.next_tmp();
                let _ = writeln!(self.out, "  {off} = alloca i64");
                let _ = writeln!(self.out, "  store i64 0, ptr {off}");
                self.regions.insert(name.clone(), (buf.clone(), off));
                let term = self.emit_block(body, ret_ty)?;
                self.regions.remove(name);
                if !term {
                    let _ = writeln!(self.out, "  call void @free(ptr {buf})");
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
                    if let Some((ptr, vty)) = obj_ptr_and_ty {
                        if let Some(sname) = vty.strip_prefix("%struct.") {
                            if let Some(fdefs) = self.structs.get(sname).cloned() {
                                if let Some((idx, (_, fty))) =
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
                                        let llvm_op = match op.as_str() {
                                            "+=" => "add",
                                            "-=" => "sub",
                                            "*=" => "mul",
                                            "/=" => "sdiv",
                                            _ => return Err(format!("unsupported assign op `{op}` in LLVM IR")),
                                        };
                                        let res = self.next_tmp();
                                        let _ = writeln!(self.out, "  {res} = {llvm_op} {fty} {cur}, {rhs}");
                                        let _ = writeln!(self.out, "  store {fty} {res}, ptr {gep}");
                                    }
                                    return Ok(false);
                                }
                            }
                        }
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
                    let _ = writeln!(self.out, "  store {var_ty} {rhs}, ptr {ptr}");
                } else {
                    let cur = self.next_tmp();
                    let _ = writeln!(self.out, "  {cur} = load {var_ty}, ptr {ptr}");
                    let llvm_op = match op.as_str() {
                        "+=" => "add",
                        "-=" => "sub",
                        "*=" => "mul",
                        "/=" => "sdiv",
                        _ => return Err(format!("unsupported assign op `{op}` in LLVM IR")),
                    };
                    let res = self.next_tmp();
                    let _ = writeln!(self.out, "  {res} = {llvm_op} {var_ty} {cur}, {rhs}");
                    let _ = writeln!(self.out, "  store {var_ty} {res}, ptr {ptr}");
                }
                Ok(false)
            }
            Stmt::Return(expr_opt, _) => {
                if let Some(e) = expr_opt {
                    let (r, t) = self.emit_expr(e)?;
                    let mut c = self.coerce(&r, &t, ret_ty);
                    if ret_ty.starts_with("{ i1, [") && t != ret_ty {
                        if let Some(TypeExpr::ErrorUnion { ok, err }) = self.current_ret_type_expr.clone() {
                            let ok_llvm = self.llvm_ty(&ok);
                            let err_llvm = self.llvm_ty(&err);
                            let (tag_val, pay_ty) = if t == err_llvm && t != ok_llvm {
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
                    }
                    if !self.current_ensures.is_empty() {
                        let rslot = self.next_tmp();
                        let _ = writeln!(self.out, "  {rslot} = alloca {ret_ty}");
                        let _ = writeln!(self.out, "  store {ret_ty} {c}, ptr {rslot}");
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
                    }
                    self.emit_all_defers(ret_ty)?;
                    let _ = writeln!(self.out, "  ret {ret_ty} {c}");
                } else {
                    self.emit_all_defers(ret_ty)?;
                    if ret_ty == "void" {
                        self.out.push_str("  ret void\n");
                    } else {
                        let _ = writeln!(self.out, "  ret {ret_ty} 0");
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
                self.loop_stack.push((cond_lbl.clone(), end_lbl.clone()));
                let term = self.emit_block(body, ret_ty)?;
                self.loop_stack.pop();
                if !term {
                    let _ = writeln!(self.out, "  br label %{cond_lbl}");
                }
                self.emit_lbl(&end_lbl);
                Ok(false)
            }
            Stmt::Break(_) => {
                if let Some((_, end_lbl)) = self.loop_stack.last().cloned() {
                    let _ = writeln!(self.out, "  br label %{end_lbl}");
                }
                Ok(true)
            }
            Stmt::Continue(_) => {
                if let Some((cond_lbl, _)) = self.loop_stack.last().cloned() {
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
                    self.vars.insert(var_name.clone(), (iv_ptr.clone(), idx_ty.to_string()));

                    let cond_lbl = self.next_lbl("for_cond");
                    let body_lbl = self.next_lbl("for_body");
                    let step_lbl = self.next_lbl("for_step");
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
                    self.loop_stack.push((step_lbl.clone(), end_lbl.clone()));
                    let term = self.emit_block(body, ret_ty)?;
                    self.loop_stack.pop();
                    if !term {
                        let _ = writeln!(self.out, "  br label %{step_lbl}");
                    }
                    self.emit_lbl(&step_lbl);
                    let cur2 = self.next_tmp();
                    let _ = writeln!(self.out, "  {cur2} = load {idx_ty}, ptr {iv_ptr}");
                    let nxt = self.next_tmp();
                    let _ = writeln!(self.out, "  {nxt} = add {idx_ty} {cur2}, 1");
                    let _ = writeln!(self.out, "  store {idx_ty} {nxt}, ptr {iv_ptr}");
                    let _ = writeln!(self.out, "  br label %{cond_lbl}");
                    self.emit_lbl(&end_lbl);
                    Ok(false)
                } else {
                    let elem_ty = self
                        .infer_slice_elem_expr(iter)
                        .unwrap_or_else(|| "i8".to_string());
                    let (sr, _) = self.emit_expr(iter)?;
                    let sptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {sptr} = extractvalue {{ ptr, i64 }} {sr}, 0");
                    let slen = self.next_tmp();
                    let _ = writeln!(self.out, "  {slen} = extractvalue {{ ptr, i64 }} {sr}, 1");
                    let idx_ptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {idx_ptr} = alloca i64");
                    let _ = writeln!(self.out, "  store i64 0, ptr {idx_ptr}");
                    let elem_ptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {elem_ptr} = alloca {elem_ty}");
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
                    self.loop_stack.push((step_lbl.clone(), end_lbl.clone()));
                    let term = self.emit_block(body, ret_ty)?;
                    self.loop_stack.pop();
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
            _ => Ok(false),
        }
    }

    pub(super) fn emit_match(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        ret_ty: &str,
        expect_value: bool,
    ) -> Result<(Option<(String, String)>, bool), String> {
        let (scr_reg, scr_ty) = self.emit_expr(scrutinee)?;
        let scr_ptr = self.next_tmp();
        let _ = writeln!(self.out, "  {scr_ptr} = alloca {scr_ty}");
        let _ = writeln!(self.out, "  store {scr_ty} {scr_reg}, ptr {scr_ptr}");

        let enum_name = scr_ty.strip_prefix("%enum.").map(|s| s.to_string());
        let is_err_union = scr_ty.starts_with("{ i1, [");

        let tag_reg = if enum_name.is_some() || is_err_union {
            let t = self.next_tmp();
            let tag_ty = if is_err_union { "i1" } else { "i32" };
            let _ = writeln!(self.out, "  {t} = extractvalue {scr_ty} {scr_reg}, 0");
            Some((t, tag_ty))
        } else {
            None
        };

        let merge_lbl = self.next_lbl("match_end");
        let mut incoming: Vec<(String, String, String)> = Vec::new();
        let mut all_term = !arms.is_empty();
        let mut fell_through = false;

        for (i, arm) in arms.iter().enumerate() {
            let arm_lbl = self.next_lbl(&format!("arm_{i}"));
            let next_lbl = self.next_lbl(&format!("chk_{i}"));

            let mut payload_tys: Vec<String> = Vec::new();
            let mut is_catchall = false;

            match &arm.pattern {
                Pattern::Wildcard => {
                    is_catchall = true;
                    let _ = writeln!(self.out, "  br label %{arm_lbl}");
                }
                Pattern::Ident(bname) => {
                    is_catchall = true;
                    self.vars.insert(bname.clone(), (scr_ptr.clone(), scr_ty.clone()));
                    let _ = writeln!(self.out, "  br label %{arm_lbl}");
                }
                Pattern::Variant { path, .. } => {
                    let vname = path.last().map(|s| s.as_str()).unwrap_or("");
                    if let Some(ename) = &enum_name {
                        let vinfo = self
                            .enums
                            .get(ename)
                            .and_then(|vs| vs.iter().find(|v| v.name == vname))
                            .cloned()
                            .ok_or_else(|| format!("unknown variant `{vname}` on enum `{ename}`"))?;
                        payload_tys = vinfo.payload_tys;
                        if let Some((treg, tty)) = &tag_reg {
                            let cmp = self.next_tmp();
                            let _ = writeln!(self.out, "  {cmp} = icmp eq {tty} {treg}, {}", vinfo.tag);
                            let _ = writeln!(
                                self.out,
                                "  br i1 {cmp}, label %{arm_lbl}, label %{next_lbl}"
                            );
                        }
                    } else if is_err_union && (vname == "ok" || vname == "err") {
                        let tag_val = if vname == "ok" { 0 } else { 1 };
                        let scr_te = match scrutinee {
                            Expr::Ident(vn) => self.var_type_exprs.get(vn).cloned(),
                            Expr::Call { callee, .. } => match callee.as_ref() {
                                Expr::Ident(fn_n) => self.fn_ret_type_exprs.get(fn_n).cloned(),
                                _ => None,
                            },
                            _ => None,
                        }
                        .or_else(|| self.current_ret_type_expr.clone());
                        if let Some(TypeExpr::ErrorUnion { ok, err }) = scr_te {
                            let pty = if vname == "ok" {
                                self.llvm_ty(&ok)
                            } else {
                                self.llvm_ty(&err)
                            };
                            payload_tys.push(pty);
                        } else {
                            payload_tys.push("i64".to_string());
                        }
                        if let Some((treg, tty)) = &tag_reg {
                            let cmp = self.next_tmp();
                            let _ = writeln!(self.out, "  {cmp} = icmp eq {tty} {treg}, {tag_val}");
                            let _ = writeln!(
                                self.out,
                                "  br i1 {cmp}, label %{arm_lbl}, label %{next_lbl}"
                            );
                        }
                    } else {
                        return Err(format!("cannot match variant `{vname}` on `{scr_ty}` in LLVM IR"));
                    }
                }
                Pattern::Tuple(elems) => {
                    let field_tys = split_llvm_struct_fields(&scr_ty);
                    if field_tys.len() < elems.len() {
                        return Err(format!(
                            "cannot match tuple pattern of {} elements against `{scr_ty}`",
                            elems.len()
                        ));
                    }
                    let mut conds: Vec<String> = Vec::new();
                    for (idx, elem_pat) in elems.iter().enumerate() {
                        if let Pattern::Variant { path, .. } = elem_pat {
                            let vname = path.last().map(|s| s.as_str()).unwrap_or("");
                            let ety = &field_tys[idx];
                            let elem_val = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {elem_val} = extractvalue {scr_ty} {scr_reg}, {idx}"
                            );
                            if let Some(ename) = ety.strip_prefix("%enum.") {
                                let vinfo = self
                                    .enums
                                    .get(ename)
                                    .and_then(|vs| vs.iter().find(|v| v.name == vname))
                                    .cloned()
                                    .ok_or_else(|| {
                                        format!("unknown variant `{vname}` on enum `{ename}`")
                                    })?;
                                let treg = self.next_tmp();
                                let cmp = self.next_tmp();
                                let _ = writeln!(self.out, "  {treg} = extractvalue {ety} {elem_val}, 0");
                                let _ = writeln!(self.out, "  {cmp} = icmp eq i32 {treg}, {}", vinfo.tag);
                                conds.push(cmp);
                            } else if ety.starts_with("{ i1, [") && (vname == "ok" || vname == "err") {
                                let tag_val = if vname == "ok" { 0 } else { 1 };
                                let treg = self.next_tmp();
                                let cmp = self.next_tmp();
                                let _ = writeln!(self.out, "  {treg} = extractvalue {ety} {elem_val}, 0");
                                let _ = writeln!(self.out, "  {cmp} = icmp eq i1 {treg}, {tag_val}");
                                conds.push(cmp);
                            } else {
                                return Err(format!(
                                    "cannot match variant `{vname}` on tuple element `{ety}` in LLVM IR"
                                ));
                            }
                        }
                    }
                    if conds.is_empty() {
                        is_catchall = true;
                        let _ = writeln!(self.out, "  br label %{arm_lbl}");
                    } else {
                        let mut acc = conds[0].clone();
                        for c in &conds[1..] {
                            let next_acc = self.next_tmp();
                            let _ = writeln!(self.out, "  {next_acc} = and i1 {acc}, {c}");
                            acc = next_acc;
                        }
                        let _ = writeln!(
                            self.out,
                            "  br i1 {acc}, label %{arm_lbl}, label %{next_lbl}"
                        );
                    }
                }
            }

            self.emit_lbl(&arm_lbl);

            // Bind variant payload variables if any
            if let Pattern::Variant { args, .. } = &arm.pattern {
                if !args.is_empty() && !payload_tys.is_empty() {
                    let pay_ptr = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {pay_ptr} = getelementptr inbounds {scr_ty}, ptr {scr_ptr}, i32 0, i32 1"
                    );
                    if payload_tys.len() == 1 {
                        let pty = &payload_tys[0];
                        let loaded = self.next_tmp();
                        let _ = writeln!(self.out, "  {loaded} = load {pty}, ptr {pay_ptr}");
                        if let Pattern::Ident(bname) = &args[0] {
                            let bptr = self.next_tmp();
                            let _ = writeln!(self.out, "  {bptr} = alloca {pty}");
                            let _ = writeln!(self.out, "  store {pty} {loaded}, ptr {bptr}");
                            self.vars.insert(bname.clone(), (bptr, pty.clone()));
                        }
                    } else {
                        let pack_ty = format!("{{ {} }}", payload_tys.join(", "));
                        let loaded = self.next_tmp();
                        let _ = writeln!(self.out, "  {loaded} = load {pack_ty}, ptr {pay_ptr}");
                        for (idx, pat) in args.iter().enumerate() {
                            if let (Pattern::Ident(bname), Some(pty)) = (pat, payload_tys.get(idx)) {
                                let ext = self.next_tmp();
                                let _ = writeln!(
                                    self.out,
                                    "  {ext} = extractvalue {pack_ty} {loaded}, {idx}"
                                );
                                let bptr = self.next_tmp();
                                let _ = writeln!(self.out, "  {bptr} = alloca {pty}");
                                let _ = writeln!(self.out, "  store {pty} {ext}, ptr {bptr}");
                                self.vars.insert(bname.clone(), (bptr, pty.clone()));
                            }
                        }
                    }
                }
            }
            if let Pattern::Tuple(elems) = &arm.pattern {
                let field_tys = split_llvm_struct_fields(&scr_ty);
                for (idx, elem_pat) in elems.iter().enumerate() {
                    if let Some(ety) = field_tys.get(idx) {
                        let ext = self.next_tmp();
                        let _ = writeln!(self.out, "  {ext} = extractvalue {scr_ty} {scr_reg}, {idx}");
                        self.bind_tuple_elem_pattern(elem_pat, &ext, ety);
                    }
                }
            }

            let mut arm_term = false;
            match &arm.body {
                MatchBody::Expr(e) => {
                    let (vr, vt) = self.emit_expr(e)?;
                    if expect_value {
                        incoming.push((vr, vt, self.current_lbl.clone()));
                    }
                    let _ = writeln!(self.out, "  br label %{merge_lbl}");
                    all_term = false;
                }
                MatchBody::Block(b) => {
                    arm_term = self.emit_block(b, ret_ty)?;
                    if !arm_term {
                        if expect_value {
                            incoming.push(("0".to_string(), "i64".to_string(), self.current_lbl.clone()));
                        }
                        let _ = writeln!(self.out, "  br label %{merge_lbl}");
                        all_term = false;
                    }
                }
            }

            if !is_catchall {
                self.emit_lbl(&next_lbl);
                if i + 1 == arms.len() {
                    fell_through = true;
                }
            } else {
                let _ = arm_term;
                break;
            }
        }

        if fell_through {
            if expect_value {
                let fallback_ty = incoming
                    .first()
                    .map(|(_, t, _)| t.clone())
                    .unwrap_or_else(|| "i64".to_string());
                let zero = if fallback_ty.starts_with('%') || fallback_ty.starts_with('{') {
                    "zeroinitializer".to_string()
                } else {
                    "0".to_string()
                };
                incoming.push((zero, fallback_ty, self.current_lbl.clone()));
            }
            let _ = writeln!(self.out, "  br label %{merge_lbl}");
            all_term = false;
        }

        if all_term {
            return Ok((None, true));
        }

        self.emit_lbl(&merge_lbl);
        if expect_value && !incoming.is_empty() {
            let phi_ty = incoming[0].1.clone();
            let phi = self.next_tmp();
            let pairs: Vec<String> = incoming
                .iter()
                .map(|(v, _, l)| format!("[ {v}, %{l} ]"))
                .collect();
            let _ = writeln!(self.out, "  {phi} = phi {phi_ty} {}", pairs.join(", "));
            Ok((Some((phi, phi_ty)), false))
        } else {
            Ok((None, false))
        }
    }

    fn bind_tuple_elem_pattern(&mut self, pat: &Pattern, val_reg: &str, val_ty: &str) {
        match pat {
            Pattern::Ident(bname) => {
                let bptr = self.next_tmp();
                let _ = writeln!(self.out, "  {bptr} = alloca {val_ty}");
                let _ = writeln!(self.out, "  store {val_ty} {val_reg}, ptr {bptr}");
                self.vars.insert(bname.clone(), (bptr, val_ty.to_string()));
            }
            Pattern::Tuple(sub_elems) => {
                let sub_tys = split_llvm_struct_fields(val_ty);
                for (idx, sub_pat) in sub_elems.iter().enumerate() {
                    if let Some(sty) = sub_tys.get(idx) {
                        let ext = self.next_tmp();
                        let _ = writeln!(self.out, "  {ext} = extractvalue {val_ty} {val_reg}, {idx}");
                        self.bind_tuple_elem_pattern(sub_pat, &ext, sty);
                    }
                }
            }
            Pattern::Wildcard | Pattern::Variant { .. } => {}
        }
    }
}

fn split_llvm_struct_fields(ty: &str) -> Vec<String> {
    let trimmed = ty.trim();
    let inner = match trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        Some(s) => s.trim(),
        None => return Vec::new(),
    };
    if inner.is_empty() {
        return Vec::new();
    }
    let mut fields = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, ch) in inner.char_indices() {
        match ch {
            '{' | '[' | '(' | '<' => depth += 1,
            '}' | ']' | ')' | '>' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                fields.push(inner[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    fields.push(inner[start..].trim().to_string());
    fields
}
