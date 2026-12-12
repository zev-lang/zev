use std::fmt::Write;

use zev_syntax::ast::*;

use super::LlvmEmitter;

impl LlvmEmitter {
    pub(super) fn emit_gpu_arg(
        &mut self,
        kernel_name: &str,
        idx: usize,
        arg: &CallArg,
    ) -> Result<Option<(String, String)>, String> {
        let is_mut = self
            .gpu_fn_params
            .get(kernel_name)
            .and_then(|ps| ps.get(idx))
            .is_some_and(|(t, _)| t == "ptr");
        if is_mut
            && let Expr::Ident(vname) = &arg.value
                && let Some((ptr, _)) = self.vars.get(vname) {
                    return Ok(Some((ptr.clone(), "ptr".to_string())));
                }
        let (r, t) = self.emit_expr(&arg.value)?;
        let expected = self
            .gpu_fn_params
            .get(kernel_name)
            .and_then(|ps| ps.get(idx))
            .map(|(et, _)| et.clone())
            .unwrap_or(t.clone());
        let c = self.coerce(&r, &t, &expected);
        Ok(Some((c, expected)))
    }

    /// Packs a value and `is_some` (`i1`) flag into `%enum.Option`.
    pub(super) fn pack_option_enum(
        &mut self,
        is_some_i1: &str,
        val: &str,
        val_ty: &str,
        is_unsigned: bool,
    ) -> (String, String) {
        let inner_sz = self.llvm_sizeof(val_ty);
        let opt_ty = if inner_sz <= 8 {
            self.ensure_option_enum()
        } else {
            let words = (inner_sz as usize).div_ceil(8);
            format!("{{ i32, [{words} x i64] }}")
        };
        let opt_ptr = self.next_tmp();
        let _ = writeln!(self.out, "  {opt_ptr} = alloca {opt_ty}");
        let _ = writeln!(self.out, "  store {opt_ty} zeroinitializer, ptr {opt_ptr}");
        let tag_val = self.next_tmp();
        let _ = writeln!(self.out, "  {tag_val} = select i1 {is_some_i1}, i32 0, i32 1");
        let tp = self.next_tmp();
        let _ = writeln!(self.out, "  {tp} = getelementptr inbounds {opt_ty}, ptr {opt_ptr}, i32 0, i32 0");
        let _ = writeln!(self.out, "  store i32 {tag_val}, ptr {tp}");
        let pp = self.next_tmp();
        let _ = writeln!(self.out, "  {pp} = getelementptr inbounds {opt_ty}, ptr {opt_ptr}, i32 0, i32 1");
        if val_ty == "i64" {
            let _ = writeln!(self.out, "  store i64 {val}, ptr {pp}");
        } else if matches!(val_ty, "i8" | "i16" | "i32") {
            let ext_op = if is_unsigned { "zext" } else { "sext" };
            let v64 = self.next_tmp();
            let _ = writeln!(self.out, "  {v64} = {ext_op} {val_ty} {val} to i64");
            let _ = writeln!(self.out, "  store i64 {v64}, ptr {pp}");
        } else {
            let _ = writeln!(self.out, "  store {val_ty} {val}, ptr {pp}");
        }
        let res = self.next_tmp();
        let _ = writeln!(self.out, "  {res} = load {opt_ty}, ptr {opt_ptr}");
        (res, opt_ty)
    }

    /// Lazily defines `%enum.Option = type { i32, [1 x i64] }` if `std/option` was not imported.
    pub(super) fn ensure_option_enum(&mut self) -> String {
        if !self.enums.contains_key("Option") {
            let _ = writeln!(self.globals, "%enum.Option = type {{ i32, [1 x i64] }}");
            self.enums.insert(
                "Option".to_string(),
                vec![
                    super::LlvmVariantInfo {
                        name: "Some".to_string(),
                        tag: 0,
                        payload_tys: vec!["i64".to_string()],
                    },
                    super::LlvmVariantInfo {
                        name: "None".to_string(),
                        tag: 1,
                        payload_tys: Vec::new(),
                    },
                ],
            );
        }
        "%enum.Option".to_string()
    }

