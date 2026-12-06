use zev_syntax::ast::*;

use crate::c_emit::CEmitter;

impl CEmitter {
    pub(super) fn try_emit_gpu_npu_call(
        &mut self,
        obj: &Expr,
        name: &str,
        type_args: &[TypeArg],
        args: &[CallArg],
    ) -> Result<Option<String>, String> {
        if (name == "len" || name == "rows" || name == "cols")
            && args.is_empty()
            && matches!(self.infer_type_expr(obj), Some(TypeExpr::Named { name: ref tn, .. }) if tn == "Tensor")
        {
            let o = self.emit_expr_str(obj)?;
            return Ok(Some(format!("((size_t)({o}.{name}))")));
        }

        if let Expr::GenericRef { name: gname, args: gargs } = obj {
            if gname == "Tensor" {
                let elem_c = gargs
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.c_type(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "float".to_string());
                let dims: Vec<String> = gargs
                    .iter()
                    .skip(1)
                    .filter_map(|a| match a {
                        TypeArg::Int(n) => Some(n.clone()),
                        _ => None,
                    })
                    .collect();
                let rows = dims.first().cloned().unwrap_or_else(|| "1".to_string());
                let cols = dims.get(1).cloned().unwrap_or_else(|| "1".to_string());
                let tinfo = self.get_or_register_tensor(&elem_c);
                if name == "zeros" {
                    return Ok(Some(format!(
                        "{}( (size_t)({rows}), (size_t)({cols}) )",
                        tinfo.new_fn
                    )));
                }
                if name == "from_slice" && !args.is_empty() {
                    let s = self.emit_expr_str(&args[0].value)?;
                    return Ok(Some(format!(
                        "{}( (size_t)({rows}), (size_t)({cols}), {s} )",
                        tinfo.from_slice_fn
                    )));
                }
            }
        }

        if let Expr::Ident(mod_name) = obj {
            if mod_name == "npu" && name == "matmul" && args.len() >= 2 {
                let elem_c = self
                    .infer_type_expr(&args[0].value)
                    .and_then(|t| match t {
                        TypeExpr::Named { args: targs, .. } => targs.first().and_then(|a| match a {
                            TypeArg::Type(ty) => Some(self.c_type(ty)),
                            _ => None,
                        }),
                        _ => None,
                    })
                    .unwrap_or_else(|| "float".to_string());
                let tinfo = self.get_or_register_tensor(&elem_c);
                let a_s = self.emit_expr_str(&args[0].value)?;
                let b_s = self.emit_expr_str(&args[1].value)?;
                return Ok(Some(format!("{}({a_s}, {b_s})", tinfo.matmul_fn)));
            }
            if mod_name == "npu" && name == "relu" && !args.is_empty() {
                let elem_c = self
                    .infer_type_expr(&args[0].value)
                    .and_then(|t| match t {
                        TypeExpr::Named { args: targs, .. } => targs.first().and_then(|a| match a {
                            TypeArg::Type(ty) => Some(self.c_type(ty)),
                            _ => None,
                        }),
                        _ => None,
                    })
                    .unwrap_or_else(|| "float".to_string());
                let tinfo = self.get_or_register_tensor(&elem_c);
                let a_s = self.emit_expr_str(&args[0].value)?;
                return Ok(Some(format!("{}({a_s})", tinfo.relu_fn)));
            }
            if mod_name == "gpu" {
                match name {
                    "global_id" => return Ok(Some("__zev_gid".to_string())),
                    "local_id" => return Ok(Some("(__zev_gid % 64)".to_string())),
                    "group_id" => return Ok(Some("(__zev_gid / 64)".to_string())),
                    "barrier" => return Ok(Some("((void)0)".to_string())),
                    "default_device" => return Ok(Some("((int64_t)1)".to_string())),
                    _ => {}
                }
            }
            if (mod_name == "gpu"
                || matches!(self.infer_type_expr(obj), Some(TypeExpr::Named { name: ref tn, .. }) if tn == "GpuDevice"))
                && name == "launch"
                && args.len() >= 2
            {
                self.emit_gpu_launch_stmt(args)?;
                return Ok(Some("0".to_string()));
            }
            if matches!(self.infer_type_expr(obj), Some(TypeExpr::Named { name: ref tn, .. }) if tn == "GpuDevice")
                && name == "alloc"
            {
                let elem_c = type_args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.c_type(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "uint8_t".to_string());
                let count_s = args
                    .first()
                    .map(|a| self.emit_expr_str(&a.value))
                    .transpose()?
                    .unwrap_or_else(|| "1".to_string());
                let sinfo = self.get_or_register_slice(&elem_c);
                return Ok(Some(format!(
                    "({}){{ .ptr = ({elem_c}*)calloc((size_t)({count_s}), sizeof({elem_c})), .len = (size_t)({count_s}) }}",
                    sinfo.c_name
                )));
            }
            if matches!(self.infer_type_expr(obj), Some(TypeExpr::Named { name: ref tn, .. }) if tn == "GpuDevice")
                && name == "upload"
                && !args.is_empty()
            {
                let src_expr = &args[0].value;
                let elem_c = self
                    .slice_elem_c_of_expr(src_expr)
                    .unwrap_or_else(|| "uint8_t".to_string());
                let sinfo = self.get_or_register_slice(&elem_c);
                let src_s = self.emit_expr_str(src_expr)?;
                let tmp_src = self.next_tmp("dsrc");
                let tmp_ptr = self.next_tmp("dptr");
                self.pre_stmts
                    .push(format!("{} {tmp_src} = {src_s};", sinfo.c_name));
                self.pre_stmts.push(format!(
                    "{elem_c}* {tmp_ptr} = ({elem_c}*)malloc(sizeof({elem_c}) * {tmp_src}.len); if ({tmp_ptr} && {tmp_src}.len > 0) memcpy({tmp_ptr}, {tmp_src}.ptr, sizeof({elem_c}) * {tmp_src}.len);"
                ));
                return Ok(Some(format!(
                    "({}){{ .ptr = {tmp_ptr}, .len = {tmp_src}.len }}",
                    sinfo.c_name
                )));
            }
            if name == "download" && self.slice_elem_c_of_expr(obj).is_some() {
                let elem_c = self.slice_elem_c_of_expr(obj).unwrap();
                let sinfo = self.get_or_register_slice(&elem_c);
                let src_s = self.emit_expr_str(obj)?;
                let tmp_src = self.next_tmp("hsrc");
                let tmp_ptr = self.next_tmp("hptr");
                self.pre_stmts
                    .push(format!("{} {tmp_src} = {src_s};", sinfo.c_name));
                if let Some(a) = args.first() {
                    if let Expr::Ident(arena_name) = &a.value {
                        if self.active_regions.contains(arena_name) {
                            self.pre_stmts.push(format!(
                                "{elem_c}* {tmp_ptr} = ({elem_c}*)zev_arena_alloc(&{arena_name}, sizeof({elem_c}) * {tmp_src}.len, _Alignof({elem_c})); if ({tmp_ptr} && {tmp_src}.len > 0) memcpy({tmp_ptr}, {tmp_src}.ptr, sizeof({elem_c}) * {tmp_src}.len);"
                            ));
                            return Ok(Some(format!(
                                "({}){{ .ptr = {tmp_ptr}, .len = {tmp_src}.len }}",
                                sinfo.c_name
                            )));
                        }
                    }
                }
                self.pre_stmts.push(format!(
                    "{elem_c}* {tmp_ptr} = ({elem_c}*)malloc(sizeof({elem_c}) * {tmp_src}.len); if ({tmp_ptr} && {tmp_src}.len > 0) memcpy({tmp_ptr}, {tmp_src}.ptr, sizeof({elem_c}) * {tmp_src}.len);"
                ));
                return Ok(Some(format!(
                    "({}){{ .ptr = {tmp_ptr}, .len = {tmp_src}.len }}",
                    sinfo.c_name
                )));
            }
        }
        Ok(None)
    }

