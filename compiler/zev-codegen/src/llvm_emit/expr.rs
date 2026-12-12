use std::fmt::Write;

use zev_syntax::ast::*;

use super::LlvmEmitter;

impl LlvmEmitter {
    pub(super) fn emit_expr(&mut self, expr: &Expr) -> Result<(String, String), String> {
        match expr {
            Expr::Int(n) => {
                let suffixes: &[(&str, &str)] = &[
                    ("usize", "i64"),
                    ("isize", "i64"),
                    ("u128", "i128"),
                    ("i128", "i128"),
                    ("u64", "i64"),
                    ("i64", "i64"),
                    ("u32", "i32"),
                    ("i32", "i32"),
                    ("u16", "i16"),
                    ("i16", "i16"),
                    ("u8", "i8"),
                    ("i8", "i8"),
                ];
                let mut clean: String = n.chars().filter(|&c| c != '_').collect();
                let mut explicit_ty: Option<&str> = None;
                for &(suf, lty) in suffixes {
                    if let Some(stripped) = clean.strip_suffix(suf)
                        && !stripped.is_empty() {
                            clean = stripped.to_string();
                            explicit_ty = Some(lty);
                            break;
                        }
                }
                let (val, is_wide) = if let Some(hex) = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")) {
                    let v = u128::from_str_radix(hex, 16).unwrap_or(0);
                    (v.to_string(), v > i32::MAX as u128)
                } else if let Some(bin) = clean.strip_prefix("0b").or_else(|| clean.strip_prefix("0B")) {
                    let v = u128::from_str_radix(bin, 2).unwrap_or(0);
                    (v.to_string(), v > i32::MAX as u128)
                } else if let Ok(v) = clean.parse::<i128>() {
                    (v.to_string(), v > i32::MAX as i128 || v < i32::MIN as i128)
                } else {
                    let v = clean.parse::<u128>().unwrap_or(0);
                    (v.to_string(), v > i32::MAX as u128)
                };
                let ty = explicit_ty
                    .unwrap_or(if is_wide { "i64" } else { "i32" })
                    .to_string();
                Ok((val, ty))
            }
            Expr::Float(f) => {
                let (norm, ty) = format_llvm_float_literal(f);
                if ty == "half" || ty == "bfloat" {
                    let tmp = self.next_tmp();
                    let _ = writeln!(self.out, "  {tmp} = fptrunc double {norm} to {ty}");
                    Ok((tmp, ty))
                } else {
                    Ok((norm, ty))
                }
            }
            Expr::Bool(b) => Ok((if *b { "1" } else { "0" }.to_string(), "i1".to_string())),
            Expr::Char(c) => Ok(((*c as u32).to_string(), "i32".to_string())),
            Expr::Tuple(items) => {
                let mut vals = Vec::with_capacity(items.len());
                let mut tys = Vec::with_capacity(items.len());
                for it in items {
                    let (r, t) = self.emit_expr(it)?;
                    vals.push(r);
                    tys.push(t);
                }
                let tup_ty = format!("{{ {} }}", tys.join(", "));
                let mut cur = "undef".to_string();
                for (idx, (r, t)) in vals.iter().zip(tys.iter()).enumerate() {
                    let nxt = self.next_tmp();
                    let _ = writeln!(self.out, "  {nxt} = insertvalue {tup_ty} {cur}, {t} {r}, {idx}");
                    cur = nxt;
                }
                Ok((cur, tup_ty))
            }
            Expr::Array(items) => {
                if items.is_empty() {
                    return Ok(("zeroinitializer".to_string(), "[0 x i64]".to_string()));
                }
                let mut vals = Vec::with_capacity(items.len());
                let mut elem_ty = String::new();
                for (i, it) in items.iter().enumerate() {
                    let (r, t) = self.emit_expr(it)?;
                    if i == 0 {
                        elem_ty = t;
                        vals.push(r);
                    } else {
                        vals.push(self.coerce(&r, &t, &elem_ty));
                    }
                }
                let arr_ty = format!("[{} x {elem_ty}]", items.len());
                let mut cur = "undef".to_string();
                for (idx, r) in vals.iter().enumerate() {
                    let nxt = self.next_tmp();
                    let _ = writeln!(self.out, "  {nxt} = insertvalue {arr_ty} {cur}, {elem_ty} {r}, {idx}");
                    cur = nxt;
                }
                Ok((cur, arr_ty))
            }
            Expr::String(s) => {
                let (gname, _) = self.add_global_str(s);
                Ok((gname, "ptr".to_string()))
            }
            Expr::FString(parts) => {
                if parts.is_empty() {
                    let (g, _) = self.add_global_str("");
                    return Ok((g, "ptr".to_string()));
                }
                if parts.len() == 1
                    && let FStringPart::Literal(s) = &parts[0] {
                        let (g, _) = self.add_global_str(s);
                        return Ok((g, "ptr".to_string()));
                    }
                self.uses_rt = true;
                let n = parts.len();
                let parts_arr = self.next_tmp();
                let owned_arr = self.next_tmp();
                let _ = writeln!(self.out, "  {parts_arr} = alloca [{n} x ptr]");
                let _ = writeln!(self.out, "  {owned_arr} = alloca [{n} x i8]");
                for (idx, part) in parts.iter().enumerate() {
                    let (str_ptr, is_owned) = match part {
                        FStringPart::Literal(s) => {
                            let (g, _) = self.add_global_str(s);
                            (g, "0")
                        }
                        FStringPart::Expr(e) => {
                            let (vr, vt) = self.emit_expr(e)?;
                            if vt == "ptr" {
                                (vr, "0")
                            } else if vt == "%struct.String" {
                                let p = self.next_tmp();
                                let _ = writeln!(self.out, "  {p} = extractvalue %struct.String {vr}, 0");
                                (p, "0")
                            } else if let Some(sname) = vt
                                .strip_prefix("%struct.")
                                .or_else(|| vt.strip_prefix("%enum."))
                                && let Some(minfo) =
                                    self.impl_methods.get(&(sname.to_string(), "display".to_string())).cloned()
                            {
                                let disp = self.next_tmp();
                                let _ = writeln!(
                                    self.out,
                                    "  {disp} = call {} @{}({vt} {vr})",
                                    minfo.ret_ty, minfo.ir_name
                                );
                                if minfo.ret_ty == "%struct.String" {
                                    let p = self.next_tmp();
                                    let _ = writeln!(
                                        self.out,
                                        "  {p} = extractvalue %struct.String {disp}, 0"
                                    );
                                    (p, "0")
                                } else {
                                    (disp, "0")
                                }
                            } else if matches!(
                                self.sema_expr_type(e),
                                Some(zev_sema::types::Type::Char)
                            ) {
                                let buf = self.next_tmp();
                                let _ = writeln!(self.out, "  {buf} = alloca [2 x i8]");
                                let c8 = self.next_tmp();
                                let _ = writeln!(self.out, "  {c8} = trunc {vt} {vr} to i8");
                                let p0 = self.next_tmp();
                                let _ = writeln!(
                                    self.out,
                                    "  {p0} = getelementptr inbounds [2 x i8], ptr {buf}, i64 0, i64 0"
                                );
                                let _ = writeln!(self.out, "  store i8 {c8}, ptr {p0}");
                                let p1 = self.next_tmp();
                                let _ = writeln!(
                                    self.out,
                                    "  {p1} = getelementptr inbounds [2 x i8], ptr {buf}, i64 0, i64 1"
                                );
                                let _ = writeln!(self.out, "  store i8 0, ptr {p1}");
                                (buf, "0")
                            } else if vt == "i1" {
                                let p = self.next_tmp();
                                let _ = writeln!(self.out, "  {p} = call ptr @zev_fmt_bool(i1 {vr})");
                                (p, "1")
                            } else if matches!(vt.as_str(), "double" | "float" | "half" | "bfloat") {
                                let dv = if vt != "double" {
                                    let tmp = self.next_tmp();
                                    let _ = writeln!(self.out, "  {tmp} = fpext {vt} {vr} to double");
                                    tmp
                                } else {
                                    vr
                                };
                                let p = self.next_tmp();
                                let _ = writeln!(self.out, "  {p} = call ptr @zev_fmt_f64(double {dv})");
                                (p, "1")
                            } else if self.expr_is_unsigned(e) {
                                let uv = if vt == "i64" {
                                    vr
                                } else {
                                    let tmp = self.next_tmp();
                                    let _ = writeln!(self.out, "  {tmp} = zext {vt} {vr} to i64");
                                    tmp
                                };
                                let p = self.next_tmp();
                                let _ = writeln!(self.out, "  {p} = call ptr @zev_fmt_u64(i64 {uv})");
                                (p, "1")
                            } else {
                                let iv = self.coerce(&vr, &vt, "i64");
                                let p = self.next_tmp();
                                let _ = writeln!(self.out, "  {p} = call ptr @zev_fmt_i64(i64 {iv})");
                                (p, "1")
                            }
                        }
                    };
                    let p_slot = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {p_slot} = getelementptr inbounds [{n} x ptr], ptr {parts_arr}, i64 0, i64 {idx}"
                    );
                    let _ = writeln!(self.out, "  store ptr {str_ptr}, ptr {p_slot}");
                    let o_slot = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {o_slot} = getelementptr inbounds [{n} x i8], ptr {owned_arr}, i64 0, i64 {idx}"
                    );
                    let _ = writeln!(self.out, "  store i8 {is_owned}, ptr {o_slot}");
                }
                let joined = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {joined} = call ptr @zev_fmt_join(i32 {n}, ptr {parts_arr}, ptr {owned_arr})"
                );
                Ok((joined, "ptr".to_string()))
            }
            Expr::SelfVal => {
                let (ptr, ty) = self
                    .vars
                    .get("self")
                    .cloned()
                    .ok_or_else(|| "self used outside impl in LLVM IR".to_string())?;
                let r = self.next_tmp();
                let _ = writeln!(self.out, "  {r} = load {ty}, ptr {ptr}");
                if self.mut_vars.contains("self")
                    && let Some(tname) = &self.current_impl_type {
                        let sty = format!("%struct.{tname}");
                        let deref = self.next_tmp();
                        let _ = writeln!(self.out, "  {deref} = load {sty}, ptr {r}");
                        return Ok((deref, sty));
                    }
                Ok((r, ty))
            }
            Expr::Ident(n) => {
                if n == "None" && !self.vars.contains_key("None") {
                    return Ok(self.pack_option_enum("0", "0", "i64", false));
                }
                if !self.vars.contains_key(n) {
                    if let Some(c) = self.constants.get(n).cloned() {
                        return Ok(c);
                    }
                    if self.fn_sigs.contains_key(n) {
                        let ir = self
                            .bare_fn_targets
                            .get(n)
                            .cloned()
                            .unwrap_or_else(|| n.clone());
                        return Ok((format!("@{ir}"), "ptr".to_string()));
                    }
                }
                let (ptr, ty) = self
                    .vars
                    .get(n)
                    .cloned()
                    .ok_or_else(|| format!("unknown identifier `{n}` in LLVM IR"))?;
                let r = self.next_tmp();
                let _ = writeln!(self.out, "  {r} = load {ty}, ptr {ptr}");
                if self.mut_vars.contains(n) && ty == "ptr" {
                    if let Some(inner_ty) = self.mut_var_types.get(n).cloned() {
                        let deref = self.next_tmp();
                        let _ = writeln!(self.out, "  {deref} = load {inner_ty}, ptr {r}");
                        return Ok((deref, inner_ty));
                    }
                    return Ok((r, ty));
                }
                Ok((r, ty))
            }
            Expr::Index { obj, index } => {
                if let Expr::Range {
                    start,
                    end,
                    inclusive,
                } = index.as_ref()
                {
                    let elem_ty = self
                        .infer_slice_elem_expr(obj)
                        .unwrap_or_else(|| "i8".to_string());
                    let (sr, _) = self.emit_expr(obj)?;
                    let sptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {sptr} = extractvalue {{ ptr, i64 }} {sr}, 0");
                    let (st_r, st_t) = self.emit_expr(start)?;
                    let st_64 = self.coerce(&st_r, &st_t, "i64");
                    let (en_r, en_t) = self.emit_expr(end)?;
                    let mut en_64 = self.coerce(&en_r, &en_t, "i64");
                    if *inclusive {
                        let is_max = self.next_tmp();
                        let _ = writeln!(self.out, "  {is_max} = icmp eq i64 {en_64}, 9223372036854775807");
                        self.emit_trap_if(&is_max, true, "rng_ov");
                        let inc = self.next_tmp();
                        let _ = writeln!(self.out, "  {inc} = add i64 {en_64}, 1");
                        en_64 = inc;
                    }
                    self.emit_slice_range_check(&sr, &st_64, &en_64);
                    let new_ptr = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {new_ptr} = getelementptr inbounds {elem_ty}, ptr {sptr}, i64 {st_64}"
                    );
                    let new_len = self.next_tmp();
                    let _ = writeln!(self.out, "  {new_len} = sub i64 {en_64}, {st_64}");
                    let s1 = self.emit_pack_slice(&new_ptr, &new_len);
                    return Ok((s1, super::constants::LLVM_SLICE.to_string()));
                }
                let (sr, st) = self.emit_expr(obj)?;
                let (ir, it) = self.emit_expr(index)?;
                let i64_reg = self.coerce(&ir, &it, "i64");
                if st.starts_with('[') && st.ends_with(']') {
                    let inner_a = &st[1..st.len() - 1];
                    let (n_str, elem_part) = inner_a.split_once(" x ").unwrap_or(("1", "i64"));
                    let arr_len: i64 = n_str.trim().parse().unwrap_or(1);
                    let elem_ty = elem_part.trim().to_string();
                    let neg = self.next_tmp();
                    let _ = writeln!(self.out, "  {neg} = icmp slt i64 {i64_reg}, 0");
                    self.emit_trap_if(&neg, true, "arr_oob");
                    let oob = self.next_tmp();
                    let _ = writeln!(self.out, "  {oob} = icmp sge i64 {i64_reg}, {arr_len}");
                    self.emit_trap_if(&oob, true, "arr_oob");
                    let tmp = self.next_tmp();
                    let _ = writeln!(self.out, "  {tmp} = alloca {st}");
                    let _ = writeln!(self.out, "  store {st} {sr}, ptr {tmp}");
                    let gep = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {gep} = getelementptr inbounds {st}, ptr {tmp}, i64 0, i64 {i64_reg}"
                    );
                    let val = self.next_tmp();
                    let _ = writeln!(self.out, "  {val} = load {elem_ty}, ptr {gep}");
                    return Ok((val, elem_ty));
                }
                if st.starts_with('<') && st.ends_with('>') {
                    let inner_v = st.trim_start_matches('<').trim_end_matches('>');
                    let (lanes_str, elem_part) = inner_v.split_once(" x ").unwrap_or(("4", "float"));
                    let lanes: i64 = lanes_str.trim().parse().unwrap_or(4);
                    let elem_ty = elem_part.trim().to_string();
                    let neg = self.next_tmp();
                    let _ = writeln!(self.out, "  {neg} = icmp slt i64 {i64_reg}, 0");
                    self.emit_trap_if(&neg, true, "simd_oob");
                    let oob = self.next_tmp();
                    let _ = writeln!(self.out, "  {oob} = icmp sge i64 {i64_reg}, {lanes}");
                    self.emit_trap_if(&oob, true, "simd_oob");
                    let ext = self.next_tmp();
                    let _ = writeln!(self.out, "  {ext} = extractelement {st} {sr}, {it} {ir}");
                    return Ok((ext, elem_ty));
                }
                if st == "{ ptr, i64, i64, i64 }" {
                    let elem_ty = match obj.as_ref() {
                        Expr::Ident(vn) => self
                            .var_type_exprs
                            .get(vn)
                            .and_then(|te| match te {
                                TypeExpr::Named { args, .. } => args.first().and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                    _ => None,
                                }),
                                _ => None,
                            })
                            .unwrap_or_else(|| "i32".to_string()),
                        _ => "i32".to_string(),
                    };
                    let tlen = self.next_tmp();
                    let _ = writeln!(self.out, "  {tlen} = extractvalue {{ ptr, i64, i64, i64 }} {sr}, 3");
                    let neg = self.next_tmp();
                    let _ = writeln!(self.out, "  {neg} = icmp slt i64 {i64_reg}, 0");
                    self.emit_trap_if(&neg, true, "tensor_oob");
                    let oob = self.next_tmp();
                    let _ = writeln!(self.out, "  {oob} = icmp sge i64 {i64_reg}, {tlen}");
                    self.emit_trap_if(&oob, true, "tensor_oob");
                    let sptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {sptr} = extractvalue {{ ptr, i64, i64, i64 }} {sr}, 0");
                    let gep = self.next_tmp();
                    let _ = writeln!(self.out, "  {gep} = getelementptr inbounds {elem_ty}, ptr {sptr}, i64 {i64_reg}");
                    let val = self.next_tmp();
                    let _ = writeln!(self.out, "  {val} = load {elem_ty}, ptr {gep}");
                    return Ok((val, elem_ty));
                }
                if st == "ptr" {
                    let elem_ty = self.infer_ptr_elem(obj);
                    let gep = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {gep} = getelementptr inbounds {elem_ty}, ptr {sr}, i64 {i64_reg}"
                    );
                    let val = self.next_tmp();
                    let _ = writeln!(self.out, "  {val} = load {elem_ty}, ptr {gep}");
                    return Ok((val, elem_ty));
                }
                if let Some(elem_ty) = self.vec_elem_llvm_ty(&st) {
                    self.emit_vec_bounds_check(&sr, &st, &i64_reg);
                    let vptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {vptr} = extractvalue {st} {sr}, 0");
                    let gep = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {gep} = getelementptr inbounds {elem_ty}, ptr {vptr}, i64 {i64_reg}"
                    );
                    let val = self.next_tmp();
                    let _ = writeln!(self.out, "  {val} = load {elem_ty}, ptr {gep}");
                    return Ok((val, elem_ty));
                }
                self.emit_slice_bounds_check(&sr, &i64_reg);
                let elem_ty = self
                    .infer_slice_elem_expr(obj)
                    .unwrap_or_else(|| "i32".to_string());
                let sptr = self.next_tmp();
                let _ = writeln!(self.out, "  {sptr} = extractvalue {{ ptr, i64 }} {sr}, 0");
                let gep = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {gep} = getelementptr inbounds {elem_ty}, ptr {sptr}, i64 {i64_reg}"
                );
                let val = self.next_tmp();
                let _ = writeln!(self.out, "  {val} = load {elem_ty}, ptr {gep}");
                Ok((val, elem_ty))
            }
            Expr::Cast { expr: inner, ty } => {
                let is_uns = self.expr_is_unsigned(inner) || Self::is_unsigned_ty(ty);
                let (r, from) = self.emit_expr(inner)?;
                let to = self.llvm_ty(ty);
                let src_uns = self.expr_is_unsigned(inner);
                let use_uns = if matches!(to.as_str(), "float" | "double" | "half")
                    || matches!(from.as_str(), "i8" | "i16" | "i32" | "i64")
                        && matches!(to.as_str(), "i64" | "i32")
                {
                    src_uns
                } else {
                    is_uns
                };
                Ok((self.coerce_signedness(&r, &from, &to, use_uns), to))
            }
            Expr::StructLit { name, fields, .. } => {
                let fdefs = self
                    .structs
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("unknown struct `{name}` in LLVM IR"))?;
                let sty = format!("%struct.{name}");
                let mut cur = "undef".to_string();
                for (fname, fval) in fields {
                    if let Some((idx, (_, fty))) =
                        fdefs.iter().enumerate().find(|(_, (n, _))| n == fname)
                    {
                        let (vr, vt) = self.emit_expr(fval)?;
                        let coerced = self.coerce(&vr, &vt, fty);
                        let next = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {next} = insertvalue {sty} {cur}, {fty} {coerced}, {idx}"
                        );
                        cur = next;
                    }
                }
                Ok((cur, sty))
            }
            Expr::Field { obj, name } => {
                if let Expr::Ident(ename) = obj.as_ref()
                    && let Some(vinfo) = self
                        .enums
                        .get(ename)
                        .and_then(|vs| vs.iter().find(|v| v.name == *name))
                        .cloned()
                    {
                        let ety = format!("%enum.{ename}");
                        let res = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {res} = insertvalue {ety} zeroinitializer, i32 {}, 0",
                            vinfo.tag
                        );
                        return Ok((res, ety));
                    }
                let (or, ot) = self.emit_expr(obj)?;
                if let Ok(idx) = name.parse::<usize>()
                    && ot.starts_with('{') {
                        let parts: Vec<&str> = ot
                            .trim_start_matches('{')
                            .trim_end_matches('}')
                            .split(',')
                            .map(|s| s.trim())
                            .collect();
                        if let Some(fty) = parts.get(idx) {
                            let res = self.next_tmp();
                            let _ = writeln!(self.out, "  {res} = extractvalue {ot} {or}, {idx}");
                            return Ok((res, (*fty).to_string()));
                        }
                    }
                if ot == "{ ptr, i64, i64, i64 }" {
                    let idx = match name.as_str() {
                        "rows" => Some(1),
                        "cols" => Some(2),
                        "len" => Some(3),
                        _ => None,
                    };
                    if let Some(i) = idx {
                        let res = self.next_tmp();
                        let _ = writeln!(self.out, "  {res} = extractvalue {{ ptr, i64, i64, i64 }} {or}, {i}");
                        return Ok((res, "i64".to_string()));
                    }
                }
                if ot == "{ ptr, i64 }" {
                    if name == "ptr" {
                        let res = self.next_tmp();
                        let _ = writeln!(self.out, "  {res} = extractvalue {{ ptr, i64 }} {or}, 0");
                        return Ok((res, "ptr".to_string()));
                    }
                    if name == "len" {
                        let res = self.next_tmp();
                        let _ = writeln!(self.out, "  {res} = extractvalue {{ ptr, i64 }} {or}, 1");
                        return Ok((res, "i64".to_string()));
                    }
                }
                if let Some(sname) = ot.strip_prefix("%struct.")
                    && let Some(fdefs) = self.structs.get(sname).cloned()
                        && let Some((idx, (_, fty))) =
                            fdefs.iter().enumerate().find(|(_, (n, _))| n == name)
                        {
                            let res = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {res} = extractvalue {ot} {or}, {idx}"
                            );
                            return Ok((res, fty.clone()));
                        }
                Err(format!("unsupported field `{name}` on `{ot}` in LLVM IR"))
            }
            Expr::Unary { op, expr: inner } => {
                let (r, ty) = self.emit_expr(inner)?;
                let res = self.next_tmp();
                if op == "-" {
                    let is_float_ty = matches!(ty.as_str(), "half" | "bfloat" | "float" | "double")
                        || (ty.starts_with('<') && (ty.contains("float") || ty.contains("double") || ty.contains("half") || ty.contains("bfloat")));
                    if is_float_ty {
                        let _ = writeln!(self.out, "  {res} = fneg {ty} {r}");
                        return Ok((res, ty));
                    }
                    if self.overflow_checks
                        && let Some(min_lit) = match ty.as_str() {
                            "i8" => Some("-128"),
                            "i16" => Some("-32768"),
                            "i32" => Some("-2147483648"),
                            "i64" => Some("-9223372036854775808"),
                            _ => None,
                        } {
                            let is_min = self.next_tmp();
                            let _ = writeln!(self.out, "  {is_min} = icmp eq {ty} {r}, {min_lit}");
                            self.emit_trap_if(&is_min, true, "ov");
                        }
                    let zero = if ty.starts_with('<') { "zeroinitializer" } else { "0" };
                    let _ = writeln!(self.out, "  {res} = sub {ty} {zero}, {r}");
                    Ok((res, ty))
                } else if op == "~" {
                    let _ = writeln!(self.out, "  {res} = xor {ty} {r}, -1");
                    Ok((res, ty))
                } else if op == "not" || op == "!" {
                    let b = self.coerce(&r, &ty, "i1");
                    let _ = writeln!(self.out, "  {res} = xor i1 {b}, true");
                    Ok((res, "i1".to_string()))
                } else {
                    Ok((r, ty))
                }
            }
            Expr::Binary { left, op, right } => {
                if op == "and" || op == "or" {
                    let (lr, lt) = self.emit_expr(left)?;
                    let lb = self.coerce(&lr, &lt, "i1");
                    let lhs_lbl = self.current_lbl.clone();
                    let rhs_lbl = self.next_lbl("sc_rhs");
                    let done_lbl = self.next_lbl("sc_done");
                    if op == "and" {
                        let _ = writeln!(self.out, "  br i1 {lb}, label %{rhs_lbl}, label %{done_lbl}");
                    } else {
                        let _ = writeln!(self.out, "  br i1 {lb}, label %{done_lbl}, label %{rhs_lbl}");
                    }
                    self.emit_lbl(&rhs_lbl);
                    let (rr, rt) = self.emit_expr(right)?;
                    let rb = self.coerce(&rr, &rt, "i1");
                    let rhs_end = self.current_lbl.clone();
                    let _ = writeln!(self.out, "  br label %{done_lbl}");
                    self.emit_lbl(&done_lbl);
                    let res = self.next_tmp();
                    let short_val = if op == "and" { "false" } else { "true" };
                    let _ = writeln!(
                        self.out,
                        "  {res} = phi i1 [ {short_val}, %{lhs_lbl} ], [ {rb}, %{rhs_end} ]"
                    );
                    return Ok((res, "i1".to_string()));
                }
                let (lr, lt) = self.emit_expr(left)?;
                let (rr, rt) = self.emit_expr(right)?;
                if (op == "==" || op == "!=")
                    && matches!(
                        (lt.as_str(), rt.as_str()),
                        ("{ ptr, i64 }", "ptr")
                            | ("ptr", "{ ptr, i64 }")
                            | ("%struct.String", "ptr")
                            | ("ptr", "%struct.String")
                            | ("%struct.String", "%struct.String")
                    )
                {
                    let (lhs_ptr, lhs_len, rhs_ptr, rhs_len) = match (lt.as_str(), rt.as_str()) {
                        ("{ ptr, i64 }", "ptr") => {
                            let sp = self.next_tmp();
                            let _ = writeln!(self.out, "  {sp} = extractvalue {{ ptr, i64 }} {lr}, 0");
                            let sl = self.next_tmp();
                            let _ = writeln!(self.out, "  {sl} = extractvalue {{ ptr, i64 }} {lr}, 1");
                            let dl = self.next_tmp();
                            let _ = writeln!(self.out, "  {dl} = call i64 @strlen(ptr {rr})");
                            (sp, sl, rr.clone(), dl)
                        }
                        ("ptr", "{ ptr, i64 }") => {
                            let sp = self.next_tmp();
                            let _ = writeln!(self.out, "  {sp} = extractvalue {{ ptr, i64 }} {rr}, 0");
                            let sl = self.next_tmp();
                            let _ = writeln!(self.out, "  {sl} = extractvalue {{ ptr, i64 }} {rr}, 1");
                            let dl = self.next_tmp();
                            let _ = writeln!(self.out, "  {dl} = call i64 @strlen(ptr {lr})");
                            (sp, sl, lr.clone(), dl)
                        }
                        ("%struct.String", "ptr") => {
                            let sp = self.next_tmp();
                            let _ = writeln!(self.out, "  {sp} = extractvalue %struct.String {lr}, 0");
                            let sl = self.next_tmp();
                            let _ = writeln!(self.out, "  {sl} = extractvalue %struct.String {lr}, 1");
                            let dl = self.next_tmp();
                            let _ = writeln!(self.out, "  {dl} = call i64 @strlen(ptr {rr})");
                            (sp, sl, rr.clone(), dl)
                        }
                        ("ptr", "%struct.String") => {
                            let sp = self.next_tmp();
                            let _ = writeln!(self.out, "  {sp} = extractvalue %struct.String {rr}, 0");
                            let sl = self.next_tmp();
                            let _ = writeln!(self.out, "  {sl} = extractvalue %struct.String {rr}, 1");
                            let dl = self.next_tmp();
                            let _ = writeln!(self.out, "  {dl} = call i64 @strlen(ptr {lr})");
                            (sp, sl, lr.clone(), dl)
                        }
                        ("%struct.String", "%struct.String") => {
                            let sp1 = self.next_tmp();
                            let _ = writeln!(self.out, "  {sp1} = extractvalue %struct.String {lr}, 0");
                            let sl1 = self.next_tmp();
                            let _ = writeln!(self.out, "  {sl1} = extractvalue %struct.String {lr}, 1");
                            let sp2 = self.next_tmp();
                            let _ = writeln!(self.out, "  {sp2} = extractvalue %struct.String {rr}, 0");
                            let sl2 = self.next_tmp();
                            let _ = writeln!(self.out, "  {sl2} = extractvalue %struct.String {rr}, 1");
                            (sp1, sl1, sp2, sl2)
                        }
                        _ => unreachable!(),
                    };
                    let len_eq = self.next_tmp();
                    let _ = writeln!(self.out, "  {len_eq} = icmp eq i64 {lhs_len}, {rhs_len}");
                    let cmp_lbl = self.next_lbl("streq_cmp");
                    let done_lbl = self.next_lbl("streq_done");
                    let entry_lbl = self.current_lbl.clone();
                    let _ = writeln!(
                        self.out,
                        "  br i1 {len_eq}, label %{cmp_lbl}, label %{done_lbl}"
                    );
                    self.emit_lbl(&cmp_lbl);
                    let mc = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {mc} = call i32 @memcmp(ptr {lhs_ptr}, ptr {rhs_ptr}, i64 {lhs_len})"
                    );
                    let mceq = self.next_tmp();
                    let _ = writeln!(self.out, "  {mceq} = icmp eq i32 {mc}, 0");
                    let _ = writeln!(self.out, "  br label %{done_lbl}");
                    self.emit_lbl(&done_lbl);
                    let phi = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {phi} = phi i1 [ false, %{entry_lbl} ], [ {mceq}, %{cmp_lbl} ]"
                    );
                    if op == "!=" {
                        let inv = self.next_tmp();
                        let _ = writeln!(self.out, "  {inv} = xor i1 {phi}, true");
                        return Ok((inv, "i1".to_string()));
                    }
                    return Ok((phi, "i1".to_string()));
                }
                if lt.starts_with('<') && lt == rt {
                    let is_vec_float = lt.contains("float") || lt.contains("double");
                    let is_vec_uns = !is_vec_float
                        && (self.expr_is_unsigned(left) || self.expr_is_unsigned(right));
                    let vop = match (op.as_str(), is_vec_float) {
                        ("+", true) => "fadd",
                        ("-", true) => "fsub",
                        ("*", true) => "fmul",
                        ("/", true) => "fdiv",
                        ("+", false) => "add",
                        ("-", false) => "sub",
                        ("*", false) => "mul",
                        ("/", false) => if is_vec_uns { "udiv" } else { "sdiv" },
                        _ => return Err(format!("unsupported vector op `{op}` in LLVM IR")),
                    };
                    let res = self.next_tmp();
                    let _ = writeln!(self.out, "  {res} = {vop} {lt} {lr}, {rr}");
                    return Ok((res, lt));
                }
                let is_float = matches!(lt.as_str(), "double" | "float" | "half" | "bfloat")
                    || matches!(rt.as_str(), "double" | "float" | "half" | "bfloat");
                let left_uns = self.expr_is_unsigned(left);
                let right_uns = self.expr_is_unsigned(right);
                let is_unsigned = left_uns || right_uns;
                let int_rank = |t: &str| -> u8 {
                    match t {
                        "i128" => 5,
                        "i64" => 4,
                        "i32" => 3,
                        "i16" => 2,
                        "i8" => 1,
                        _ => 0,
                    }
                };
                let common = if is_float {
                    if lt == "double" || rt == "double" {
                        "double"
                    } else if lt == "float" || rt == "float" {
                        "float"
                    } else if lt == "bfloat" || rt == "bfloat" {
                        "bfloat"
                    } else {
                        "half"
                    }
                } else if int_rank(&rt) > int_rank(&lt) {
                    &rt
                } else {
                    &lt
                };
                let l = self.coerce_signedness(&lr, &lt, common, left_uns);
                let r = self.coerce_signedness(&rr, &rt, common, right_uns);
                let res = self.next_tmp();
                if is_float {
                    match op.as_str() {
                        "+" => {
                            let _ = writeln!(self.out, "  {res} = fadd {common} {l}, {r}");
                            return Ok((res, common.to_string()));
                        }
                        "-" => {
                            let _ = writeln!(self.out, "  {res} = fsub {common} {l}, {r}");
                            return Ok((res, common.to_string()));
                        }
                        "*" => {
                            let _ = writeln!(self.out, "  {res} = fmul {common} {l}, {r}");
                            return Ok((res, common.to_string()));
                        }
                        "/" => {
                            let _ = writeln!(self.out, "  {res} = fdiv {common} {l}, {r}");
                            return Ok((res, common.to_string()));
                        }
                        "==" | "!=" | "<" | "<=" | ">" | ">=" => {
                            let pred = match op.as_str() {
                                "==" => "oeq",
                                "!=" => "one",
                                "<" => "olt",
                                "<=" => "ole",
                                ">" => "ogt",
                                ">=" => "oge",
                                _ => unreachable!(),
                            };
                            let _ = writeln!(self.out, "  {res} = fcmp {pred} {common} {l}, {r}");
                            return Ok((res, "i1".to_string()));
                        }
                        _ => return Err(format!("unsupported float op `{op}` in LLVM IR")),
                    }
                }
                match op.as_str() {
                    "+" | "-" | "*" | "/" | "%" => {
                        let out_reg = self.emit_checked_int_op(op, common, &l, &r, is_unsigned)?;
                        Ok((out_reg, common.to_string()))
                    }
                    "^" => {
                        let _ = writeln!(self.out, "  {res} = xor {common} {l}, {r}");
                        Ok((res, common.to_string()))
                    }
                    "<<" => {
                        let _ = writeln!(self.out, "  {res} = shl {common} {l}, {r}");
                        Ok((res, common.to_string()))
                    }
                    ">>" => {
                        let op_name = if is_unsigned { "lshr" } else { "ashr" };
                        let _ = writeln!(self.out, "  {res} = {op_name} {common} {l}, {r}");
                        Ok((res, common.to_string()))
                    }
                    "&" => {
                        let _ = writeln!(self.out, "  {res} = and {common} {l}, {r}");
                        Ok((res, common.to_string()))
                    }
                    "|" => {
                        let _ = writeln!(self.out, "  {res} = or {common} {l}, {r}");
                        Ok((res, common.to_string()))
                    }
                    "==" | "!=" | "<" | "<=" | ">" | ">=" => {
                        let pred = match (op.as_str(), is_unsigned) {
                            ("==", _) => "eq",
                            ("!=", _) => "ne",
                            ("<", true) => "ult",
                            ("<", false) => "slt",
                            ("<=", true) => "ule",
                            ("<=", false) => "sle",
                            (">", true) => "ugt",
                            (">", false) => "sgt",
                            (">=", true) => "uge",
                            (">=", false) => "sge",
                            _ => unreachable!(),
                        };
                        let _ = writeln!(self.out, "  {res} = icmp {pred} {common} {l}, {r}");
                        Ok((res, "i1".to_string()))
                    }
                    "and" => {
                        let _ = writeln!(self.out, "  {res} = and i1 {l}, {r}");
                        Ok((res, "i1".to_string()))
                    }
                    "or" => {
                        let _ = writeln!(self.out, "  {res} = or i1 {l}, {r}");
                        Ok((res, "i1".to_string()))
                    }
                    _ => Err(format!("unsupported binary op `{op}` in LLVM IR")),
                }
            }
            Expr::Call { callee, type_args, args } => self.emit_call_expr(callee, type_args, args),
            Expr::Closure { params, ret, body } => self.emit_closure_expr(params, ret.as_ref(), body),
            Expr::Match { scrutinee, arms } => {
                let (val_opt, _) = self.emit_match(scrutinee, arms, "void", true)?;
                Ok(val_opt.unwrap_or_else(|| ("0".to_string(), "i64".to_string())))
            }
            Expr::Block(b) => {
                let (val_opt, _) = self.emit_block_expr(b, "void")?;
                Ok(val_opt.unwrap_or_else(|| ("0".to_string(), "i64".to_string())))
            }
            Expr::If {
                cond,
                then_block,
                else_expr,
            } => self.emit_if_expr(cond, then_block, else_expr.as_deref()),
            Expr::Try(inner) => {
                let ok_ty = match inner.as_ref() {
                    Expr::Call { callee, type_args, .. } => match callee.as_ref() {
                        Expr::Ident(fname) if fname == "try_cast" => type_args
                            .first()
                            .and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                _ => None,
                            })
                            .unwrap_or_else(|| "i64".to_string()),
                        Expr::GenericRef { name, args: gargs, .. } if name == "try_cast" => gargs
                            .first()
                            .and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                _ => None,
                            })
                            .unwrap_or_else(|| "i64".to_string()),
                        Expr::Ident(fname) => match self.fn_ret_type_exprs.get(fname) {
                            Some(TypeExpr::ErrorUnion { ok, .. }) => self.llvm_ty(ok),
                            _ => "i64".to_string(),
                        },
                        Expr::Field { obj: fobj, name: mname } => {
                            let mod_ret = if let Expr::Ident(mname_ns) = fobj.as_ref() {
                                let mangled = format!("__zev_mod_{mname_ns}__{mname}");
                                self.fn_ret_type_exprs.get(&mangled).and_then(|te| match te {
                                    TypeExpr::ErrorUnion { ok, .. } => Some(self.llvm_ty(ok)),
                                    _ => None,
                                })
                            } else {
                                None
                            };
                            if let Some(mty) = mod_ret {
                                mty
                            } else {
                                let direct = if let Expr::Ident(tname) = fobj.as_ref() {
                                    self.impl_methods.get(&(tname.clone(), mname.clone()))
                                } else {
                                    None
                                };
                                let found = direct.or_else(|| {
                                    self.impl_methods
                                        .iter()
                                        .find(|((_, mn), _)| mn == mname)
                                        .map(|(_, info)| info)
                                });
                                match found {
                                    Some(info) => match &info.ret_type_expr {
                                        Some(TypeExpr::ErrorUnion { ok, .. }) => self.llvm_ty(ok),
                                        _ => info.ret_ty.clone(),
                                    },
                                    None => "i64".to_string(),
                                }
                            }
                        }
                        _ => "i64".to_string(),
                    },
                    Expr::Ident(vname) => match self.var_type_exprs.get(vname) {
                        Some(TypeExpr::ErrorUnion { ok, .. }) => self.llvm_ty(ok),
                        _ => "i64".to_string(),
                    },
                    _ => "i64".to_string(),
                };
                let (res_reg, res_ty) = self.emit_expr(inner)?;
                let is_option = matches!(
                    self.sema_expr_type(inner),
                    Some(zev_sema::types::Type::Option(_))
                ) || res_ty == "%enum.Option"
                    || res_ty.starts_with("{ i32, [");
                if is_option {
                    let opt_ok_ty = if let Some(zev_sema::types::Type::Option(inner_t)) =
                        self.sema_expr_type(inner)
                        && let Some(lt) = self.sema_type_to_llvm(inner_t)
                    {
                        lt
                    } else {
                        ok_ty.clone()
                    };
                    let tmp = self.next_tmp();
                    let _ = writeln!(self.out, "  {tmp} = alloca {res_ty}");
                    let _ = writeln!(self.out, "  store {res_ty} {res_reg}, ptr {tmp}");
                    let tag = self.next_tmp();
                    let _ = writeln!(self.out, "  {tag} = extractvalue {res_ty} {res_reg}, 0");
                    let is_none = self.next_tmp();
                    let _ = writeln!(self.out, "  {is_none} = icmp eq i32 {tag}, 1");
                    let err_lbl = self.next_lbl("opt_none");
                    let ok_lbl = self.next_lbl("opt_some");
                    let _ = writeln!(
                        self.out,
                        "  br i1 {is_none}, label %{err_lbl}, label %{ok_lbl}"
                    );
                    self.emit_lbl(&err_lbl);
                    let fn_ret_opt = self
                        .current_ret_type_expr
                        .as_ref()
                        .map(|t| self.llvm_ty(t))
                        .unwrap_or_else(|| res_ty.clone());
                    let ret_tmp = self.next_tmp();
                    let _ = writeln!(self.out, "  {ret_tmp} = alloca {fn_ret_opt}");
                    let _ = writeln!(self.out, "  store {fn_ret_opt} zeroinitializer, ptr {ret_tmp}");
                    let rt_tag = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {rt_tag} = getelementptr inbounds {fn_ret_opt}, ptr {ret_tmp}, i32 0, i32 0"
                    );
                    let _ = writeln!(self.out, "  store i32 1, ptr {rt_tag}");
                    let r_val = self.next_tmp();
                    let _ = writeln!(self.out, "  {r_val} = load {fn_ret_opt}, ptr {ret_tmp}");
                    self.emit_ensures_checks(&r_val, &fn_ret_opt)?;
                    self.emit_all_defers(&fn_ret_opt)?;
                    let _ = writeln!(self.out, "  ret {fn_ret_opt} {r_val}");
                    self.emit_lbl(&ok_lbl);
                    if opt_ok_ty == "void" {
                        return Ok(("0".to_string(), "void".to_string()));
                    }
                    let pay_ptr = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {pay_ptr} = getelementptr inbounds {res_ty}, ptr {tmp}, i32 0, i32 1"
                    );
                    let ok_val = self.next_tmp();
                    let _ = writeln!(self.out, "  {ok_val} = load {opt_ok_ty}, ptr {pay_ptr}");
                    return Ok((ok_val, opt_ok_ty));
                }
                if !res_ty.starts_with("{ i1, [") {
                    return Ok((res_reg, res_ty));
                }
                let tmp = self.next_tmp();
                let _ = writeln!(self.out, "  {tmp} = alloca {res_ty}");
                let _ = writeln!(self.out, "  store {res_ty} {res_reg}, ptr {tmp}");
                let tag = self.next_tmp();
                let _ = writeln!(self.out, "  {tag} = extractvalue {res_ty} {res_reg}, 0");
                let err_lbl = self.next_lbl("try_err");
                let ok_lbl = self.next_lbl("try_ok");
                let _ = writeln!(
                    self.out,
                    "  br i1 {tag}, label %{err_lbl}, label %{ok_lbl}"
                );
                self.emit_lbl(&err_lbl);
                let fn_ret_eu = self
                    .current_ret_type_expr
                    .as_ref()
                    .map(|t| self.llvm_ty(t))
                    .unwrap_or_else(|| res_ty.clone());
                if fn_ret_eu == res_ty {
                    self.emit_ensures_checks(&res_reg, &fn_ret_eu)?;
                    self.emit_all_defers(&fn_ret_eu)?;
                    let _ = writeln!(self.out, "  ret {res_ty} {res_reg}");
                } else {
                    let err_ty = match &self.current_ret_type_expr {
                        Some(TypeExpr::ErrorUnion { err, .. }) => self.llvm_ty(err),
                        _ => "i64".to_string(),
                    };
                    let try_conv = self
                        .sema_try_conversions
                        .get(&((expr as *const Expr) as usize))
                        .cloned();
                    let inner_err_ty = if try_conv.is_some()
                        && let Some(zev_sema::types::Type::ErrorUnion { err, .. }) =
                            self.sema_expr_type(inner)
                        && let Some(lt) = self.sema_type_to_llvm(err)
                    {
                        lt
                    } else {
                        err_ty.clone()
                    };
                    let ep_in = self.next_tmp();
                    let _ = writeln!(self.out, "  {ep_in} = getelementptr inbounds {res_ty}, ptr {tmp}, i32 0, i32 1");
                    let ev = self.next_tmp();
                    let _ = writeln!(self.out, "  {ev} = load {inner_err_ty}, ptr {ep_in}");
                    let final_ev = if let Some(conv_fn) = try_conv {
                        let conv_reg = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {conv_reg} = call {err_ty} @{conv_fn}({inner_err_ty} {ev})"
                        );
                        conv_reg
                    } else {
                        ev
                    };
                    let ret_tmp = self.next_tmp();
                    let _ = writeln!(self.out, "  {ret_tmp} = alloca {fn_ret_eu}");
                    let _ = writeln!(self.out, "  store {fn_ret_eu} zeroinitializer, ptr {ret_tmp}");
                    let rt_tag = self.next_tmp();
                    let _ = writeln!(self.out, "  {rt_tag} = getelementptr inbounds {fn_ret_eu}, ptr {ret_tmp}, i32 0, i32 0");
                    let _ = writeln!(self.out, "  store i1 1, ptr {rt_tag}");
                    let rt_pay = self.next_tmp();
                    let _ = writeln!(self.out, "  {rt_pay} = getelementptr inbounds {fn_ret_eu}, ptr {ret_tmp}, i32 0, i32 1");
                    let _ = writeln!(self.out, "  store {err_ty} {final_ev}, ptr {rt_pay}");
                    let r_val = self.next_tmp();
                    let _ = writeln!(self.out, "  {r_val} = load {fn_ret_eu}, ptr {ret_tmp}");
                    self.emit_ensures_checks(&r_val, &fn_ret_eu)?;
                    self.emit_all_defers(&fn_ret_eu)?;
                    let _ = writeln!(self.out, "  ret {fn_ret_eu} {r_val}");
                }
                self.emit_lbl(&ok_lbl);
                if ok_ty == "void" {
                    return Ok(("0".to_string(), "void".to_string()));
                }
                let pay_ptr = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {pay_ptr} = getelementptr inbounds {res_ty}, ptr {tmp}, i32 0, i32 1"
                );
                let ok_val = self.next_tmp();
                let _ = writeln!(self.out, "  {ok_val} = load {ok_ty}, ptr {pay_ptr}");
                Ok((ok_val, ok_ty))
            }
            _ => Err("unsupported expression in Stage 2 LLVM IR emitter".into()),
        }
    }

    pub(super) fn emit_block_expr(
        &mut self,
        block: &Block,
        ret_ty: &str,
    ) -> Result<(Option<(String, String)>, bool), String> {
        let fn_ret = if ret_ty == "void" {
            self.current_ret_type_expr
                .as_ref()
                .map(|t| self.llvm_ty(t))
                .unwrap_or_else(|| ret_ty.to_string())
        } else {
            ret_ty.to_string()
        };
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
        let mut tail_val = None;
        let len = block.stmts.len();
        for (idx, s) in block.stmts.iter().enumerate() {
            if idx + 1 == len
                && let Stmt::Expr(tail, _) = s {
                    self.mark_expr_moved(tail);
                    tail_val = Some(self.emit_expr(tail)?);
                    break;
                }
            if self.emit_stmt(s, &fn_ret)? {
                terminated = true;
                break;
            }
        }
        let defers = self.defer_stack.pop().unwrap_or_default();
        let rfrees = self.region_frees.pop().unwrap_or_default();
        let drops = self.drop_vars.pop().unwrap_or_default();
        if !terminated {
            for d in defers.iter().rev() {
                let _ = self.emit_stmt(d, &fn_ret)?;
            }
            for (_vname, vptr, dfn, df_ptr) in drops.iter().rev() {
                self.emit_drop_if_alive(vptr, dfn, df_ptr);
            }
            for buf in rfrees.iter().rev() {
                let _ = writeln!(self.out, "  call void @free(ptr {buf})");
            }
        }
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
        Ok((tail_val, terminated))
    }

    pub(super) fn emit_if_expr(
        &mut self,
        cond: &Expr,
        then_block: &Block,
        else_expr: Option<&Expr>,
    ) -> Result<(String, String), String> {
        let (cr, ct) = self.emit_expr(cond)?;
        let cbool = self.coerce(&cr, &ct, "i1");
        let then_lbl = self.next_lbl("if_then");
        let else_lbl = self.next_lbl("if_else");
        let merge_lbl = self.next_lbl("if_merge");
        let target_else = if else_expr.is_some() {
            &else_lbl
        } else {
            &merge_lbl
        };
        let _ = writeln!(
            self.out,
            "  br i1 {cbool}, label %{then_lbl}, label %{target_else}"
        );

        self.emit_lbl(&then_lbl);
        let (then_val, then_term) = self.emit_block_expr(then_block, "void")?;
        let then_end_lbl = self.current_lbl.clone();
        if !then_term {
            let _ = writeln!(self.out, "  br label %{merge_lbl}");
        }

        let mut else_val: Option<(String, String)> = None;
        let mut else_term = false;
        let mut else_end_lbl = String::new();
        if let Some(el) = else_expr {
            self.emit_lbl(&else_lbl);
            match el {
                Expr::Block(b) => {
                    let (v, t) = self.emit_block_expr(b, "void")?;
                    else_val = v;
                    else_term = t;
                }
                _ => {
                    self.mark_expr_moved(el);
                    else_val = Some(self.emit_expr(el)?);
                }
            }
            if let (Some((tr, tt)), Some((er, et))) = (&then_val, &mut else_val) {
                if !then_term && !else_term && et != tt {
                    let coerced = self.coerce(er, et, tt);
                    *er = coerced;
                    *et = tt.clone();
                }
                let _ = tr;
            }
            else_end_lbl = self.current_lbl.clone();
            if !else_term {
                let _ = writeln!(self.out, "  br label %{merge_lbl}");
            }
        }

        if then_term && else_term {
            return Ok(("0".to_string(), "i64".to_string()));
        }
        self.emit_lbl(&merge_lbl);
        match (then_term, then_val, else_term, else_val) {
            (false, Some((tr, tt)), false, Some((er, _et))) if tt != "void" => {
                let phi = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {phi} = phi {tt} [ {tr}, %{then_end_lbl} ], [ {er}, %{else_end_lbl} ]"
                );
                Ok((phi, tt))
            }
            (false, Some((tr, tt)), true, _) => Ok((tr, tt)),
            (true, _, false, Some((er, et))) => Ok((er, et)),
            _ => Ok(("0".to_string(), "i64".to_string())),
        }
    }
}

fn format_llvm_float_literal(raw: &str) -> (String, String) {
    let no_sep: String = raw.chars().filter(|&c| c != '_').collect();
    let (body, ty) = if let Some(b) = no_sep.strip_suffix("bf16") {
        (b, "bfloat")
    } else if let Some(b) = no_sep.strip_suffix("f16") {
        (b, "half")
    } else if let Some(b) = no_sep.strip_suffix("f32") {
        (b, "float")
    } else if let Some(b) = no_sep.strip_suffix("f64") {
        (b, "double")
    } else {
        (no_sep.as_str(), "double")
    };
    let norm = if let Some(pos) = body.find(['e', 'E']) {
        let (mant, exp) = body.split_at(pos);
        if mant.contains('.') {
            if mant.ends_with('.') {
                format!("{mant}0{exp}")
            } else {
                format!("{mant}{exp}")
            }
        } else {
            format!("{mant}.0{exp}")
        }
    } else if body.contains('.') {
        if body.ends_with('.') {
            format!("{body}0")
        } else {
            body.to_string()
        }
    } else {
        format!("{body}.0")
    };
    (norm, ty.to_string())
}