    /// Emits runtime range-checked integer conversion `try_cast<T>(x)` returning `{ i1, [1 x i64] }`.
    pub(super) fn emit_try_cast(
        &mut self,
        dst_te: &TypeExpr,
        src_expr: &Expr,
    ) -> Result<(String, String), String> {
        let (sr, st) = self.emit_expr(src_expr)?;
        let src_uns = self.expr_is_unsigned(src_expr);
        let dst_name = match dst_te {
            TypeExpr::Named { name, .. } => name.as_str(),
            _ => "i64",
        };
        let dst_ty = self.llvm_ty(dst_te);
        let (dst_uns, dst_bits): (bool, u32) = match dst_name {
            "u8" => (true, 8),
            "u16" => (true, 16),
            "u32" => (true, 32),
            "u64" | "usize" => (true, 64),
            "i8" => (false, 8),
            "i16" => (false, 16),
            "i32" => (false, 32),
            _ => (false, 64),
        };
        let eu_ty = "{ i1, [1 x i64] }".to_string();
        let tmp = self.next_tmp();
        let _ = writeln!(self.out, "  {tmp} = alloca {eu_ty}");
        let _ = writeln!(self.out, "  store {eu_ty} zeroinitializer, ptr {tmp}");
        let tp = self.next_tmp();
        let _ = writeln!(self.out, "  {tp} = getelementptr inbounds {eu_ty}, ptr {tmp}, i32 0, i32 0");

        if st == "float" || st == "double" {
            let d_reg = if st == "float" {
                let r = self.next_tmp();
                let _ = writeln!(self.out, "  {r} = fpext float {sr} to double");
                r
            } else {
                sr.clone()
            };
            let (min_lit, max_excl_lit) = match (dst_uns, dst_bits) {
                (true, 8) => ("0.0", "256.0"),
                (true, 16) => ("0.0", "65536.0"),
                (true, 32) => ("0.0", "4294967296.0"),
                (true, _) => ("0.0", "18446744073709551616.0"),
                (false, 8) => ("-128.0", "128.0"),
                (false, 16) => ("-32768.0", "32768.0"),
                (false, 32) => ("-2147483648.0", "2147483648.0"),
                (false, _) => ("-9223372036854775808.0", "9223372036854775808.0"),
            };
            let ord = self.next_tmp();
            let _ = writeln!(self.out, "  {ord} = fcmp ord double {d_reg}, 0.0");
            let ge_min = self.next_tmp();
            let _ = writeln!(self.out, "  {ge_min} = fcmp oge double {d_reg}, {min_lit}");
            let lt_max = self.next_tmp();
            let _ = writeln!(self.out, "  {lt_max} = fcmp olt double {d_reg}, {max_excl_lit}");
            let in_rng = self.next_tmp();
            let _ = writeln!(self.out, "  {in_rng} = and i1 {ge_min}, {lt_max}");
            let fits = self.next_tmp();
            let _ = writeln!(self.out, "  {fits} = and i1 {ord}, {in_rng}");

            let ok_lbl = self.next_lbl("try_cast_ok");
            let err_lbl = self.next_lbl("try_cast_err");
            let done_lbl = self.next_lbl("try_cast_done");
            let _ = writeln!(self.out, "  br i1 {fits}, label %{ok_lbl}, label %{err_lbl}");

            let _ = writeln!(self.out, "{ok_lbl}:");
            let dst_val = self.coerce_signedness(&sr, &st, &dst_ty, dst_uns);
            let _ = writeln!(self.out, "  store i1 false, ptr {tp}");
            let pp = self.next_tmp();
            let _ = writeln!(self.out, "  {pp} = getelementptr inbounds {eu_ty}, ptr {tmp}, i32 0, i32 1");
            let _ = writeln!(self.out, "  store {dst_ty} {dst_val}, ptr {pp}");
            let _ = writeln!(self.out, "  br label %{done_lbl}");

            let _ = writeln!(self.out, "{err_lbl}:");
            let _ = writeln!(self.out, "  store i1 true, ptr {tp}");
            let _ = writeln!(self.out, "  br label %{done_lbl}");

            let _ = writeln!(self.out, "{done_lbl}:");
            let res = self.next_tmp();
            let _ = writeln!(self.out, "  {res} = load {eu_ty}, ptr {tmp}");
            return Ok((res, eu_ty));
        }

        let s64 = if st == "i64" {
            sr.clone()
        } else {
            let op = if src_uns { "zext" } else { "sext" };
            let r = self.next_tmp();
            let _ = writeln!(self.out, "  {r} = {op} {st} {sr} to i64");
            r
        };

        let fits = if dst_uns {
            let max_u: u64 = if dst_bits == 64 {
                u64::MAX
            } else {
                (1u64 << dst_bits) - 1
            };
            if src_uns {
                if dst_bits == 64 {
                    "true".to_string()
                } else {
                    let c = self.next_tmp();
                    let _ = writeln!(self.out, "  {c} = icmp ule i64 {s64}, {max_u}");
                    c
                }
            } else {
                let non_neg = self.next_tmp();
                let _ = writeln!(self.out, "  {non_neg} = icmp sge i64 {s64}, 0");
                if dst_bits == 64 {
                    non_neg
                } else {
                    let le_max = self.next_tmp();
                    let _ = writeln!(self.out, "  {le_max} = icmp sle i64 {s64}, {max_u}");
                    let both = self.next_tmp();
                    let _ = writeln!(self.out, "  {both} = and i1 {non_neg}, {le_max}");
                    both
                }
            }
        } else {
            let (min_s, max_s): (i64, i64) = match dst_bits {
                8 => (i8::MIN as i64, i8::MAX as i64),
                16 => (i16::MIN as i64, i16::MAX as i64),
                32 => (i32::MIN as i64, i32::MAX as i64),
                _ => (i64::MIN, i64::MAX),
            };
            if src_uns {
                let le_max = self.next_tmp();
                let _ = writeln!(self.out, "  {le_max} = icmp ule i64 {s64}, {max_s}");
                le_max
            } else if dst_bits == 64 {
                "true".to_string()
            } else {
                let ge_min = self.next_tmp();
                let _ = writeln!(self.out, "  {ge_min} = icmp sge i64 {s64}, {min_s}");
                let le_max = self.next_tmp();
                let _ = writeln!(self.out, "  {le_max} = icmp sle i64 {s64}, {max_s}");
                let both = self.next_tmp();
                let _ = writeln!(self.out, "  {both} = and i1 {ge_min}, {le_max}");
                both
            }
        };

        let is_err = self.next_tmp();
        let _ = writeln!(self.out, "  {is_err} = xor i1 {fits}, true");
        let _ = writeln!(self.out, "  store i1 {is_err}, ptr {tp}");
        let dst_val = self.coerce_signedness(&sr, &st, &dst_ty, src_uns);
        let pp = self.next_tmp();
        let _ = writeln!(self.out, "  {pp} = getelementptr inbounds {eu_ty}, ptr {tmp}, i32 0, i32 1");
        let _ = writeln!(self.out, "  store {dst_ty} {dst_val}, ptr {pp}");
        let res = self.next_tmp();
        let _ = writeln!(self.out, "  {res} = load {eu_ty}, ptr {tmp}");
        Ok((res, eu_ty))
    }