    pub(super) fn emit_gpu_launch_stmt(&mut self, args: &[CallArg]) -> Result<(), String> {
        let kernel_name = match &args[0].value {
            Expr::Ident(kn) => kn.clone(),
            other => self.emit_expr_str(other)?,
        };
        let (total_expr, arg_start) = if args.len() >= 4
            && (args[1].label.as_deref() == Some("grid")
                || args[2].label.as_deref() == Some("block"))
        {
            let g = self.emit_expr_str(&args[1].value)?;
            let b = self.emit_expr_str(&args[2].value)?;
            (format!("((size_t)({g}) * (size_t)({b}))"), 3)
        } else {
            let c = self.emit_expr_str(&args[1].value)?;
            (format!("((size_t)({c}))"), 2)
        };
        let mut kargs = Vec::new();
        if args.len() == arg_start + 1 {
            if let Expr::Tuple(items) = &args[arg_start].value {
                for item in items {
                    kargs.push(self.emit_expr_str(item)?);
                }
            } else {
                kargs.push(self.emit_call_arg_str(&args[arg_start])?);
            }
        } else {
            for a in &args[arg_start..] {
                kargs.push(self.emit_call_arg_str(a)?);
            }
        }
        let gvar = self.next_tmp("gid");
        let call_args = if kargs.is_empty() {
            gvar.clone()
        } else {
            format!("{gvar}, {}", kargs.join(", "))
        };

        let cpu_fallback = if let Some(gparams) = self.gpu_fn_params.get(&kernel_name).cloned() {
            let wid = self.tmp_counter;
            self.tmp_counter += 1;
            let struct_name = format!("ZevGpuArgs_{wid}");
            let worker_name = format!("zev_gpu_worker_{wid}");
            let mut fields = String::from("size_t start; size_t end;");
            let mut proto_params = String::from("size_t __zev_gid");
            let mut w_call_args = String::from("__gid");
            let mut init_fields = String::from(".start = __s, .end = __e");
            for (idx, ((cty, _), arg_expr)) in gparams.iter().zip(kargs.iter()).enumerate() {
                fields.push_str(&format!(" {cty} p{idx};"));
                proto_params.push_str(&format!(", {cty} p{idx}"));
                w_call_args.push_str(&format!(", __a->p{idx}"));
                init_fields.push_str(&format!(", .p{idx} = {arg_expr}"));
            }
            self.task_fns.push(format!(
                "void {kernel_name}({proto_params});\ntypedef struct {{ {fields} }} {struct_name};\nstatic void* {worker_name}(void* __raw) {{\n    {struct_name}* __a = ({struct_name}*)__raw;\n    for (size_t __gid = __a->start; __gid < __a->end; __gid++) {{ {kernel_name}({w_call_args}); }}\n    return NULL;\n}}"
            ));
            format!(
                "{{ size_t __total = {total_expr}; if (__total < 256) {{ for (size_t {gvar} = 0; {gvar} < __total; {gvar}++) {{ {kernel_name}({call_args}); }} }} else {{ long __ncpu = sysconf(_SC_NPROCESSORS_ONLN); size_t __nt = (__ncpu > 1) ? (size_t)__ncpu : 2; if (__nt > 16) __nt = 16; if (__nt > __total) __nt = __total; pthread_t __tids[16]; {struct_name} __wargs[16]; size_t __chunk = (__total + __nt - 1) / __nt; size_t __launched = 0; for (size_t __ti = 0; __ti < __nt; __ti++) {{ size_t __s = __ti * __chunk; if (__s >= __total) break; size_t __e = __s + __chunk; if (__e > __total) __e = __total; __wargs[__ti] = ({struct_name}){{ {init_fields} }}; pthread_create(&__tids[__ti], NULL, {worker_name}, &__wargs[__ti]); __launched++; }} for (size_t __ti = 0; __ti < __launched; __ti++) {{ pthread_join(__tids[__ti], NULL); }} }} }}"
            )
        } else {
            format!("for (size_t {gvar} = 0; {gvar} < {total_expr}; {gvar}++) {{ {kernel_name}({call_args}); }}")
        };

        if let Some(vk) = self.vk_kernels.get(&kernel_name).cloned() {
            let raw_vals: Vec<String> = if args.len() == arg_start + 1 {
                if let Expr::Tuple(items) = &args[arg_start].value {
                    items
                        .iter()
                        .map(|it| self.emit_expr_str(it))
                        .collect::<Result<Vec<_>, _>>()?
                } else {
                    vec![self.emit_expr_str(&args[arg_start].value)?]
                }
            } else {
                args[arg_start..]
                    .iter()
                    .map(|a| self.emit_expr_str(&a.value))
                    .collect::<Result<Vec<_>, _>>()?
            };
            let buf_arr = self.next_tmp("vkbufs");
            let mut buf_inits = Vec::new();
            let mut push_fields = Vec::new();
            let mut push_vals = Vec::new();
            for (p_idx, kind) in vk.param_order.iter().enumerate() {
                if let Some(val_expr) = raw_vals.get(p_idx) {
                    match kind {
                        crate::gpu_vk::VkParamKind::Buffer(bidx) => {
                            let wb = vk.buffer_params[*bidx];
                            buf_inits.push(format!(
                                "{{ .ptr = (void*)({val_expr}).ptr, .byte_len = ({val_expr}).len * sizeof(*({val_expr}).ptr), .writeback = {wb} }}"
                            ));
                        }
                        crate::gpu_vk::VkParamKind::Scalar(sidx) => {
                            let (c_ty, _) = &vk.scalar_params[*sidx];
                            let fname = format!("f{sidx}");
                            push_fields.push(format!("{c_ty} {fname};"));
                            push_vals.push(format!("({c_ty})({val_expr})"));
                        }
                    }
                }
            }
            self.pre_stmts.push(format!(
                "ZevVkBuf {buf_arr}[] = {{ {} }};",
                buf_inits.join(", ")
            ));
            let (push_ptr, push_sz) = if push_fields.is_empty() {
                ("NULL".to_string(), "0".to_string())
            } else {
                let pvar = self.next_tmp("vkpc");
                self.pre_stmts.push(format!(
                    "struct {{ {} }} {pvar} = {{ {} }};",
                    push_fields.join(" "),
                    push_vals.join(", ")
                ));
                (format!("&{pvar}"), format!("(uint32_t)sizeof({pvar})"))
            };
            self.pre_stmts.push(format!(
                "if (!zev_vk_dispatch(zev_spv_{kernel_name}, sizeof(zev_spv_{kernel_name}), (uint32_t)({total_expr}), {buf_arr}, {}, {push_ptr}, {push_sz})) {cpu_fallback}",
                buf_inits.len()
            ));
        } else {
            self.pre_stmts.push(cpu_fallback);
        }
        Ok(())
    }
}
