use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use zev_syntax::ast::*;

use super::LlvmEmitter;

struct ArmScopeSnapshot {
    vars: HashMap<String, (String, String)>,
    var_type_exprs: HashMap<String, TypeExpr>,
    var_slice_elems: HashMap<String, String>,
    var_ptr_elems: HashMap<String, String>,
    fn_var_sigs: HashMap<String, (Vec<String>, String)>,
    unsigned_vars: HashSet<String>,
    mut_vars: HashSet<String>,
    mut_var_types: HashMap<String, String>,
    drop_flags: HashMap<String, String>,
}

impl LlvmEmitter {
    fn save_arm_scope(&self) -> ArmScopeSnapshot {
        ArmScopeSnapshot {
            vars: self.vars.clone(),
            var_type_exprs: self.var_type_exprs.clone(),
            var_slice_elems: self.var_slice_elems.clone(),
            var_ptr_elems: self.var_ptr_elems.clone(),
            fn_var_sigs: self.fn_var_sigs.clone(),
            unsigned_vars: self.unsigned_vars.clone(),
            mut_vars: self.mut_vars.clone(),
            mut_var_types: self.mut_var_types.clone(),
            drop_flags: self.drop_flags.clone(),
        }
    }

    fn restore_arm_scope(&mut self, snap: ArmScopeSnapshot) {
        let current_vars = std::mem::replace(&mut self.vars, snap.vars);
        let current_drop_flags = std::mem::replace(&mut self.drop_flags, snap.drop_flags);
        for (k, old_binding) in &self.vars {
            if current_vars.get(k) == Some(old_binding)
                && let Some(df) = current_drop_flags.get(k)
            {
                self.drop_flags.insert(k.clone(), df.clone());
            }
        }
        self.var_type_exprs = snap.var_type_exprs;
        self.var_slice_elems = snap.var_slice_elems;
        self.var_ptr_elems = snap.var_ptr_elems;
        self.fn_var_sigs = snap.fn_var_sigs;
        self.unsigned_vars = snap.unsigned_vars;
        self.mut_vars = snap.mut_vars;
        self.mut_var_types = snap.mut_var_types;
    }