    pub(super) fn emit_lvalue_ptr(&mut self, expr: &Expr) -> Result<Option<(String, String)>, String> {
        match expr {
            Expr::SelfVal => {
                if let Some((ptr, ty)) = self.vars.get("self").cloned() {
                    if self.mut_vars.contains("self") {
                        let p = self.next_tmp();
                        let _ = writeln!(self.out, "  {p} = load ptr, ptr {ptr}");
                        let pointee = self
                            .current_impl_type
                            .as_ref()
                            .map(|s| format!("%struct.{s}"))
                            .unwrap_or(ty);
                        Ok(Some((p, pointee)))
                    } else {
                        Ok(Some((ptr, ty)))
                    }
                } else {
                    Ok(None)
                }
            }
            Expr::Ident(vn) => {
                if let Some((slot, ty)) = self.vars.get(vn).cloned() {
                    if self.mut_vars.contains(vn) && ty == "ptr" {
                        let p = self.next_tmp();
                        let _ = writeln!(self.out, "  {p} = load ptr, ptr {slot}");
                        let pointee = self.mut_var_types.get(vn).cloned().unwrap_or(ty);
                        Ok(Some((p, pointee)))
                    } else {
                        Ok(Some((slot, ty)))
                    }
                } else {
                    Ok(None)
                }
            }
            Expr::Field { obj, name } => {
                if let Some((base_ptr, base_ty)) = self.emit_lvalue_ptr(obj)?
                    && let Some(sname) = base_ty.strip_prefix("%struct.")
                        && let Some(fdefs) = self.structs.get(sname).cloned()
                            && let Some((idx, (_, fty))) =
                                fdefs.iter().enumerate().find(|(_, (n, _))| n == name)
                            {
                                let gep = self.next_tmp();
                                let _ = writeln!(
                                    self.out,
                                    "  {gep} = getelementptr inbounds {base_ty}, ptr {base_ptr}, i32 0, i32 {idx}"
                                );
                                return Ok(Some((gep, fty.clone())));
                            }
                Ok(None)
            }
            Expr::Index { obj, index } => {
                let (ir, it) = self.emit_expr(index)?;
                let i64_reg = self.coerce(&ir, &it, "i64");
                if let Some((arr_ptr, arr_ty)) = self.emit_lvalue_ptr(obj)?
                    && arr_ty.starts_with('[') && arr_ty.ends_with(']')
                        && let Some((n_str, elem_ty)) = arr_ty[1..arr_ty.len() - 1].split_once(" x ") {
                            let len_val: i64 = n_str.trim().parse().unwrap_or(1);
                            let oob = self.next_tmp();
                            let _ = writeln!(self.out, "  {oob} = icmp uge i64 {i64_reg}, {len_val}");
                            self.emit_trap_if(&oob, true, "oob");
                            let gep = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {gep} = getelementptr inbounds {arr_ty}, ptr {arr_ptr}, i64 0, i64 {i64_reg}"
                            );
                            return Ok(Some((gep, elem_ty.trim().to_string())));
                        }
                let (sr, st) = self.emit_expr(obj)?;
                let (elem_ty, sptr) = if st == "ptr" {
                    (self.infer_ptr_elem(obj), sr)
                } else if let Some(vet) = self.vec_elem_llvm_ty(&st) {
                    self.emit_vec_bounds_check(&sr, &st, &i64_reg);
                    let p = self.next_tmp();
                    let _ = writeln!(self.out, "  {p} = extractvalue {st} {sr}, 0");
                    (vet, p)
                } else {
                    let et = self
                        .infer_slice_elem_expr(obj)
                        .unwrap_or_else(|| "i32".to_string());
                    self.emit_slice_bounds_check(&sr, &i64_reg);
                    let p = self.next_tmp();
                    let _ = writeln!(self.out, "  {p} = extractvalue {{ ptr, i64 }} {sr}, 0");
                    (et, p)
                };
                let gep = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {gep} = getelementptr inbounds {elem_ty}, ptr {sptr}, i64 {i64_reg}"
                );
                Ok(Some((gep, elem_ty)))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn emit_call_args(
        &mut self,
        args: &[CallArg],
        mut_flags: &[bool],
        param_tys: &[String],
        pack_c_abi: bool,
    ) -> Result<Vec<String>, String> {
        let mut cargs = Vec::with_capacity(args.len());
        for (idx, a) in args.iter().enumerate() {
            if a.intent == Intent::Move {
                self.mark_expr_moved(&a.value);
            }
            let is_mut = mut_flags.get(idx).copied().unwrap_or(false) || a.intent == Intent::Mut;
            if is_mut
                && let Some((lptr, _)) = self.emit_lvalue_ptr(&a.value)? {
                    cargs.push(format!("ptr {lptr}"));
                    continue;
                }
            let (ar, at) = self.emit_expr(&a.value)?;
            if pack_c_abi
                && at.starts_with("%struct.")
                && self
                    .structs
                    .get(at.strip_prefix("%struct.").unwrap_or(""))
                    .is_some_and(|fs| fs.len() == 2 && fs.iter().all(|(_, ft)| ft == "i32"))
            {
                let f0 = self.next_tmp();
                let _ = writeln!(self.out, "  {f0} = extractvalue {at} {ar}, 0");
                let f1 = self.next_tmp();
                let _ = writeln!(self.out, "  {f1} = extractvalue {at} {ar}, 1");
                let z0 = self.next_tmp();
                let _ = writeln!(self.out, "  {z0} = zext i32 {f0} to i64");
                let z1 = self.next_tmp();
                let _ = writeln!(self.out, "  {z1} = zext i32 {f1} to i64");
                let s1 = self.next_tmp();
                let _ = writeln!(self.out, "  {s1} = shl i64 {z1}, 32");
                let packed = self.next_tmp();
                let _ = writeln!(self.out, "  {packed} = or i64 {z0}, {s1}");
                cargs.push(format!("i64 {packed}"));
            } else if let Some(expected_ty) = param_tys.get(idx) {
                if expected_ty != &at && expected_ty != "void" {
                    let is_uns = self.expr_is_unsigned(&a.value);
                    let coerced = self.coerce_signedness(&ar, &at, expected_ty, is_uns);
                    cargs.push(format!("{expected_ty} {coerced}"));
                } else {
                    cargs.push(format!("{at} {ar}"));
                }
            } else {
                cargs.push(format!("{at} {ar}"));
            }
        }
        Ok(cargs)
    }

}
