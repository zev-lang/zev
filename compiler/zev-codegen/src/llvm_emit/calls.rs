use std::fmt::Write;

use zev_syntax::ast::*;

use super::{LlvmEmitter, ty_int_arg};

impl LlvmEmitter {
    pub(super) fn emit_call_expr(
        &mut self,
        callee: &Expr,
        type_args: &[TypeArg],
        args: &[CallArg],
    ) -> Result<(String, String), String> {
        if let Expr::Field { obj, name } = callee {
            if let Expr::GenericRef {
                name: gname,
                args: gargs,
                ..
            } = obj.as_ref()
            {
                if (gname == "Slice" || gname == "MutSlice") && name == "from_raw" {
                    let (pr, pt) = if let Some(a) = args.first() {
                        self.emit_expr(&a.value)?
                    } else {
                        ("null".to_string(), "ptr".to_string())
                    };
                    let cp = self.coerce(&pr, &pt, "ptr");
                    let (lr, lt) = if let Some(a) = args.get(1) {
                        self.emit_expr(&a.value)?
                    } else {
                        ("0".to_string(), "i64".to_string())
                    };
                    let cl = self.coerce(&lr, &lt, "i64");
                    let s0 = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {s0} = insertvalue {{ ptr, i64 }} undef, ptr {cp}, 0"
                    );
                    let s1 = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {s1} = insertvalue {{ ptr, i64 }} {s0}, i64 {cl}, 1"
                    );
                    return Ok((s1, "{ ptr, i64 }".to_string()));
                }
                if gname == "Simd" {
                    let lanes = ty_int_arg(gargs, 0).unwrap_or(4);
                    let elem_ty = gargs
                        .get(1)
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.llvm_ty(t)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "float".to_string());
                    let vec_ty = format!("<{lanes} x {elem_ty}>");
                    if name == "splat" {
                        let (vr, vt) = if let Some(a) = args.first() {
                            self.emit_expr(&a.value)?
                        } else {
                            ("0".to_string(), elem_ty.clone())
                        };
                        let cv = self.coerce(&vr, &vt, &elem_ty);
                        let mut cur = "undef".to_string();
                        for idx in 0..lanes {
                            let nxt = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {nxt} = insertelement {vec_ty} {cur}, {elem_ty} {cv}, i32 {idx}"
                            );
                            cur = nxt;
                        }
                        return Ok((cur, vec_ty));
                    }
                    if name == "from" {
                        let mut cur = "undef".to_string();
                        for (idx, a) in args.iter().enumerate() {
                            let (vr, vt) = self.emit_expr(&a.value)?;
                            let cv = self.coerce(&vr, &vt, &elem_ty);
                            let nxt = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {nxt} = insertelement {vec_ty} {cur}, {elem_ty} {cv}, i32 {idx}"
                            );
                            cur = nxt;
                        }
                        return Ok((cur, vec_ty));
                    }
                }
                if gname == "Channel" && name == "new" {
                    self.uses_rt = true;
                    let elem_ty = gargs
                        .first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.llvm_ty(t)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "i32".to_string());
                    let elem_sz = self.llvm_sizeof(&elem_ty);
                    let (cr, ct) = if let Some(a) = args.first() {
                        self.emit_expr(&a.value)?
                    } else {
                        ("16".to_string(), "i64".to_string())
                    };
                    let cap64 = self.coerce(&cr, &ct, "i64");
                    let res = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {res} = call ptr @zev_chan_new(i64 {cap64}, i64 {elem_sz})"
                    );
                    return Ok((res, "ptr".to_string()));
                }
                let targ_types: Vec<TypeExpr> = gargs
                    .iter()
                    .filter_map(|a| match a {
                        TypeArg::Type(t) => Some(t.clone()),
                        _ => None,
                    })
                    .collect();
                let mangled = crate::monomorph::mangle_type_name(gname, &targ_types);
                if let Some(minfo) = self
                    .impl_methods
                    .get(&(mangled.clone(), name.clone()))
                    .cloned()
                {
                    let mut cargs = Vec::new();
                    for a in args {
                        let (ar, at) = self.emit_expr(&a.value)?;
                        cargs.push(format!("{at} {ar}"));
                    }
                    if minfo.ret_ty == "void" {
                        let _ = writeln!(
                            self.out,
                            "  call void @{}({})",
                            minfo.ir_name,
                            cargs.join(", ")
                        );
                        return Ok(("0".to_string(), "void".to_string()));
                    } else {
                        let res = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {res} = call {} @{}({})",
                            minfo.ret_ty,
                            minfo.ir_name,
                            cargs.join(", ")
                        );
                        return Ok((res, minfo.ret_ty));
                    }
                }
                if let Some(vinfo) = self
                    .enums
                    .get(&mangled)
                    .and_then(|vs| vs.iter().find(|v| v.name == *name))
                    .cloned()
                {
                    let ety = format!("%enum.{mangled}");
                    let tmp = self.next_tmp();
                    let _ = writeln!(self.out, "  {tmp} = alloca {ety}");
                    let _ = writeln!(self.out, "  store {ety} zeroinitializer, ptr {tmp}");
                    let tag_ptr = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {tag_ptr} = getelementptr inbounds {ety}, ptr {tmp}, i32 0, i32 0"
                    );
                    let _ = writeln!(self.out, "  store i32 {}, ptr {tag_ptr}", vinfo.tag);
                    if let (Some(pty), Some(a)) = (vinfo.payload_tys.first(), args.first()) {
                        let pay_ptr = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {pay_ptr} = getelementptr inbounds {ety}, ptr {tmp}, i32 0, i32 1"
                        );
                        let (ar, at) = self.emit_expr(&a.value)?;
                        let coerced = self.coerce(&ar, &at, pty);
                        let _ = writeln!(self.out, "  store {pty} {coerced}, ptr {pay_ptr}");
                    }
                    let loaded = self.next_tmp();
                    let _ = writeln!(self.out, "  {loaded} = load {ety}, ptr {tmp}");
                    return Ok((loaded, ety));
                }
            }
            if name == "len" && args.is_empty() && self.infer_slice_elem_expr(obj).is_some() {
                let (sr, _) = self.emit_expr(obj)?;
                let len = self.next_tmp();
                let _ = writeln!(self.out, "  {len} = extractvalue {{ ptr, i64 }} {sr}, 1");
                return Ok((len, "i64".to_string()));
            }
            if name == "as_bytes" && args.is_empty() {
                let (sr, st) = self.emit_expr(obj)?;
                if st == "ptr" {
                    let len = self.next_tmp();
                    let _ = writeln!(self.out, "  {len} = call i64 @strlen(ptr {sr})");
                    let s1 = self.emit_pack_slice(&sr, &len);
                    return Ok((s1, super::constants::LLVM_SLICE.to_string()));
                }
            }
            if let Expr::Ident(m) = obj.as_ref() {
                if m == "env" && name == "arg_count" {
                    let c32 = self.next_tmp();
                    let _ = writeln!(self.out, "  {c32} = load i32, ptr @__zev_argc");
                    let c64 = self.next_tmp();
                    let _ = writeln!(self.out, "  {c64} = sext i32 {c32} to i64");
                    return Ok((c64, "i64".to_string()));
                }
                if m == "env" && name == "arg" && !args.is_empty() {
                    let (ir, it) = self.emit_expr(&args[0].value)?;
                    let i64_r = self.coerce(&ir, &it, "i64");
                    let argc32 = self.next_tmp();
                    let _ = writeln!(self.out, "  {argc32} = load i32, ptr @__zev_argc");
                    let argc64 = self.next_tmp();
                    let _ = writeln!(self.out, "  {argc64} = sext i32 {argc32} to i64");
                    let neg = self.next_tmp();
                    let _ = writeln!(self.out, "  {neg} = icmp slt i64 {i64_r}, 0");
                    self.emit_trap_if(&neg, true, "arg_oob");
                    let oob = self.next_tmp();
                    let _ = writeln!(self.out, "  {oob} = icmp sge i64 {i64_r}, {argc64}");
                    self.emit_trap_if(&oob, true, "arg_oob");
                    let argv_p = self.next_tmp();
                    let _ = writeln!(self.out, "  {argv_p} = load ptr, ptr @__zev_argv");
                    let gep = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {gep} = getelementptr inbounds ptr, ptr {argv_p}, i64 {i64_r}"
                    );
                    let res = self.next_tmp();
                    let _ = writeln!(self.out, "  {res} = load ptr, ptr {gep}");
                    return Ok((res, "ptr".to_string()));
                }
                if m == "task" && name == "scope" && !args.is_empty() {
                    self.uses_rt = true;
                    let scope_ptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {scope_ptr} = call ptr @zev_scope_new()");
                    if let Expr::Closure { params, body, .. } = &args[0].value {
                        let s_name = params
                            .first()
                            .map(|p| p.name.clone())
                            .unwrap_or_else(|| "__s".to_string());
                        let s_alloca = self.next_tmp();
                        let _ = writeln!(self.out, "  {s_alloca} = alloca ptr");
                        let _ = writeln!(self.out, "  store ptr {scope_ptr}, ptr {s_alloca}");
                        let slot_var = format!(
                            "__zev_scope_slot_{}",
                            self.next_tmp().trim_start_matches('%')
                        );
                        let prev = self
                            .vars
                            .insert(s_name.clone(), (s_alloca.clone(), "ptr".to_string()));
                        let prev_slot = self
                            .vars
                            .insert(slot_var.clone(), (s_alloca, "ptr".to_string()));
                        self.task_scope_vars.insert(s_name.clone());
                        let scope_ret_ty = self
                            .current_ret_type_expr
                            .as_ref()
                            .map(|t| self.llvm_ty(t))
                            .unwrap_or_else(|| "void".to_string());
                        self.defer_stack.push(vec![Stmt::Expr(
                            Expr::Call {
                                callee: Box::new(Expr::Ident("__zev_scope_join_slot".to_string())),
                                type_args: Vec::new(),
                                args: vec![CallArg {
                                    label: None,
                                    intent: Intent::Borrow,
                                    value: Expr::Ident(slot_var.clone()),
                                }],
                            },
                            body.span,
                        )]);
                        self.region_frees.push(Vec::new());
                        self.drop_vars.push(Vec::new());
                        let term = self.emit_block(body, &scope_ret_ty)?;
                        let defers = self.defer_stack.pop().unwrap_or_default();
                        let rfrees = self.region_frees.pop().unwrap_or_default();
                        let drops = self.drop_vars.pop().unwrap_or_default();
                        if !term {
                            for d in defers.iter().rev() {
                                let _ = self.emit_stmt(d, &scope_ret_ty)?;
                            }
                            for (_vname, vptr, dfn, df_ptr) in drops.iter().rev() {
                                self.emit_drop_if_alive(vptr, dfn, df_ptr);
                            }
                            for buf in rfrees.iter().rev() {
                                let _ = writeln!(self.out, "  call void @free(ptr {buf})");
                            }
                        } else {
                            let dead_lbl = self.next_lbl("scope_after_term");
                            self.emit_lbl(&dead_lbl);
                        }
                        self.task_scope_vars.remove(&s_name);
                        if let Some(p) = prev {
                            self.vars.insert(s_name, p);
                        } else {
                            self.vars.remove(&s_name);
                        }
                        if let Some(ps) = prev_slot {
                            self.vars.insert(slot_var, ps);
                        } else {
                            self.vars.remove(&slot_var);
                        }
                    } else {
                        let _ = writeln!(self.out, "  call void @zev_scope_join(ptr {scope_ptr})");
                    }
                    return Ok(("0".to_string(), "void".to_string()));
                }
                if self.task_scope_vars.contains(m) && name == "spawn" && !args.is_empty() {
                    self.uses_rt = true;
                    let (s_alloca, _) = self.vars.get(m).cloned().unwrap();
                    let scope_ptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {scope_ptr} = load ptr, ptr {s_alloca}");
                    let (fn_pair, _) = self.emit_expr(&args[0].value)?;
                    let fn_ptr = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {fn_ptr} = extractvalue {{ ptr, ptr }} {fn_pair}, 0"
                    );
                    let env_ptr = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {env_ptr} = extractvalue {{ ptr, ptr }} {fn_pair}, 1"
                    );
                    let _ = writeln!(
                        self.out,
                        "  call void @zev_scope_spawn(ptr {scope_ptr}, ptr {fn_ptr}, ptr {env_ptr})"
                    );
                    return Ok(("0".to_string(), "void".to_string()));
                }
                if m == "gpu" {
                    match name.as_str() {
                        "global_id" => {
                            return Ok(("%arg___zev_gid".to_string(), "i64".to_string()));
                        }
                        "local_id" => {
                            let r = self.next_tmp();
                            let _ = writeln!(self.out, "  {r} = urem i64 %arg___zev_gid, 64");
                            return Ok((r, "i64".to_string()));
                        }
                        "group_id" => {
                            let r = self.next_tmp();
                            let _ = writeln!(self.out, "  {r} = udiv i64 %arg___zev_gid, 64");
                            return Ok((r, "i64".to_string()));
                        }
                        "barrier" => return Ok(("0".to_string(), "void".to_string())),
                        "default_device" => return Ok(("1".to_string(), "i64".to_string())),
                        "shared" => {
                            let elem_ty = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "float".to_string());
                            let sz = ty_int_arg(type_args, 1).unwrap_or(64);
                            let p = self.next_tmp();
                            let _ = writeln!(self.out, "  {p} = alloca [{sz} x {elem_ty}]");
                            return Ok((p, "ptr".to_string()));
                        }
                        _ => {}
                    }
                }
                if (m == "gpu" || self.vars.get(m).is_some_and(|(_, t)| t == "i64") || m == "dev")
                    && name == "launch"
                    && args.len() >= 2
                {
                    self.uses_rt = true;
                    let kernel_name = match &args[0].value {
                        Expr::Ident(kn) => kn.clone(),
                        _ => return Err("gpu.launch requires kernel identifier in LLVM IR".into()),
                    };
                    let (total_r, total_t, arg_start) = if args.len() >= 4
                        && (args[1].label.as_deref() == Some("grid")
                            || args[2].label.as_deref() == Some("block"))
                    {
                        let (gr, gt) = self.emit_expr(&args[1].value)?;
                        let (br, bt) = self.emit_expr(&args[2].value)?;
                        let g64 = self.coerce(&gr, &gt, "i64");
                        let b64 = self.coerce(&br, &bt, "i64");
                        let tot = self.next_tmp();
                        let _ = writeln!(self.out, "  {tot} = mul i64 {g64}, {b64}");
                        (tot, "i64".to_string(), 3)
                    } else {
                        let (cr, ct) = self.emit_expr(&args[1].value)?;
                        (self.coerce(&cr, &ct, "i64"), "i64".to_string(), 2)
                    };
                    let _ = total_t;
                    let mut kargs = Vec::new();
                    let mut ktys = Vec::new();
                    if args.len() == arg_start + 1 {
                        if let Expr::Tuple(items) = &args[arg_start].value {
                            for it in items {
                                let (r, t) = self.emit_expr(it)?;
                                kargs.push(r);
                                ktys.push(t);
                            }
                        } else if let Some((r, t)) =
                            self.emit_gpu_arg(&kernel_name, 0, &args[arg_start])?
                        {
                            kargs.push(r);
                            ktys.push(t);
                        }
                    } else {
                        for (idx, a) in args[arg_start..].iter().enumerate() {
                            if let Some((r, t)) = self.emit_gpu_arg(&kernel_name, idx, a)? {
                                kargs.push(r);
                                ktys.push(t);
                            }
                        }
                    }
                    let gid_id = self.closure_id;
                    self.closure_id += 1;
                    let tramp_name = format!("__zev_gpu_tramp_{gid_id}");
                    let ctx_ty = if ktys.is_empty() {
                        "{ i8 }".to_string()
                    } else {
                        format!("{{ {} }}", ktys.join(", "))
                    };
                    let ctx_ptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {ctx_ptr} = alloca {ctx_ty}");
                    for (idx, (r, t)) in kargs.iter().zip(ktys.iter()).enumerate() {
                        let fptr = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {fptr} = getelementptr inbounds {ctx_ty}, ptr {ctx_ptr}, i32 0, i32 {idx}"
                        );
                        let _ = writeln!(self.out, "  store {t} {r}, ptr {fptr}");
                    }
                    let mut tramp = format!(
                        "define internal void @{tramp_name}(i64 %gid, ptr %ctx) {{\nentry:\n"
                    );
                    let mut call_args = vec!["i64 %gid".to_string()];
                    for (idx, t) in ktys.iter().enumerate() {
                        let _ = writeln!(
                            tramp,
                            "  %p{idx} = getelementptr inbounds {ctx_ty}, ptr %ctx, i32 0, i32 {idx}"
                        );
                        let _ = writeln!(tramp, "  %v{idx} = load {t}, ptr %p{idx}");
                        call_args.push(format!("{t} %v{idx}"));
                    }
                    let ir_kernel = if let Some(cm) = &self.current_module {
                        let m = format!("__zev_mod_{cm}__{kernel_name}");
                        if self.fn_sigs.contains_key(&m) {
                            m
                        } else {
                            self.bare_fn_targets
                                .get(&kernel_name)
                                .cloned()
                                .unwrap_or_else(|| kernel_name.clone())
                        }
                    } else {
                        self.bare_fn_targets
                            .get(&kernel_name)
                            .cloned()
                            .unwrap_or_else(|| kernel_name.clone())
                    };
                    let _ = writeln!(tramp, "  call void @{ir_kernel}({})", call_args.join(", "));
                    tramp.push_str("  ret void\n}\n\n");
                    self.extra_fns.push_str(&tramp);

                    if let Some(vk) = self.vk_kernels.get(&kernel_name).cloned() {
                        self.uses_vk = true;
                        let spv_len = vk.spirv_words.len();
                        let spv_bytes = spv_len * 4;
                        let raw_vals: Vec<(String, String)> =
                            kargs.iter().cloned().zip(ktys.iter().cloned()).collect();
                        let nbufs = vk.buffer_params.len().max(1);
                        let buf_arr = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {buf_arr} = alloca [{nbufs} x {{ ptr, i64, i8 }}]"
                        );
                        let mut push_tys = Vec::new();
                        let mut push_vals = Vec::new();
                        for (p_idx, kind) in vk.param_order.iter().enumerate() {
                            if let Some((vr, vt)) = raw_vals.get(p_idx) {
                                match kind {
                                    crate::gpu_vk::VkParamKind::Buffer(bidx) => {
                                        let wb = if vk.buffer_params[*bidx] { 1 } else { 0 };
                                        let slice_val = if vt == "ptr" {
                                            let ld = self.next_tmp();
                                            let _ = writeln!(
                                                self.out,
                                                "  {ld} = load {{ ptr, i64 }}, ptr {vr}"
                                            );
                                            ld
                                        } else {
                                            vr.clone()
                                        };
                                        let bptr = self.next_tmp();
                                        let _ = writeln!(
                                            self.out,
                                            "  {bptr} = extractvalue {{ ptr, i64 }} {slice_val}, 0"
                                        );
                                        let blen = self.next_tmp();
                                        let _ = writeln!(
                                            self.out,
                                            "  {blen} = extractvalue {{ ptr, i64 }} {slice_val}, 1"
                                        );
                                        let arg_expr = if let Some(Expr::Tuple(items)) =
                                            args.get(arg_start).map(|a| &a.value)
                                        {
                                            items.get(p_idx)
                                        } else {
                                            args.get(arg_start + p_idx).map(|a| &a.value)
                                        };
                                        let elem_sz = arg_expr
                                            .and_then(|e| self.infer_slice_elem_expr(e))
                                            .map(|et| self.llvm_sizeof(&et))
                                            .unwrap_or(4);
                                        let bytes = self.next_tmp();
                                        let _ = writeln!(
                                            self.out,
                                            "  {bytes} = mul i64 {blen}, {elem_sz}"
                                        );
                                        let slot = self.next_tmp();
                                        let _ = writeln!(
                                            self.out,
                                            "  {slot} = getelementptr inbounds [{nbufs} x {{ ptr, i64, i8 }}], ptr {buf_arr}, i64 0, i64 {bidx}"
                                        );
                                        let f0 = self.next_tmp();
                                        let _ = writeln!(
                                            self.out,
                                            "  {f0} = getelementptr inbounds {{ ptr, i64, i8 }}, ptr {slot}, i32 0, i32 0"
                                        );
                                        let _ = writeln!(self.out, "  store ptr {bptr}, ptr {f0}");
                                        let f1 = self.next_tmp();
                                        let _ = writeln!(
                                            self.out,
                                            "  {f1} = getelementptr inbounds {{ ptr, i64, i8 }}, ptr {slot}, i32 0, i32 1"
                                        );
                                        let _ = writeln!(self.out, "  store i64 {bytes}, ptr {f1}");
                                        let f2 = self.next_tmp();
                                        let _ = writeln!(
                                            self.out,
                                            "  {f2} = getelementptr inbounds {{ ptr, i64, i8 }}, ptr {slot}, i32 0, i32 2"
                                        );
                                        let _ = writeln!(self.out, "  store i8 {wb}, ptr {f2}");
                                    }
                                    crate::gpu_vk::VkParamKind::Scalar(sidx) => {
                                        let (c_ty, _) = &vk.scalar_params[*sidx];
                                        let llvm_s_ty = match c_ty.as_str() {
                                            "uint8_t" => "i8",
                                            "_Float16" => "half",
                                            "float" => "float",
                                            _ => "i32",
                                        };
                                        let cv = self.coerce(vr, vt, llvm_s_ty);
                                        push_tys.push(llvm_s_ty);
                                        push_vals.push(cv);
                                    }
                                }
                            }
                        }
                        let (pc_ptr, pc_bytes) = if push_tys.is_empty() {
                            ("null".to_string(), 0usize)
                        } else {
                            let pc_struct = format!("{{ {} }}", push_tys.join(", "));
                            let pv = self.next_tmp();
                            let _ = writeln!(self.out, "  {pv} = alloca {pc_struct}");
                            for (idx, (pt, pv_r)) in
                                push_tys.iter().zip(push_vals.iter()).enumerate()
                            {
                                let fp = self.next_tmp();
                                let _ = writeln!(
                                    self.out,
                                    "  {fp} = getelementptr inbounds {pc_struct}, ptr {pv}, i32 0, i32 {idx}"
                                );
                                let _ = writeln!(self.out, "  store {pt} {pv_r}, ptr {fp}");
                            }
                            let bsz = self.llvm_sizeof(&pc_struct) as usize;
                            (pv, bsz)
                        };
                        let tot32 = self.coerce(&total_r, "i64", "i32");
                        let vk_ok = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {vk_ok} = call zeroext i1 @zev_vk_dispatch(ptr @__zev_spv_{kernel_name}, i64 {spv_bytes}, i32 {tot32}, ptr {buf_arr}, i32 {}, ptr {pc_ptr}, i32 {pc_bytes})",
                            vk.buffer_params.len()
                        );
                        let fb_lbl = self.next_lbl("vk_cpu_fb");
                        let done_lbl = self.next_lbl("vk_done");
                        let _ = writeln!(
                            self.out,
                            "  br i1 {vk_ok}, label %{done_lbl}, label %{fb_lbl}"
                        );
                        self.emit_lbl(&fb_lbl);
                        let _ = writeln!(
                            self.out,
                            "  call void @zev_gpu_parallel_for(i64 {total_r}, ptr @{tramp_name}, ptr {ctx_ptr})"
                        );
                        let _ = writeln!(self.out, "  br label %{done_lbl}");
                        self.emit_lbl(&done_lbl);
                    } else {
                        let _ = writeln!(
                            self.out,
                            "  call void @zev_gpu_parallel_for(i64 {total_r}, ptr @{tramp_name}, ptr {ctx_ptr})"
                        );
                    }
                    return Ok(("0".to_string(), "void".to_string()));
                }
                if m == "TcpListener" && name == "bind" {
                    self.uses_rt = true;
                    let (pr, pt) = if let Some(a) = args.first() {
                        self.emit_expr(&a.value)?
                    } else {
                        ("8080".to_string(), "i16".to_string())
                    };
                    let cp = self.coerce(&pr, &pt, "i16");
                    let res = self.next_tmp();
                    let _ = writeln!(self.out, "  {res} = call i32 @zev_tcp_bind(i16 {cp})");
                    return Ok((res, "i32".to_string()));
                }
                if m == "TcpStream" && name == "connect" && args.len() >= 2 {
                    self.uses_rt = true;
                    let (hr, _) = self.emit_expr(&args[0].value)?;
                    let (pr, pt) = self.emit_expr(&args[1].value)?;
                    let cp = self.coerce(&pr, &pt, "i16");
                    let res = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {res} = call i32 @zev_tcp_connect(ptr {hr}, i16 {cp})"
                    );
                    return Ok((res, "i32".to_string()));
                }
                if m == "File" && (name == "create" || name == "open") {
                    let (pr, _) = if let Some(a) = args.first() {
                        self.emit_expr(&a.value)?
                    } else {
                        (self.add_global_str("").0, "ptr".to_string())
                    };
                    let (mode_g, _) =
                        self.add_global_str(if name == "create" { "wb" } else { "rb" });
                    let res = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {res} = call ptr @fopen(ptr {pr}, ptr {mode_g})"
                    );
                    let is_null = self.next_tmp();
                    let _ = writeln!(self.out, "  {is_null} = icmp eq ptr {res}, null");
                    self.emit_trap_if(&is_null, true, "file_open");
                    return Ok((res, "ptr".to_string()));
                }
                if m == "gpu" && name == "alloc" {
                    // handled below for GpuDevice
                }
                if (self.vars.get(m).is_some_and(|(_, t)| t == "i64") || m == "dev")
                    && (name == "alloc" || name == "upload")
                {
                    if name == "alloc" {
                        let elem_ty = type_args
                            .first()
                            .and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                _ => None,
                            })
                            .unwrap_or_else(|| "i8".to_string());
                        let esz = self.llvm_sizeof(&elem_ty);
                        let (cr, ct) = if let Some(a) = args.first() {
                            self.emit_expr(&a.value)?
                        } else {
                            ("1".to_string(), "i64".to_string())
                        };
                        let cnt64 = self.coerce(&cr, &ct, "i64");
                        self.overflow_intrinsics
                            .insert(("umul".to_string(), "i64".to_string()));
                        let mul_pair = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {mul_pair} = call {{ i64, i1 }} @llvm.umul.with.overflow.i64(i64 {cnt64}, i64 {esz})"
                        );
                        let mul_ov = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {mul_ov} = extractvalue {{ i64, i1 }} {mul_pair}, 1"
                        );
                        self.emit_trap_if(&mul_ov, true, "gpu_alloc_oom");
                        let p = self.next_tmp();
                        let _ =
                            writeln!(self.out, "  {p} = call ptr @calloc(i64 {cnt64}, i64 {esz})");
                        let is_null = self.next_tmp();
                        let _ = writeln!(self.out, "  {is_null} = icmp eq ptr {p}, null");
                        self.emit_trap_if(&is_null, true, "gpu_alloc_oom");
                        let s0 = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {s0} = insertvalue {{ ptr, i64 }} undef, ptr {p}, 0"
                        );
                        let s1 = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {s1} = insertvalue {{ ptr, i64 }} {s0}, i64 {cnt64}, 1"
                        );
                        return Ok((s1, "{ ptr, i64 }".to_string()));
                    }
                    if name == "upload" && !args.is_empty() {
                        return self.emit_expr(&args[0].value);
                    }
                }
                if name == "download" {
                    return self.emit_expr(obj);
                }
                if m == "pkg" && matches!(name.as_str(), "name" | "version" | "module" | "target") {
                    let val = match name.as_str() {
                        "name" => self.pkg_name.clone(),
                        "version" => self.pkg_version.clone(),
                        "module" => self.pkg_module.clone(),
                        _ => self.pkg_target.clone(),
                    };
                    let (gname, _) = self.add_global_str(&val);
                    return Ok((gname, "ptr".to_string()));
                }
                if self.imported_modules.contains(m)
                    && !matches!(
                        m.as_str(),
                        "io" | "env"
                            | "gpu"
                            | "task"
                            | "pkg"
                            | "TcpListener"
                            | "TcpStream"
                            | "File"
                    )
                    && !self.vars.contains_key(m)
                    && !self.structs.contains_key(m)
                    && !self.enums.contains_key(m)
                {
                    let mangled = format!("__zev_mod_{m}__{name}");
                    let target_fn = if self.fn_sigs.contains_key(&mangled) {
                        mangled.as_str()
                    } else {
                        name.as_str()
                    };
                    let ret = self
                        .fn_sigs
                        .get(target_fn)
                        .cloned()
                        .unwrap_or_else(|| "i64".to_string());
                    let mut_flags = self
                        .fn_mut_params
                        .get(target_fn)
                        .cloned()
                        .unwrap_or_default();
                    let param_tys = self
                        .fn_param_types
                        .get(target_fn)
                        .cloned()
                        .unwrap_or_default();
                    let cargs = self.emit_call_args(args, &mut_flags, &param_tys, false)?;
                    if ret == "void" {
                        let _ =
                            writeln!(self.out, "  call void @{target_fn}({})", cargs.join(", "));
                        return Ok(("0".to_string(), "void".to_string()));
                    } else {
                        let res = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {res} = call {ret} @{target_fn}({})",
                            cargs.join(", ")
                        );
                        return Ok((res, ret));
                    }
                }
                if name == "alloc" && self.regions.contains_key(m) {
                    let (buf_reg, off_ptr, cap_reg) = self.regions.get(m).cloned().unwrap();
                    let elem_ty = type_args
                        .first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.llvm_ty(t)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "i8".to_string());
                    let elem_sz = self.llvm_sizeof(&elem_ty);
                    let elem_align = self.llvm_alignof(&elem_ty).max(1);
                    let (cnt_r, cnt_t) = if let Some(a) = args.first() {
                        self.emit_expr(&a.value)?
                    } else {
                        ("1".to_string(), "i64".to_string())
                    };
                    let cnt_i64 = self.coerce(&cnt_r, &cnt_t, "i64");
                    self.overflow_intrinsics
                        .insert(("umul".to_string(), "i64".to_string()));
                    self.overflow_intrinsics
                        .insert(("uadd".to_string(), "i64".to_string()));
                    let mul_pair = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {mul_pair} = call {{ i64, i1 }} @llvm.umul.with.overflow.i64(i64 {cnt_i64}, i64 {elem_sz})"
                    );
                    let bytes = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {bytes} = extractvalue {{ i64, i1 }} {mul_pair}, 0"
                    );
                    let mul_ov = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {mul_ov} = extractvalue {{ i64, i1 }} {mul_pair}, 1"
                    );
                    let cur_off = self.next_tmp();
                    let _ = writeln!(self.out, "  {cur_off} = load i64, ptr {off_ptr}");
                    let (aligned_off, align_ov) = if elem_align > 1 {
                        let apair = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {apair} = call {{ i64, i1 }} @llvm.uadd.with.overflow.i64(i64 {cur_off}, i64 {})",
                            elem_align - 1
                        );
                        let a_add = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {a_add} = extractvalue {{ i64, i1 }} {apair}, 0"
                        );
                        let a_ov = self.next_tmp();
                        let _ =
                            writeln!(self.out, "  {a_ov} = extractvalue {{ i64, i1 }} {apair}, 1");
                        let a_masked = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {a_masked} = and i64 {a_add}, {}",
                            !(elem_align - 1)
                        );
                        (a_masked, a_ov)
                    } else {
                        (cur_off, "false".to_string())
                    };
                    let add_pair = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {add_pair} = call {{ i64, i1 }} @llvm.uadd.with.overflow.i64(i64 {aligned_off}, i64 {bytes})"
                    );
                    let next_off = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {next_off} = extractvalue {{ i64, i1 }} {add_pair}, 0"
                    );
                    let add_ov = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {add_ov} = extractvalue {{ i64, i1 }} {add_pair}, 1"
                    );
                    let ov1 = self.next_tmp();
                    let _ = writeln!(self.out, "  {ov1} = or i1 {mul_ov}, {align_ov}");
                    let ov2 = self.next_tmp();
                    let _ = writeln!(self.out, "  {ov2} = or i1 {ov1}, {add_ov}");
                    let cap_cmp = self.next_tmp();
                    let _ = writeln!(self.out, "  {cap_cmp} = icmp ugt i64 {next_off}, {cap_reg}");
                    let oom_cmp = self.next_tmp();
                    let _ = writeln!(self.out, "  {oom_cmp} = or i1 {ov2}, {cap_cmp}");
                    let ok_lbl = self.next_lbl("reg_ok");
                    let oom_lbl = self.next_lbl("reg_oom");
                    let _ = writeln!(
                        self.out,
                        "  br i1 {oom_cmp}, label %{oom_lbl}, label %{ok_lbl}"
                    );
                    self.emit_lbl(&oom_lbl);
                    self.uses_rt = true;
                    let (gmsg, _) = self.add_global_str("region_oom");
                    let _ = writeln!(self.out, "  call void @zev_contract_fail(ptr {gmsg})");
                    self.out.push_str("  unreachable\n");
                    self.emit_lbl(&ok_lbl);
                    let _ = writeln!(self.out, "  store i64 {next_off}, ptr {off_ptr}");
                    let slice_ptr = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {slice_ptr} = getelementptr inbounds i8, ptr {buf_reg}, i64 {aligned_off}"
                    );
                    let _ = writeln!(
                        self.out,
                        "  call ptr @memset(ptr {slice_ptr}, i32 0, i64 {bytes})"
                    );
                    let s0 = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {s0} = insertvalue {{ ptr, i64 }} undef, ptr {slice_ptr}, 0"
                    );
                    let s1 = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {s1} = insertvalue {{ ptr, i64 }} {s0}, i64 {cnt_i64}, 1"
                    );
                    return Ok((s1, "{ ptr, i64 }".to_string()));
                }
                if let Some(vinfo) = self
                    .enums
                    .get(m)
                    .and_then(|vs| vs.iter().find(|v| v.name == *name))
                    .cloned()
                {
                    let ety = format!("%enum.{m}");
                    let tmp = self.next_tmp();
                    let _ = writeln!(self.out, "  {tmp} = alloca {ety}");
                    let _ = writeln!(self.out, "  store {ety} zeroinitializer, ptr {tmp}");
                    let tag_ptr = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {tag_ptr} = getelementptr inbounds {ety}, ptr {tmp}, i32 0, i32 0"
                    );
                    let _ = writeln!(self.out, "  store i32 {}, ptr {tag_ptr}", vinfo.tag);
                    if !vinfo.payload_tys.is_empty() {
                        let pay_ptr = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {pay_ptr} = getelementptr inbounds {ety}, ptr {tmp}, i32 0, i32 1"
                        );
                        if vinfo.payload_tys.len() == 1 {
                            let pty = &vinfo.payload_tys[0];
                            if let Some(a) = args.first() {
                                let (ar, at) = self.emit_expr(&a.value)?;
                                let coerced = self.coerce(&ar, &at, pty);
                                let _ =
                                    writeln!(self.out, "  store {pty} {coerced}, ptr {pay_ptr}");
                            }
                        } else {
                            let pack_ty = format!("{{ {} }}", vinfo.payload_tys.join(", "));
                            let mut cur = "undef".to_string();
                            for (idx, pty) in vinfo.payload_tys.iter().enumerate() {
                                if let Some(a) = args.get(idx) {
                                    let (ar, at) = self.emit_expr(&a.value)?;
                                    let coerced = self.coerce(&ar, &at, pty);
                                    let next = self.next_tmp();
                                    let _ = writeln!(
                                        self.out,
                                        "  {next} = insertvalue {pack_ty} {cur}, {pty} {coerced}, {idx}"
                                    );
                                    cur = next;
                                }
                            }
                            let _ = writeln!(self.out, "  store {pack_ty} {cur}, ptr {pay_ptr}");
                        }
                    }
                    let loaded = self.next_tmp();
                    let _ = writeln!(self.out, "  {loaded} = load {ety}, ptr {tmp}");
                    return Ok((loaded, ety));
                }
                if (self.structs.contains_key(m) || self.enums.contains_key(m))
                    && let Some(minfo) = self.impl_methods.get(&(m.clone(), name.clone())).cloned()
                {
                    let mut_flags = self
                        .fn_mut_params
                        .get(&minfo.ir_name)
                        .cloned()
                        .unwrap_or_default();
                    let param_tys = self
                        .fn_param_types
                        .get(&minfo.ir_name)
                        .cloned()
                        .unwrap_or_default();
                    let cargs = self.emit_call_args(args, &mut_flags, &param_tys, false)?;
                    if minfo.ret_ty == "void" {
                        let _ = writeln!(
                            self.out,
                            "  call void @{}({})",
                            minfo.ir_name,
                            cargs.join(", ")
                        );
                        return Ok(("0".to_string(), "void".to_string()));
                    } else {
                        let res = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {res} = call {} @{}({})",
                            minfo.ret_ty,
                            minfo.ir_name,
                            cargs.join(", ")
                        );
                        return Ok((res, minfo.ret_ty));
                    }
                }
                if name == "filled"
                    && (m == "Vec" || m.starts_with("Vec__"))
                    && args.len() == 2
                {
                    let vec_ty = format!("%struct.{m}");
                    let (cr, ct) = self.emit_expr(&args[0].value)?;
                    let cnt = self.coerce(&cr, &ct, "i64");
                    let (vr, vt) = self.emit_expr(&args[1].value)?;
                    let elem_ty = self
                        .vec_elem_llvm_ty(&vec_ty)
                        .unwrap_or_else(|| vt.clone());
                    let val = self.coerce(&vr, &vt, &elem_ty);
                    let elem_sz = self.llvm_sizeof(&elem_ty).max(1);
                    let bytes = if elem_sz == 1 {
                        cnt.clone()
                    } else {
                        let b = self.next_tmp();
                        let _ = writeln!(self.out, "  {b} = mul i64 {cnt}, {elem_sz}");
                        b
                    };
                    let buf = self.next_tmp();
                    let _ = writeln!(self.out, "  {buf} = call ptr @malloc(i64 {bytes})");
                    if elem_ty == "i8" {
                        let v32 = self.next_tmp();
                        let _ = writeln!(self.out, "  {v32} = zext i8 {val} to i32");
                        let _ = writeln!(
                            self.out,
                            "  call ptr @memset(ptr {buf}, i32 {v32}, i64 {cnt})"
                        );
                    } else {
                        let idx_ptr = self.next_tmp();
                        let _ = writeln!(self.out, "  {idx_ptr} = alloca i64");
                        let _ = writeln!(self.out, "  store i64 0, ptr {idx_ptr}");
                        let cond_lbl = self.next_lbl("vfill_cond");
                        let body_lbl = self.next_lbl("vfill_body");
                        let done_lbl = self.next_lbl("vfill_done");
                        let _ = writeln!(self.out, "  br label %{cond_lbl}");
                        self.emit_lbl(&cond_lbl);
                        let cur = self.next_tmp();
                        let _ = writeln!(self.out, "  {cur} = load i64, ptr {idx_ptr}");
                        let cmp = self.next_tmp();
                        let _ = writeln!(self.out, "  {cmp} = icmp ult i64 {cur}, {cnt}");
                        let _ = writeln!(
                            self.out,
                            "  br i1 {cmp}, label %{body_lbl}, label %{done_lbl}"
                        );
                        self.emit_lbl(&body_lbl);
                        let slot = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {slot} = getelementptr inbounds {elem_ty}, ptr {buf}, i64 {cur}"
                        );
                        let _ = writeln!(self.out, "  store {elem_ty} {val}, ptr {slot}");
                        let nxt = self.next_tmp();
                        let _ = writeln!(self.out, "  {nxt} = add i64 {cur}, 1");
                        let _ = writeln!(self.out, "  store i64 {nxt}, ptr {idx_ptr}");
                        let _ = writeln!(self.out, "  br label %{cond_lbl}");
                        self.emit_lbl(&done_lbl);
                    }
                    let v0 = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {v0} = insertvalue {vec_ty} undef, ptr {buf}, 0"
                    );
                    let v1 = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {v1} = insertvalue {vec_ty} {v0}, i64 {cnt}, 1"
                    );
                    let v2 = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {v2} = insertvalue {vec_ty} {v1}, i64 {cnt}, 2"
                    );
                    return Ok((v2, vec_ty));
                }
                if name == "from"
                    && (m == "Vec" || m.starts_with("Vec__"))
                    && let Some(first_arg) = args.first()
                    && let Expr::Array(items) = &first_arg.value
                {
                    let vec_ty = format!("%struct.{m}");
                    let elem_ty = self.vec_elem_llvm_ty(&vec_ty).unwrap_or_else(|| {
                        items
                            .first()
                            .and_then(|it| {
                                self.sema_expr_type(it)
                                    .and_then(|t| self.sema_type_to_llvm(t))
                            })
                            .unwrap_or_else(|| "i64".to_string())
                    });
                    let elem_sz = self.llvm_sizeof(&elem_ty).max(1);
                    let len = items.len();
                    let cap = len.max(4);
                    let bytes = (cap as i64) * elem_sz;
                    let buf = self.next_tmp();
                    let _ = writeln!(self.out, "  {buf} = call ptr @malloc(i64 {bytes})");
                    for (idx, it) in items.iter().enumerate() {
                        let (ir, it_ty) = self.emit_expr(it)?;
                        let coerced = self.coerce(&ir, &it_ty, &elem_ty);
                        let slot = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {slot} = getelementptr inbounds {elem_ty}, ptr {buf}, i64 {idx}"
                        );
                        let _ = writeln!(self.out, "  store {elem_ty} {coerced}, ptr {slot}");
                    }
                    let v0 = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {v0} = insertvalue {vec_ty} undef, ptr {buf}, 0"
                    );
                    let v1 = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {v1} = insertvalue {vec_ty} {v0}, i64 {len}, 1"
                    );
                    let v2 = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {v2} = insertvalue {vec_ty} {v1}, i64 {cap}, 2"
                    );
                    return Ok((v2, vec_ty));
                }
            }
            // Instance method call: obj.method(args...)
            let (or, ot) = self.emit_expr(obj)?;
            if matches!(
                name.as_str(),
                "wrapping_add"
                    | "wrapping_sub"
                    | "wrapping_mul"
                    | "saturating_add"
                    | "saturating_sub"
                    | "saturating_mul"
                    | "checked_add"
                    | "checked_sub"
                    | "checked_mul"
            ) && args.len() == 1
            {
                let (rr, rt) = self.emit_expr(&args[0].value)?;
                let rhs = self.coerce(&rr, &rt, &ot);
                let is_uns = self.expr_is_unsigned(obj) || self.expr_is_unsigned(&args[0].value);
                if name.starts_with("wrapping_") {
                    let llvm_op = match name.as_str() {
                        "wrapping_add" => "add",
                        "wrapping_sub" => "sub",
                        "wrapping_mul" => "mul",
                        _ => unreachable!(),
                    };
                    let res = self.next_tmp();
                    let _ = writeln!(self.out, "  {res} = {llvm_op} {ot} {or}, {rhs}");
                    return Ok((res, ot));
                }
                let kind = if name.ends_with("add") {
                    "add"
                } else if name.ends_with("sub") {
                    "sub"
                } else {
                    "mul"
                };
                let prefix = if is_uns { "u" } else { "s" };
                let intr = format!("{prefix}{kind}");
                self.overflow_intrinsics.insert((intr.clone(), ot.clone()));
                let pair = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {pair} = call {{ {ot}, i1 }} @llvm.{intr}.with.overflow.{ot}({ot} {or}, {ot} {rhs})"
                );
                let val = self.next_tmp();
                let _ = writeln!(self.out, "  {val} = extractvalue {{ {ot}, i1 }} {pair}, 0");
                let ov = self.next_tmp();
                let _ = writeln!(self.out, "  {ov} = extractvalue {{ {ot}, i1 }} {pair}, 1");
                if name.starts_with("checked_") {
                    let is_some = self.next_tmp();
                    let _ = writeln!(self.out, "  {is_some} = xor i1 {ov}, true");
                    return Ok(self.pack_option_enum(&is_some, &val, &ot, is_uns));
                }
                let clamp_val = if is_uns {
                    if kind == "sub" {
                        "0".to_string()
                    } else {
                        "-1".to_string()
                    }
                } else {
                    let is_neg = self.next_tmp();
                    let _ = writeln!(self.out, "  {is_neg} = icmp slt {ot} {or}, 0");
                    let min_v = match ot.as_str() {
                        "i8" => "-128",
                        "i16" => "-32768",
                        "i32" => "-2147483648",
                        _ => "-9223372036854775808",
                    };
                    let max_v = match ot.as_str() {
                        "i8" => "127",
                        "i16" => "32767",
                        "i32" => "2147483647",
                        _ => "9223372036854775807",
                    };
                    let cv = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {cv} = select i1 {is_neg}, {ot} {min_v}, {ot} {max_v}"
                    );
                    cv
                };
                let res = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {res} = select i1 {ov}, {ot} {clamp_val}, {ot} {val}"
                );
                return Ok((res, ot));
            }
            if ot == "i32"
                && matches!(
                    name.as_str(),
                    "local_port" | "accept" | "read" | "write_all" | "close"
                )
            {
                self.uses_rt = true;
                match name.as_str() {
                    "local_port" => {
                        let res = self.next_tmp();
                        let _ =
                            writeln!(self.out, "  {res} = call i16 @zev_tcp_local_port(i32 {or})");
                        return Ok((res, "i16".to_string()));
                    }
                    "accept" => {
                        let res = self.next_tmp();
                        let _ = writeln!(self.out, "  {res} = call i32 @zev_tcp_accept(i32 {or})");
                        return Ok((res, "i32".to_string()));
                    }
                    "read" if !args.is_empty() => {
                        let (br, _) = self.emit_expr(&args[0].value)?;
                        let bptr = self.next_tmp();
                        let _ =
                            writeln!(self.out, "  {bptr} = extractvalue {{ ptr, i64 }} {br}, 0");
                        let blen = self.next_tmp();
                        let _ =
                            writeln!(self.out, "  {blen} = extractvalue {{ ptr, i64 }} {br}, 1");
                        let res = self.next_tmp();
                        self.uses_rt = true;
                        let _ = writeln!(
                            self.out,
                            "  {res} = call i64 @zev_tcp_read(i32 {or}, ptr {bptr}, i64 {blen})"
                        );
                        return Ok((res, "i64".to_string()));
                    }
                    "write_all" if !args.is_empty() => {
                        let (dr, _) = self.emit_expr(&args[0].value)?;
                        let dlen = self.next_tmp();
                        let _ = writeln!(self.out, "  {dlen} = call i64 @strlen(ptr {dr})");
                        let res = self.next_tmp();
                        self.uses_rt = true;
                        let _ = writeln!(
                            self.out,
                            "  {res} = call i64 @zev_tcp_write(i32 {or}, ptr {dr}, i64 {dlen})"
                        );
                        return Ok((res, "i64".to_string()));
                    }
                    "close" => {
                        self.uses_rt = true;
                        let _ = writeln!(self.out, "  call i32 @zev_tcp_close(i32 {or})");
                        return Ok(("0".to_string(), "void".to_string()));
                    }
                    _ => {}
                }
            }
            if ot == "ptr"
                && matches!(
                    name.as_str(),
                    "send" | "try_send" | "recv" | "try_recv" | "close" | "free"
                )
            {
                let ch_elem = match obj.as_ref() {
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
                };
                if let Some(elem_ty) = ch_elem {
                    self.uses_rt = true;
                    match name.as_str() {
                        "send" if !args.is_empty() => {
                            let (vr, vt) = self.emit_expr(&args[0].value)?;
                            let cv = self.coerce(&vr, &vt, &elem_ty);
                            let tmp = self.next_tmp();
                            let _ = writeln!(self.out, "  {tmp} = alloca {elem_ty}");
                            let _ = writeln!(self.out, "  store {elem_ty} {cv}, ptr {tmp}");
                            let sent = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {sent} = call zeroext i1 @zev_chan_send(ptr {or}, ptr {tmp})"
                            );
                            return Ok((sent, "i1".to_string()));
                        }
                        "try_send" if !args.is_empty() => {
                            let (vr, vt) = self.emit_expr(&args[0].value)?;
                            let cv = self.coerce(&vr, &vt, &elem_ty);
                            let tmp = self.next_tmp();
                            let _ = writeln!(self.out, "  {tmp} = alloca {elem_ty}");
                            let _ = writeln!(self.out, "  store {elem_ty} {cv}, ptr {tmp}");
                            let res = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {res} = call zeroext i1 @zev_chan_try_send(ptr {or}, ptr {tmp})"
                            );
                            return Ok((res, "i1".to_string()));
                        }
                        "recv" => {
                            let tmp = self.next_tmp();
                            let _ = writeln!(self.out, "  {tmp} = alloca {elem_ty}");
                            let ok = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {ok} = call zeroext i1 @zev_chan_recv_opt(ptr {or}, ptr {tmp})"
                            );
                            let val = self.next_tmp();
                            let _ = writeln!(self.out, "  {val} = load {elem_ty}, ptr {tmp}");
                            return Ok(self.pack_option_enum(&ok, &val, &elem_ty, false));
                        }
                        "try_recv" => {
                            let tmp = self.next_tmp();
                            let _ = writeln!(self.out, "  {tmp} = alloca {elem_ty}");
                            let ok = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {ok} = call zeroext i1 @zev_chan_try_recv(ptr {or}, ptr {tmp})"
                            );
                            let val = self.next_tmp();
                            let _ = writeln!(self.out, "  {val} = load {elem_ty}, ptr {tmp}");
                            return Ok(self.pack_option_enum(&ok, &val, &elem_ty, false));
                        }
                        "close" => {
                            let _ = writeln!(self.out, "  call void @zev_chan_close(ptr {or})");
                            return Ok(("0".to_string(), "void".to_string()));
                        }
                        "free" => {
                            let _ = writeln!(self.out, "  call void @zev_chan_free(ptr {or})");
                            return Ok(("0".to_string(), "void".to_string()));
                        }
                        _ => {}
                    }
                }
            }
            if ot == "{ ptr, i64, i64, i64 }" && matches!(name.as_str(), "rows" | "cols" | "len") {
                let idx = match name.as_str() {
                    "rows" => 1,
                    "cols" => 2,
                    _ => 3,
                };
                let res = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {res} = extractvalue {{ ptr, i64, i64, i64 }} {or}, {idx}"
                );
                return Ok((res, "i64".to_string()));
            }
            if ot == "ptr" && matches!(name.as_str(), "write_str" | "read" | "close") {
                match name.as_str() {
                    "write_str" if !args.is_empty() => {
                        let (sr, _) = self.emit_expr(&args[0].value)?;
                        let slen = self.next_tmp();
                        let _ = writeln!(self.out, "  {slen} = call i64 @strlen(ptr {sr})");
                        let _ = writeln!(
                            self.out,
                            "  call i64 @fwrite(ptr {sr}, i64 1, i64 {slen}, ptr {or})"
                        );
                        return Ok(("0".to_string(), "void".to_string()));
                    }
                    "read" if !args.is_empty() => {
                        let (br, _) = self.emit_expr(&args[0].value)?;
                        let bptr = self.next_tmp();
                        let _ =
                            writeln!(self.out, "  {bptr} = extractvalue {{ ptr, i64 }} {br}, 0");
                        let blen = self.next_tmp();
                        let _ =
                            writeln!(self.out, "  {blen} = extractvalue {{ ptr, i64 }} {br}, 1");
                        let res = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {res} = call i64 @fread(ptr {bptr}, i64 1, i64 {blen}, ptr {or})"
                        );
                        return Ok((res, "i64".to_string()));
                    }
                    "close" => {
                        let _ = writeln!(self.out, "  call i32 @fclose(ptr {or})");
                        return Ok(("0".to_string(), "void".to_string()));
                    }
                    _ => {}
                }
            }
            if ot.starts_with('<')
                && ot.ends_with('>')
                && matches!(
                    name.as_str(),
                    "sum" | "reduce_add" | "reduce_max" | "reduce_min"
                )
            {
                let inner = ot.trim_start_matches('<').trim_end_matches('>');
                let mut parts = inner.split(" x ");
                let lanes = parts
                    .next()
                    .and_then(|s| s.trim().parse::<usize>().ok())
                    .unwrap_or(4);
                let elem_ty = parts.next().unwrap_or("float").trim();
                let is_f = elem_ty == "float" || elem_ty == "double";
                let mut acc = self.next_tmp();
                let _ = writeln!(self.out, "  {acc} = extractelement {ot} {or}, i32 0");
                for idx in 1..lanes {
                    let e = self.next_tmp();
                    let _ = writeln!(self.out, "  {e} = extractelement {ot} {or}, i32 {idx}");
                    let nxt = self.next_tmp();
                    if name == "reduce_max" || name == "reduce_min" {
                        let cmp = self.next_tmp();
                        let is_vec_uns = !is_f && self.expr_is_unsigned(obj);
                        let pred = match (name.as_str(), is_f, is_vec_uns) {
                            ("reduce_max", true, _) => "fcmp ogt",
                            ("reduce_min", true, _) => "fcmp olt",
                            ("reduce_max", false, true) => "icmp ugt",
                            ("reduce_min", false, true) => "icmp ult",
                            ("reduce_max", false, false) => "icmp sgt",
                            _ => "icmp slt",
                        };
                        let _ = writeln!(self.out, "  {cmp} = {pred} {elem_ty} {e}, {acc}");
                        let _ = writeln!(
                            self.out,
                            "  {nxt} = select i1 {cmp}, {elem_ty} {e}, {elem_ty} {acc}"
                        );
                    } else {
                        let add_op = if is_f { "fadd" } else { "add" };
                        let _ = writeln!(self.out, "  {nxt} = {add_op} {elem_ty} {acc}, {e}");
                    }
                    acc = nxt;
                }
                return Ok((acc, elem_ty.to_string()));
            }
            let recv_name_opt: Option<String> = ot
                .strip_prefix("%struct.")
                .or_else(|| ot.strip_prefix("%enum."))
                .map(str::to_string)
                .or_else(|| {
                    if let Expr::Ident(vn) = obj.as_ref()
                        && let Some(TypeExpr::Named { name: tn, .. }) = self.var_type_exprs.get(vn)
                    {
                        return Some(tn.clone());
                    }
                    match ot.as_str() {
                        "i1" => Some("bool".to_string()),
                        "i8" => Some("u8".to_string()),
                        "i32" => Some("i32".to_string()),
                        "i64" => Some("i64".to_string()),
                        "ptr" => Some("str".to_string()),
                        _ => None,
                    }
                });
            if let Some(sname) = recv_name_opt.as_deref() {
                if let Some(TypeExpr::Fn {
                    params: fp,
                    ret: fr,
                }) = self
                    .struct_field_type_exprs
                    .get(&(sname.to_string(), name.clone()))
                    .cloned()
                    && let Some(fdefs) = self.structs.get(sname)
                    && let Some((fidx, _)) =
                        fdefs.iter().enumerate().find(|(_, (fnm, _))| fnm == name)
                {
                    let fn_pair = self.next_tmp();
                    let _ = writeln!(self.out, "  {fn_pair} = extractvalue {ot} {or}, {fidx}");
                    let fn_ptr = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {fn_ptr} = extractvalue {{ ptr, ptr }} {fn_pair}, 0"
                    );
                    let env_ptr = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {env_ptr} = extractvalue {{ ptr, ptr }} {fn_pair}, 1"
                    );
                    let ptys: Vec<String> = fp.iter().map(|t| self.llvm_ty(t)).collect();
                    let rty = self.llvm_ty(&fr);
                    let mut cargs = vec![format!("ptr {env_ptr}")];
                    for (idx, a) in args.iter().enumerate() {
                        let (ar, at) = self.emit_expr(&a.value)?;
                        let target = ptys.get(idx).cloned().unwrap_or(at.clone());
                        let coerced = self.coerce(&ar, &at, &target);
                        cargs.push(format!("{target} {coerced}"));
                    }
                    if rty == "void" {
                        let _ = writeln!(self.out, "  call void {fn_ptr}({})", cargs.join(", "));
                        return Ok(("0".to_string(), "void".to_string()));
                    } else {
                        let res = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {res} = call {rty} {fn_ptr}({})",
                            cargs.join(", ")
                        );
                        return Ok((res, rty));
                    }
                }
                if let Some(minfo) = self
                    .impl_methods
                    .get(&(sname.to_string(), name.clone()))
                    .cloned()
                    && minfo.has_self
                {
                    let mut cargs = Vec::new();
                    if minfo.mut_self {
                        if let Some((lptr, _)) = self.emit_lvalue_ptr(obj.as_ref())? {
                            cargs.push(format!("ptr {lptr}"));
                        }
                    } else {
                        cargs.push(format!("{ot} {or}"));
                    }
                    let mut_flags = self
                        .fn_mut_params
                        .get(&minfo.ir_name)
                        .cloned()
                        .unwrap_or_default();
                    let param_tys = self
                        .fn_param_types
                        .get(&minfo.ir_name)
                        .cloned()
                        .unwrap_or_default();
                    let rest_args = self.emit_call_args(args, &mut_flags, &param_tys, false)?;
                    cargs.extend(rest_args);
                    if minfo.ret_ty == "void" {
                        let _ = writeln!(
                            self.out,
                            "  call void @{}({})",
                            minfo.ir_name,
                            cargs.join(", ")
                        );
                        return Ok(("0".to_string(), "void".to_string()));
                    } else {
                        let res = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {res} = call {} @{}({})",
                            minfo.ret_ty,
                            minfo.ir_name,
                            cargs.join(", ")
                        );
                        return Ok((res, minfo.ret_ty));
                    }
                }
            }
        }
        if let Expr::GenericRef {
            name: fname,
            args: gargs,
            ..
        } = callee
        {
            if fname == "bitcast" && !args.is_empty() {
                let dst_ty = gargs
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.llvm_ty(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "i64".to_string());
                let (sr, st) = self.emit_expr(&args[0].value)?;
                if st == dst_ty {
                    return Ok((sr, dst_ty));
                }
                let res = self.next_tmp();
                let cast_op = if st == "ptr" && dst_ty != "ptr" {
                    "ptrtoint"
                } else if st != "ptr" && dst_ty == "ptr" {
                    "inttoptr"
                } else {
                    "bitcast"
                };
                let _ = writeln!(self.out, "  {res} = {cast_op} {st} {sr} to {dst_ty}");
                return Ok((res, dst_ty));
            }
            if fname == "try_cast"
                && !args.is_empty()
                && let Some(TypeArg::Type(dst_te)) = gargs.first()
            {
                return self.emit_try_cast(dst_te, &args[0].value);
            }
            if fname == "sizeof" {
                let sz = gargs
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.llvm_sizeof(&self.llvm_ty(t))),
                        _ => None,
                    })
                    .unwrap_or(8);
                return Ok((sz.to_string(), "i64".to_string()));
            }
        }
        if let Expr::Ident(fname) = callee {
            if fname == "__zev_scope_join_slot" && !args.is_empty() {
                self.uses_rt = true;
                let (sp, _) = self.emit_expr(&args[0].value)?;
                let _ = writeln!(self.out, "  call void @zev_scope_join(ptr {sp})");
                return Ok(("0".to_string(), "void".to_string()));
            }
            if fname == "try_cast"
                && !args.is_empty()
                && let Some(TypeArg::Type(dst_te)) = type_args.first()
            {
                return self.emit_try_cast(dst_te, &args[0].value);
            }
            if fname == "sizeof" {
                let sz = type_args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.llvm_sizeof(&self.llvm_ty(t))),
                        _ => None,
                    })
                    .unwrap_or(8);
                return Ok((sz.to_string(), "i64".to_string()));
            }
            if matches!(fname.as_str(), "println" | "print" | "eprintln") {
                let nl = fname != "print";
                let to_stderr = fname == "eprintln";
                let _ = self.emit_print_call(args, nl, to_stderr)?;
                return Ok(("0".to_string(), "void".to_string()));
            }
            if fname == "memcpy" && args.len() == 3 {
                let (dr, dt) = self.emit_expr(&args[0].value)?;
                let (sr, st) = self.emit_expr(&args[1].value)?;
                let (nr, nt) = self.emit_expr(&args[2].value)?;
                let dp = self.coerce(&dr, &dt, "ptr");
                let sp = self.coerce(&sr, &st, "ptr");
                let n64 = self.coerce(&nr, &nt, "i64");
                let _ = writeln!(
                    self.out,
                    "  call void @llvm.memcpy.p0.p0.i64(ptr {dp}, ptr {sp}, i64 {n64}, i1 false)"
                );
                return Ok((dp, "ptr".to_string()));
            }
            if fname == "panic" {
                self.uses_rt = true;
                let msg_ptr = if let Some(a) = args.first() {
                    let (mr, mt) = self.emit_expr(&a.value)?;
                    self.coerce(&mr, &mt, "ptr")
                } else {
                    let (g, _) = self.add_global_str("panic");
                    g
                };
                let _ = writeln!(self.out, "  call void @zev_panic(ptr {msg_ptr})");
                self.out.push_str("  unreachable\n");
                return Ok(("0".to_string(), "void".to_string()));
            }
            if fname == "assert" && !args.is_empty() {
                let (cr, ct) = self.emit_expr(&args[0].value)?;
                let cbool = self.coerce(&cr, &ct, "i1");
                let ok_lbl = self.next_lbl("assert_ok");
                let fail_lbl = self.next_lbl("assert_fail");
                let _ = writeln!(
                    self.out,
                    "  br i1 {cbool}, label %{ok_lbl}, label %{fail_lbl}"
                );
                self.emit_lbl(&fail_lbl);
                self.out.push_str("  call void @abort()\n  unreachable\n");
                self.emit_lbl(&ok_lbl);
                return Ok(("0".to_string(), "void".to_string()));
            }
            if let Some((ptys, rty)) = self.fn_var_sigs.get(fname).cloned() {
                let (fn_pair, _) = self.emit_expr(callee)?;
                let fn_ptr = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {fn_ptr} = extractvalue {{ ptr, ptr }} {fn_pair}, 0"
                );
                let env_ptr = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {env_ptr} = extractvalue {{ ptr, ptr }} {fn_pair}, 1"
                );
                let mut cargs = vec![format!("ptr {env_ptr}")];
                for (idx, a) in args.iter().enumerate() {
                    let (ar, at) = self.emit_expr(&a.value)?;
                    let target = ptys.get(idx).cloned().unwrap_or(at.clone());
                    let coerced = self.coerce(&ar, &at, &target);
                    cargs.push(format!("{target} {coerced}"));
                }
                if rty == "void" {
                    let _ = writeln!(self.out, "  call void {fn_ptr}({})", cargs.join(", "));
                    return Ok(("0".to_string(), "void".to_string()));
                } else {
                    let res = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {res} = call {rty} {fn_ptr}({})",
                        cargs.join(", ")
                    );
                    return Ok((res, rty));
                }
            }
            if (fname == "ok" || fname == "err")
                && args.len() == 1
                && let Some(TypeExpr::ErrorUnion { ok, err }) = self.current_ret_type_expr.clone()
            {
                let eu_ty = self.llvm_ty(&TypeExpr::ErrorUnion {
                    ok: ok.clone(),
                    err: err.clone(),
                });
                let (vr, vt) = self.emit_expr(&args[0].value)?;
                let target_ty = if fname == "ok" {
                    self.llvm_ty(&ok)
                } else {
                    self.llvm_ty(&err)
                };
                let coerced = self.coerce(&vr, &vt, &target_ty);
                let tmp = self.next_tmp();
                let _ = writeln!(self.out, "  {tmp} = alloca {eu_ty}");
                let _ = writeln!(self.out, "  store {eu_ty} zeroinitializer, ptr {tmp}");
                let tag_ptr = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {tag_ptr} = getelementptr inbounds {eu_ty}, ptr {tmp}, i32 0, i32 0"
                );
                let tag_val = if fname == "ok" { "0" } else { "1" };
                let _ = writeln!(self.out, "  store i1 {tag_val}, ptr {tag_ptr}");
                if target_ty != "void" {
                    let pay_ptr = self.next_tmp();
                    let _ = writeln!(
                        self.out,
                        "  {pay_ptr} = getelementptr inbounds {eu_ty}, ptr {tmp}, i32 0, i32 1"
                    );
                    let _ = writeln!(self.out, "  store {target_ty} {coerced}, ptr {pay_ptr}");
                }
                let loaded = self.next_tmp();
                let _ = writeln!(self.out, "  {loaded} = load {eu_ty}, ptr {tmp}");
                return Ok((loaded, eu_ty));
            }
            if fname == "Some" && args.len() == 1 && !self.fn_sigs.contains_key("Some") {
                let (vr, vt) = self.emit_expr(&args[0].value)?;
                return Ok(self.pack_option_enum("1", &vr, &vt, false));
            }
            let resolved_name = if let Some(cm) = &self.current_module {
                let mangled = format!("__zev_mod_{cm}__{fname}");
                if self.fn_sigs.contains_key(&mangled) {
                    mangled
                } else {
                    self.bare_fn_targets
                        .get(fname)
                        .cloned()
                        .unwrap_or_else(|| fname.clone())
                }
            } else {
                self.bare_fn_targets
                    .get(fname)
                    .cloned()
                    .unwrap_or_else(|| fname.clone())
            };
            let ret = self
                .fn_sigs
                .get(&resolved_name)
                .cloned()
                .unwrap_or_else(|| "i64".to_string());
            if resolved_name.starts_with("zev_") {
                self.uses_rt = true;
            }
            let mut_flags = self
                .fn_mut_params
                .get(&resolved_name)
                .cloned()
                .unwrap_or_default();
            let param_tys = self
                .fn_param_types
                .get(&resolved_name)
                .cloned()
                .unwrap_or_default();
            let pack_c_abi = self.c_abi_exports && self.pub_fns.contains(&resolved_name);
            let cargs = self.emit_call_args(args, &mut_flags, &param_tys, pack_c_abi)?;
            if ret == "void" {
                let _ = writeln!(
                    self.out,
                    "  call void @{resolved_name}({})",
                    cargs.join(", ")
                );
                return Ok(("0".to_string(), "void".to_string()));
            } else {
                let res = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {res} = call {ret} @{resolved_name}({})",
                    cargs.join(", ")
                );
                return Ok((res, ret));
            }
        }
        Err(format!(
            "unsupported call `{callee:?}` in Stage 2 LLVM IR emitter"
        ))
    }

    fn emit_print_call(
        &mut self,
        args: &[CallArg],
        newline: bool,
        to_stderr: bool,
    ) -> Result<(String, String), String> {
        let Some(a) = args.first() else {
            return Ok(("0".to_string(), "void".to_string()));
        };
        let nl = if newline { "\n" } else { "" };
        let (ar, at) = self.emit_expr(&a.value)?;
        let (fmt_str, arg_ty, arg_val) = if at == "ptr" {
            (format!("%s{nl}"), "ptr".to_string(), ar)
        } else if at == "%struct.String" {
            let sp = self.next_tmp();
            let _ = writeln!(self.out, "  {sp} = extractvalue %struct.String {ar}, 0");
            (format!("%s{nl}"), "ptr".to_string(), sp)
        } else if let Some(sname) = at
            .strip_prefix("%struct.")
            .or_else(|| at.strip_prefix("%enum."))
            && let Some(minfo) =
                self.impl_methods.get(&(sname.to_string(), "display".to_string())).cloned()
        {
            let disp = self.next_tmp();
            let _ = writeln!(
                self.out,
                "  {disp} = call {} @{}({at} {ar})",
                minfo.ret_ty, minfo.ir_name
            );
            let sp = if minfo.ret_ty == "%struct.String" {
                let p = self.next_tmp();
                let _ = writeln!(
                    self.out,
                    "  {p} = extractvalue %struct.String {disp}, 0"
                );
                p
            } else {
                disp
            };
            (format!("%s{nl}"), "ptr".to_string(), sp)
        } else if at == "i1" {
            let (ts, _) = self.add_global_str("true");
            let (fs, _) = self.add_global_str("false");
            let sel = self.next_tmp();
            let _ = writeln!(self.out, "  {sel} = select i1 {ar}, ptr {ts}, ptr {fs}");
            (format!("%s{nl}"), "ptr".to_string(), sel)
        } else if matches!(
            self.sema_expr_type(&a.value),
            Some(zev_sema::types::Type::Char)
        ) {
            (format!("%c{nl}"), "i32".to_string(), ar)
        } else if matches!(at.as_str(), "double" | "float" | "half" | "bfloat") {
            let ext = if at != "double" {
                let tmp = self.next_tmp();
                let _ = writeln!(self.out, "  {tmp} = fpext {at} {ar} to double");
                tmp
            } else {
                ar
            };
            (format!("%g{nl}"), "double".to_string(), ext)
        } else if self.expr_is_unsigned(&a.value) {
            let ext = if at == "i64" {
                ar
            } else {
                let tmp = self.next_tmp();
                let _ = writeln!(self.out, "  {tmp} = zext {at} {ar} to i64");
                tmp
            };
            (format!("%llu{nl}"), "i64".to_string(), ext)
        } else {
            let ext = self.coerce(&ar, &at, "i64");
            (format!("%lld{nl}"), "i64".to_string(), ext)
        };
        if to_stderr {
            self.uses_rt = true;
            let nl_flag = if newline { 1 } else { 0 };
            let str_ptr = match arg_ty.as_str() {
                "ptr" => arg_val,
                "double" => {
                    let p = self.next_tmp();
                    let _ = writeln!(self.out, "  {p} = call ptr @zev_fmt_f64(double {arg_val})");
                    p
                }
                "i64" if fmt_str.starts_with("%llu") => {
                    let p = self.next_tmp();
                    let _ = writeln!(self.out, "  {p} = call ptr @zev_fmt_u64(i64 {arg_val})");
                    p
                }
                _ => {
                    let iv = self.coerce(&arg_val, &arg_ty, "i64");
                    let p = self.next_tmp();
                    let _ = writeln!(self.out, "  {p} = call ptr @zev_fmt_i64(i64 {iv})");
                    p
                }
            };
            let _ = writeln!(self.out, "  call void @zev_eprint(ptr {str_ptr}, i32 {nl_flag})");
            return Ok(("0".to_string(), "void".to_string()));
        }
        let (gfmt, _) = self.add_global_str(&fmt_str);
        let res = self.next_tmp();
        let _ = writeln!(
            self.out,
            "  {res} = call i32 (ptr, ...) @printf(ptr {gfmt}, {arg_ty} {arg_val})"
        );
        Ok((res, "i32".to_string()))
    }
}