    fn current_block_terminated(&self) -> bool {
        let Some(last_line) = self.out.lines().rev().find(|l| !l.trim().is_empty()) else {
            return false;
        };
        let t = last_line.trim_start();
        t.starts_with("ret ")
            || t == "ret void"
            || t.starts_with("br ")
            || t == "unreachable"
            || t.starts_with("switch ")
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

        let enum_name = scr_ty.strip_prefix("%enum.").map(|s| s.to_string()).or_else(|| {
            if scr_ty.starts_with("{ i32, [") {
                Some("Option".to_string())
            } else {
                None
            }
        });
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
        let mut target_phi_ty: Option<String> = None;
        let mut all_term = !arms.is_empty();
        let mut fell_through = false;

        for (i, arm) in arms.iter().enumerate() {
            let arm_lbl = self.next_lbl(&format!("arm_{i}"));
            let next_lbl = self.next_lbl(&format!("chk_{i}"));
            let arm_snap = self.save_arm_scope();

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
                        if ename == "Option" && vname == "Some" {
                            let scr_te = match scrutinee {
                                Expr::Ident(vn) => self.var_type_exprs.get(vn).cloned(),
                                Expr::Call { callee, .. } => match callee.as_ref() {
                                    Expr::Ident(fn_n) => self.fn_ret_type_exprs.get(fn_n).cloned(),
                                    Expr::Field { obj: fobj, name: mname } => {
                                        let direct = if let Expr::Ident(tname) = fobj.as_ref() {
                                            self.impl_methods.get(&(tname.clone(), mname.clone()))
                                        } else {
                                            None
                                        };
                                        direct
                                            .or_else(|| {
                                                self.impl_methods
                                                    .iter()
                                                    .find(|((_, mn), _)| mn == mname)
                                                    .map(|(_, info)| info)
                                            })
                                            .and_then(|info| info.ret_type_expr.clone())
                                    }
                                    _ => None,
                                },
                                _ => None,
                            };
                            if let Some(TypeExpr::Named { name: oname, args: oargs }) = scr_te
                                && oname == "Option"
                                && let Some(TypeArg::Type(inner_t)) = oargs.first()
                            {
                                payload_tys = vec![self.llvm_ty(inner_t)];
                            }
                        }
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
                                Expr::Field { obj: fobj, name: mname } => {
                                    let mod_ret = if let Expr::Ident(mname_ns) = fobj.as_ref() {
                                        let mangled = format!("__zev_mod_{mname_ns}__{mname}");
                                        self.fn_ret_type_exprs.get(&mangled).cloned()
                                    } else {
                                        None
                                    };
                                    mod_ret.or_else(|| {
                                        let direct = if let Expr::Ident(tname) = fobj.as_ref() {
                                            self.impl_methods.get(&(tname.clone(), mname.clone()))
                                        } else {
                                            None
                                        };
                                        direct
                                            .or_else(|| {
                                                self.impl_methods
                                                    .iter()
                                                    .find(|((_, mn), _)| mn == mname)
                                                    .map(|(_, info)| info)
                                            })
                                            .and_then(|info| info.ret_type_expr.clone())
                                    })
                                }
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
                            if pty != "void" {
                                payload_tys.push(pty);
                            }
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
            self.drop_vars.push(Vec::new());

            // Bind variant payload variables if any
            if let Pattern::Variant { args, .. } = &arm.pattern
                && !args.is_empty()
                && !payload_tys.is_empty()
            {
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
                        self.vars.insert(bname.clone(), (bptr.clone(), pty.clone()));
                        self.register_drop_var(bname, &bptr, pty);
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
                            self.vars.insert(bname.clone(), (bptr.clone(), pty.clone()));
                            self.register_drop_var(bname, &bptr, pty);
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

            match &arm.body {
                MatchBody::Expr(e) => {
                    if expect_value {
                        self.mark_expr_moved(e);
                    }
                    let (mut vr, mut vt) = self.emit_expr(e)?;
                    let arm_term = self.current_block_terminated();
                    let arm_drops = self.drop_vars.pop().unwrap_or_default();
                    if !arm_term {
                        for (_vname, vptr, dfn, df_ptr) in arm_drops.iter().rev() {
                            self.emit_drop_if_alive(vptr, dfn, df_ptr);
                        }
                        if expect_value && vt != "void" {
                            if let Some(ref target_ty) = target_phi_ty {
                                if &vt != target_ty {
                                    vr = self.coerce(&vr, &vt, target_ty);
                                    vt = target_ty.clone();
                                }
                            } else {
                                target_phi_ty = Some(vt.clone());
                            }
                            incoming.push((vr, vt, self.current_lbl.clone()));
                        }
                        let _ = writeln!(self.out, "  br label %{merge_lbl}");
                        all_term = false;
                    }
                }
                MatchBody::Block(b) => {
                    if expect_value {
                        let (val_opt, term) = self.emit_block_expr(b, ret_ty)?;
                        let arm_term = term || self.current_block_terminated();
                        let arm_drops = self.drop_vars.pop().unwrap_or_default();
                        if !arm_term {
                            for (_vname, vptr, dfn, df_ptr) in arm_drops.iter().rev() {
                                self.emit_drop_if_alive(vptr, dfn, df_ptr);
                            }
                            if let Some((mut vr, mut vt)) = val_opt
                                && vt != "void"
                            {
                                if let Some(ref target_ty) = target_phi_ty {
                                    if &vt != target_ty {
                                        vr = self.coerce(&vr, &vt, target_ty);
                                        vt = target_ty.clone();
                                    }
                                } else {
                                    target_phi_ty = Some(vt.clone());
                                }
                                incoming.push((vr, vt, self.current_lbl.clone()));
                            }
                            let _ = writeln!(self.out, "  br label %{merge_lbl}");
                            all_term = false;
                        }
                    } else {
                        let arm_term =
                            self.emit_block(b, ret_ty)? || self.current_block_terminated();
                        let arm_drops = self.drop_vars.pop().unwrap_or_default();
                        if !arm_term {
                            for (_vname, vptr, dfn, df_ptr) in arm_drops.iter().rev() {
                                self.emit_drop_if_alive(vptr, dfn, df_ptr);
                            }
                            let _ = writeln!(self.out, "  br label %{merge_lbl}");
                            all_term = false;
                        }
                    }
                }
            }

            self.restore_arm_scope(arm_snap);

            if !is_catchall {
                self.emit_lbl(&next_lbl);
                if i + 1 == arms.len() {
                    fell_through = true;
                }
            } else {
                break;
            }
        }

        if fell_through {
            if expect_value && let Some(fallback_ty) = target_phi_ty.clone() {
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
                self.vars.insert(bname.clone(), (bptr.clone(), val_ty.to_string()));
                self.register_drop_var(bname, &bptr, val_ty);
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
