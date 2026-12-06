use zev_syntax::ast::*;

use crate::c_emit::CEmitter;

impl CEmitter {
    pub(super) fn emit_expr_str(&mut self, expr: &Expr) -> Result<String, String> {
        Ok(match expr {
            Expr::Int(n) => n
                .split('_')
                .filter(|p| {
                    !matches!(
                        *p,
                        "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "usize" | "isize"
                    )
                })
                .collect::<Vec<_>>()
                .join(""),
            Expr::Float(f) => f
                .split('_')
                .filter(|p| !matches!(*p, "f16" | "bf16" | "f32" | "f64"))
                .collect::<Vec<_>>()
                .join(""),
            Expr::String(s) => {
                let mut out = String::from("\"");
                for ch in s.chars() {
                    match ch {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\t' => out.push_str("\\t"),
                        '\0' => out.push_str("\\0"),
                        c => out.push(c),
                    }
                }
                out.push('"');
                out
            }
            Expr::Char(c) => format!("'{}'", c.escape_default()),
            Expr::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Expr::SelfVal => {
                if self.mut_vars.contains("self") {
                    "(*self)".to_string()
                } else {
                    "self".to_string()
                }
            }
            Expr::Ident(name) => {
                if self.mut_vars.contains(name) {
                    format!("(*{name})")
                } else {
                    name.clone()
                }
            }
            Expr::Try(inner) => {
                let inner_ty = self.infer_type_expr(inner);
                let inner_c_ty = inner_ty
                    .as_ref()
                    .map(|t| self.c_type(t))
                    .unwrap_or_else(|| "int64_t".to_string());
                let inner_str = self.emit_expr_str(inner)?;
                let tmp = self.next_tmp("try");
                self.pre_stmts.push(format!("{inner_c_ty} {tmp} = {inner_str};"));

                let ret_c = self
                    .current_fn_ret
                    .as_ref()
                    .map(|t| self.c_type(t))
                    .unwrap_or_else(|| inner_c_ty.clone());
                let mut err_block = format!("if (!{tmp}.is_ok) {{ ");
                for scope in self.defer_stack.iter().rev() {
                    for d in scope.iter().rev() {
                        err_block.push_str(d);
                        err_block.push_str("; ");
                    }
                }
                err_block.push_str(&format!(
                    "return ({ret_c}){{ .is_ok = false, .data.err = {tmp}.data.err }}; }}"
                ));
                self.pre_stmts.push(err_block);

                if let Some(TypeExpr::ErrorUnion { ok, .. }) = inner_ty {
                    if matches!(*ok, TypeExpr::Unit) {
                        "0".to_string()
                    } else {
                        format!("{tmp}.data.ok")
                    }
                } else {
                    format!("{tmp}.data.ok")
                }
            }
            Expr::Match { scrutinee, arms } => {
                let out_ty = arms
                    .iter()
                    .find_map(|a| match &a.body {
                        MatchBody::Expr(e) => self.infer_type_expr(e),
                        MatchBody::Block(_) => None,
                    })
                    .map(|t| self.c_type(&t))
                    .unwrap_or_else(|| "int64_t".to_string());
                let out_var = self.next_tmp("mval");
                self.pre_stmts.push(format!("{out_ty} {out_var};"));

                // Emit match into a temporary string buffer, then append to pre_stmts
                let saved_out = std::mem::take(&mut self.out);
                let saved_indent = self.indent;
                self.indent = 0;
                self.emit_match_stmt(scrutinee, arms, Some(&out_var))?;
                let match_code = std::mem::replace(&mut self.out, saved_out);
                self.indent = saved_indent;
                for line in match_code.lines() {
                    self.pre_stmts.push(line.to_string());
                }
                out_var
            }
            Expr::Unary { op, expr } => {
                let inner = self.emit_expr_str(expr)?;
                match op.as_str() {
                    "not" => format!("(!({inner}))"),
                    "mut" => {
                        if let Expr::Ident(n) = expr.as_ref() {
                            if self.mut_vars.contains(n) {
                                n.clone()
                            } else {
                                format!("(&{n})")
                            }
                        } else {
                            format!("(&({inner}))")
                        }
                    }
                    "move" => inner,
                    other => format!("({other}{inner})"),
                }
            }
            Expr::Binary { left, op, right } => {
                let l = self.emit_expr_str(left)?;
                let r = self.emit_expr_str(right)?;
                if (op == "==" || op == "!=")
                    && self.slice_elem_c_of_expr(left).as_deref() == Some("uint8_t")
                    && matches!(right.as_ref(), Expr::String(_))
                {
                    let eq_call = format!("zev_u8slice_eq_str({l}, {r})");
                    return Ok(if op == "!=" {
                        format!("(!{eq_call})")
                    } else {
                        eq_call
                    });
                }
                let c_op = match op.as_str() {
                    "and" => "&&",
                    "or" => "||",
                    other => other,
                };
                format!("({l} {c_op} {r})")
            }
            Expr::Cast { expr, ty } => {
                let inner = self.emit_expr_str(expr)?;
                let c_ty = self.c_type(ty);
                format!("(({c_ty})({inner}))")
            }
            Expr::StructLit { name, fields, .. } => {
                let mut parts = Vec::new();
                for (fname, fval) in fields {
                    let v = self.emit_expr_str(fval)?;
                    parts.push(format!(".{fname} = {v}"));
                }
                format!("({name}){{ {} }}", parts.join(", "))
            }
            Expr::Field { obj, name } => {
                if let Expr::Ident(base) = obj.as_ref() {
                    if let Some(einfo) = self.enums.get(base) {
                        if !einfo.has_payload {
                            return Ok(format!("{base}_{name}"));
                        } else if let Some(vinfo) = einfo.variants.get(name) {
                            return Ok(format!("({base}){{ .tag = {} }}", vinfo.tag));
                        }
                    }
                    if self.mut_vars.contains(base) {
                        return Ok(format!("{base}->{name}"));
                    }
                }
                let o = self.emit_expr_str(obj)?;
                if name.chars().all(|c| c.is_ascii_digit()) {
                    format!("{o}.f{name}")
                } else {
                    format!("{o}.{name}")
                }
            }
            Expr::Index { obj, index } => {
                if let Some(TypeExpr::Named { name: ref tn, args: ref targs }) = self.infer_type_expr(obj) {
                    if tn == "Tensor" {
                        let o = self.emit_expr_str(obj)?;
                        let i = self.emit_expr_str(index)?;
                        let _ = targs;
                        return Ok(format!("{o}.data[(size_t)({i})]"));
                    }
                }
                if let Some(elem_c) = self.slice_elem_c_of_expr(obj) {
                    if let Some(sinfo) = self.slice_types.get(&elem_c).cloned() {
                        let o = self.emit_expr_str(obj)?;
                        if let Expr::Range { start, end, .. } = index.as_ref() {
                            let st = self.emit_expr_str(start)?;
                            let en = self.emit_expr_str(end)?;
                            return Ok(format!("{}({o}, (size_t)({st}), (size_t)({en}))", sinfo.sub_fn));
                        }
                        let i = self.emit_expr_str(index)?;
                        return Ok(format!("(*{}({o}, (size_t)({i})))", sinfo.at_fn));
                    }
                }
                let o = self.emit_expr_str(obj)?;
                let i = self.emit_expr_str(index)?;
                format!("{o}[{i}]")
            }
            Expr::Call {
                callee,
                type_args,
                args,
            } => {
                if let Expr::GenericRef { name: fname, args: gargs } = callee.as_ref() {
                    if fname == "sizeof" {
                        let elem_c = gargs
                            .first()
                            .and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.c_type(t)),
                                _ => None,
                            })
                            .unwrap_or_else(|| "uint8_t".to_string());
                        return Ok(format!("((size_t)sizeof({elem_c}))"));
                    }
                }
                if let Expr::Ident(fname) = callee.as_ref() {
                    if let Some(cinfo) = self.closure_vars.get(fname).cloned() {
                        let _ = cinfo;
                        let mut call_args = vec![format!("{fname}.env")];
                        for a in args {
                            call_args.push(self.emit_call_arg_str(a)?);
                        }
                        return Ok(format!("{fname}.fn({})", call_args.join(", ")));
                    }
                    if fname == "sizeof" {
                        let elem_c = type_args
                            .first()
                            .and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.c_type(t)),
                                _ => None,
                            })
                            .unwrap_or_else(|| "uint8_t".to_string());
                        return Ok(format!("((size_t)sizeof({elem_c}))"));
                    }
                    if fname == "assert" {
                        let cond = args
                            .first()
                            .map(|a| self.emit_expr_str(&a.value))
                            .transpose()?
                            .unwrap_or_else(|| "true".to_string());
                        return Ok(format!(
                            "(({cond}) ? 0 : (fprintf(stderr, \"zev: assertion failed\\n\"), abort(), 0))"
                        ));
                    }
                }
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if (name == "len" || name == "rows" || name == "cols")
                        && args.is_empty()
                        && matches!(self.infer_type_expr(obj), Some(TypeExpr::Named { name: ref tn, .. }) if tn == "Tensor")
                    {
                        let o = self.emit_expr_str(obj)?;
                        return Ok(format!("((size_t)({o}.{name}))"));
                    }
                    if name == "len" && args.is_empty() && self.slice_elem_c_of_expr(obj).is_some() {
                        let o = self.emit_expr_str(obj)?;
                        return Ok(format!("((size_t)({o}.len))"));
                    }
                    if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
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
                                return Ok(format!("{}( (size_t)({rows}), (size_t)({cols}) )", tinfo.new_fn));
                            }
                            if name == "from_slice" && !args.is_empty() {
                                let s = self.emit_expr_str(&args[0].value)?;
                                return Ok(format!("{}( (size_t)({rows}), (size_t)({cols}), {s} )", tinfo.from_slice_fn));
                            }
                        }
                    }
                    if let Expr::Ident(mod_name) = obj.as_ref() {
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
                            return Ok(format!("{}({a_s}, {b_s})", tinfo.matmul_fn));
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
                            return Ok(format!("{}({a_s})", tinfo.relu_fn));
                        }
                        if mod_name == "env" && name == "arg_count" {
                            return Ok("((size_t)__zev_argc)".to_string());
                        }
                        if mod_name == "env" && name == "arg" && !args.is_empty() {
                            let idx_s = self.emit_expr_str(&args[0].value)?;
                            return Ok(format!(
                                "(((size_t)({idx_s}) < (size_t)__zev_argc) ? (const char*)__zev_argv[(size_t)({idx_s})] : \"\")"
                            ));
                        }
                        if mod_name == "gpu" && name == "global_id" {
                            return Ok("__zev_gid".to_string());
                        }
                        if mod_name == "gpu" && name == "default_device" {
                            return Ok("((int64_t)1)".to_string());
                        }
                        if (mod_name == "gpu" || matches!(self.infer_type_expr(obj), Some(TypeExpr::Named { name: ref tn, .. }) if tn == "GpuDevice"))
                            && name == "launch"
                            && args.len() >= 2
                        {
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
                                    "if (!zev_vk_dispatch(zev_spv_{kernel_name}, sizeof(zev_spv_{kernel_name}), (uint32_t)({total_expr}), {buf_arr}, {}, {push_ptr}, {push_sz})) {{ for (size_t {gvar} = 0; {gvar} < {total_expr}; {gvar}++) {{ {kernel_name}({call_args}); }} }}",
                                    buf_inits.len()
                                ));
                            } else {
                                self.pre_stmts.push(format!(
                                    "for (size_t {gvar} = 0; {gvar} < {total_expr}; {gvar}++) {{ {kernel_name}({call_args}); }}"
                                ));
                            }
                            return Ok("0".to_string());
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
                            return Ok(format!(
                                "({}){{ .ptr = ({elem_c}*)calloc((size_t)({count_s}), sizeof({elem_c})), .len = (size_t)({count_s}) }}",
                                sinfo.c_name
                            ));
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
                            self.pre_stmts.push(format!("{} {tmp_src} = {src_s};", sinfo.c_name));
                            self.pre_stmts.push(format!(
                                "{elem_c}* {tmp_ptr} = ({elem_c}*)malloc(sizeof({elem_c}) * {tmp_src}.len); if ({tmp_ptr} && {tmp_src}.len > 0) memcpy({tmp_ptr}, {tmp_src}.ptr, sizeof({elem_c}) * {tmp_src}.len);"
                            ));
                            return Ok(format!(
                                "({}){{ .ptr = {tmp_ptr}, .len = {tmp_src}.len }}",
                                sinfo.c_name
                            ));
                        }
                        if name == "download" && self.slice_elem_c_of_expr(obj).is_some() {
                            let elem_c = self.slice_elem_c_of_expr(obj).unwrap();
                            let sinfo = self.get_or_register_slice(&elem_c);
                            let src_s = self.emit_expr_str(obj)?;
                            let tmp_src = self.next_tmp("hsrc");
                            let tmp_ptr = self.next_tmp("hptr");
                            self.pre_stmts.push(format!("{} {tmp_src} = {src_s};", sinfo.c_name));
                            if let Some(a) = args.first() {
                                if let Expr::Ident(arena_name) = &a.value {
                                    if self.active_regions.contains(arena_name) {
                                        self.pre_stmts.push(format!(
                                            "{elem_c}* {tmp_ptr} = ({elem_c}*)zev_arena_alloc(&{arena_name}, sizeof({elem_c}) * {tmp_src}.len, _Alignof({elem_c})); if ({tmp_ptr} && {tmp_src}.len > 0) memcpy({tmp_ptr}, {tmp_src}.ptr, sizeof({elem_c}) * {tmp_src}.len);"
                                        ));
                                        return Ok(format!(
                                            "({}){{ .ptr = {tmp_ptr}, .len = {tmp_src}.len }}",
                                            sinfo.c_name
                                        ));
                                    }
                                }
                            }
                            self.pre_stmts.push(format!(
                                "{elem_c}* {tmp_ptr} = ({elem_c}*)malloc(sizeof({elem_c}) * {tmp_src}.len); if ({tmp_ptr} && {tmp_src}.len > 0) memcpy({tmp_ptr}, {tmp_src}.ptr, sizeof({elem_c}) * {tmp_src}.len);"
                            ));
                            return Ok(format!(
                                "({}){{ .ptr = {tmp_ptr}, .len = {tmp_src}.len }}",
                                sinfo.c_name
                            ));
                        }
                        if mod_name == "io" && (name == "println" || name == "print") {
                            return self.emit_io_print(name == "println", args);
                        }
                        if mod_name == "bytes" && name == "split_once" && args.len() >= 2 {
                            let s = self.emit_expr_str(&args[0].value)?;
                            let d = self.emit_expr_str(&args[1].value)?;
                            return Ok(format!("zev_bytes_split_once({s}, {d})"));
                        }
                        if mod_name == "TcpListener" && name == "bind" {
                            let port = args
                                .first()
                                .map(|a| self.emit_expr_str(&a.value))
                                .transpose()?
                                .unwrap_or_else(|| "8080".to_string());
                            return Ok(format!("zev_tcp_bind((uint16_t)({port}))"));
                        }
                        if mod_name == "TcpStream" && name == "connect" && args.len() >= 2 {
                            let host = self.emit_expr_str(&args[0].value)?;
                            let port = self.emit_expr_str(&args[1].value)?;
                            return Ok(format!("zev_tcp_connect({host}, (uint16_t)({port}))"));
                        }
                        if mod_name == "File" && (name == "create" || name == "open") {
                            let p = args
                                .first()
                                .map(|a| self.emit_expr_str(&a.value))
                                .transpose()?
                                .unwrap_or_else(|| "\"\"".to_string());
                            return Ok(format!("zev_file_{name}({p})"));
                        }
                        if name == "new" || name == "zeros" || name == "from_slice" {
                            if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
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
                                        return Ok(format!("{}( (size_t)({rows}), (size_t)({cols}) )", tinfo.new_fn));
                                    }
                                    if name == "from_slice" && !args.is_empty() {
                                        let s = self.emit_expr_str(&args[0].value)?;
                                        return Ok(format!("{}( (size_t)({rows}), (size_t)({cols}), {s} )", tinfo.from_slice_fn));
                                    }
                                }
                                if gname == "Channel" {
                                    let elem_c = gargs
                                        .first()
                                        .and_then(|a| match a {
                                            TypeArg::Type(t) => Some(self.c_type(t)),
                                            _ => None,
                                        })
                                        .unwrap_or_else(|| "int32_t".to_string());
                                    let cinfo = self.get_or_register_channel(&elem_c);
                                    let cap_s = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "16".to_string());
                                    return Ok(format!("{}( (size_t)({}) )", cinfo.new_fn, cap_s));
                                }
                            }
                        }
                        if name == "alloc" && self.active_regions.contains(mod_name) {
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
                            return Ok(format!(
                                "({}){{ .ptr = ({elem_c}*)zev_arena_alloc(&{mod_name}, sizeof({elem_c}) * (size_t)({count_s}), _Alignof({elem_c})), .len = (size_t)({count_s}) }}",
                                sinfo.c_name
                            ));
                        }
                        // Associated function call: Struct.method(args...) or Enum.method(args...)
                        if self.structs.contains(mod_name) || self.enums.contains_key(mod_name) {
                            if let Some(minfo) = self.impl_methods.get(&(mod_name.clone(), name.clone())).cloned() {
                                let mut rendered_args = Vec::new();
                                for a in args {
                                    if a.intent == Intent::Mut {
                                        if matches!(&a.value, Expr::SelfVal) {
                                            if self.mut_vars.contains("self") {
                                                rendered_args.push("self".to_string());
                                            } else {
                                                rendered_args.push("&self".to_string());
                                            }
                                            continue;
                                        }
                                        if let Expr::Ident(n) = &a.value {
                                            if self.mut_vars.contains(n) {
                                                rendered_args.push(n.clone());
                                            } else {
                                                rendered_args.push(format!("&{n}"));
                                            }
                                            continue;
                                        }
                                    }
                                    rendered_args.push(self.emit_expr_str(&a.value)?);
                                }
                                return Ok(format!("{}({})", minfo.c_name, rendered_args.join(", ")));
                            }
                        }
                        // Tagged enum variant construction: Enum.Variant(args...)
                        if let Some(einfo) = self.enums.get(mod_name).cloned() {
                            if let Some(vinfo) = einfo.variants.get(name) {
                                let mut inits = Vec::new();
                                for (idx, a) in args.iter().enumerate() {
                                    let val = self.emit_expr_str(&a.value)?;
                                    if let Some((Some(fname), _)) = vinfo.payload.get(idx) {
                                        inits.push(format!(".{fname} = {val}"));
                                    }
                                }
                                return Ok(format!(
                                    "({mod_name}){{ .tag = {}, .data.{name} = {{ {} }} }}",
                                    vinfo.tag,
                                    inits.join(", ")
                                ));
                            }
                        }
                    }
                }
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
                        if gname == "Simd" {
                            let (lanes, elem_c) = self.extract_simd_args(gargs);
                            let sv = self.get_or_register_simd(&elem_c, lanes);
                            if name == "splat" {
                                let v = args
                                    .first()
                                    .map(|a| self.emit_expr_str(&a.value))
                                    .transpose()?
                                    .unwrap_or_else(|| "0".to_string());
                                return Ok(format!("{}({v})", sv.splat_fn));
                            }
                            if name == "from" {
                                let mut vals = Vec::new();
                                for a in args {
                                    vals.push(self.emit_expr_str(&a.value)?);
                                }
                                return Ok(format!("({}){{ {} }}", sv.c_name, vals.join(", ")));
                            }
                        }
                        if gname == "Channel" && name == "new" {
                            let elem_c = gargs
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.c_type(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "int32_t".to_string());
                            let cinfo = self.get_or_register_channel(&elem_c);
                            let cap_s = args
                                .first()
                                .map(|a| self.emit_expr_str(&a.value))
                                .transpose()?
                                .unwrap_or_else(|| "16".to_string());
                            return Ok(format!("{}((size_t)({}))", cinfo.new_fn, cap_s));
                        }
                    }
                    if let Some(TypeExpr::Named { name: ch_name, args: ch_args }) = self.infer_type_expr(obj) {
                        if ch_name == "TcpListener" {
                            let o = self.emit_expr_str(obj)?;
                            match name.as_str() {
                                "local_port" => return Ok(format!("zev_tcp_local_port({o})")),
                                "accept" => return Ok(format!("zev_tcp_accept({o})")),
                                "close" => return Ok(format!("close({o}.fd)")),
                                _ => {}
                            }
                        }
                        if ch_name == "TcpStream" {
                            let o = self.emit_expr_str(obj)?;
                            match name.as_str() {
                                "read" => {
                                    let buf = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "0".to_string());
                                    return Ok(format!("read({o}.fd, {buf}.ptr, {buf}.len)"));
                                }
                                "write_all" => {
                                    let data = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "\"\"".to_string());
                                    return Ok(format!("write({o}.fd, {data}, strlen({data}))"));
                                }
                                "close" => return Ok(format!("close({o}.fd)")),
                                _ => {}
                            }
                        }
                        if ch_name == "File" {
                            let o = self.emit_expr_str(obj)?;
                            match name.as_str() {
                                "write_str" => {
                                    let s = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "\"\"".to_string());
                                    return Ok(format!("fwrite({s}, 1, strlen({s}), {o}.fp)"));
                                }
                                "read" => {
                                    let buf = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "0".to_string());
                                    return Ok(format!("fread({buf}.ptr, 1, {buf}.len, {o}.fp)"));
                                }
                                "close" => return Ok(format!("fclose({o}.fp)")),
                                _ => {}
                            }
                        }
                        if ch_name == "Simd" {
                            let (lanes, elem_c) = self.extract_simd_args(&ch_args);
                            let sv = self.get_or_register_simd(&elem_c, lanes);
                            let v_expr = self.emit_expr_str(obj)?;
                            match name.as_str() {
                                "reduce_add" => return Ok(format!("{}({v_expr})", sv.reduce_add_fn)),
                                "reduce_max" => return Ok(format!("{}({v_expr})", sv.reduce_max_fn)),
                                _ => {}
                            }
                        }
                        if ch_name == "Channel" {
                            let elem_c = ch_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.c_type(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "int32_t".to_string());
                            let cinfo = self.get_or_register_channel(&elem_c);
                            let ch_expr = self.emit_expr_str(obj)?;
                            match name.as_str() {
                                "send" => {
                                    let val = args
                                        .first()
                                        .map(|a| self.emit_expr_str(&a.value))
                                        .transpose()?
                                        .unwrap_or_else(|| "0".to_string());
                                    return Ok(format!("{}({ch_expr}, {val})", cinfo.send_fn));
                                }
                                "recv" => {
                                    return Ok(format!("{}({ch_expr})", cinfo.recv_fn));
                                }
                                "close" => {
                                    return Ok(format!("{}({ch_expr})", cinfo.close_fn));
                                }
                                _ => {}
                            }
                        }
                    }
                }
                // Instance method call: obj.method(args...) or struct fn-field call: obj.cb(args...)
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Some(TypeExpr::Fn { .. }) = self.infer_type_expr(callee) {
                        let f_expr = self.emit_expr_str(callee)?;
                        let mut call_args = vec![format!("{f_expr}.env")];
                        for a in args {
                            call_args.push(self.emit_call_arg_str(a)?);
                        }
                        return Ok(format!("{f_expr}.fn({})", call_args.join(", ")));
                    }
                    if let Some(TypeExpr::Named { name: struct_name, .. }) = self.infer_type_expr(obj) {
                        if let Some(minfo) = self.impl_methods.get(&(struct_name, name.clone())).cloned() {
                            if minfo.has_self {
                                let mut rendered_args = Vec::new();
                                let self_arg = if minfo.mut_self {
                                    if matches!(obj.as_ref(), Expr::SelfVal) {
                                        if self.mut_vars.contains("self") {
                                            "self".to_string()
                                        } else {
                                            "&self".to_string()
                                        }
                                    } else if let Expr::Ident(n) = obj.as_ref() {
                                        if self.mut_vars.contains(n) {
                                            n.clone()
                                        } else {
                                            format!("&{n}")
                                        }
                                    } else {
                                        let o = self.emit_expr_str(obj)?;
                                        format!("&({o})")
                                    }
                                } else {
                                    self.emit_expr_str(obj)?
                                };
                                rendered_args.push(self_arg);
                                for a in args {
                                    if a.intent == Intent::Mut {
                                        if matches!(&a.value, Expr::SelfVal) {
                                            if self.mut_vars.contains("self") {
                                                rendered_args.push("self".to_string());
                                            } else {
                                                rendered_args.push("&self".to_string());
                                            }
                                            continue;
                                        }
                                        if let Expr::Ident(n) = &a.value {
                                            if self.mut_vars.contains(n) {
                                                rendered_args.push(n.clone());
                                            } else {
                                                rendered_args.push(format!("&{n}"));
                                            }
                                            continue;
                                        }
                                    }
                                    rendered_args.push(self.emit_expr_str(&a.value)?);
                                }
                                return Ok(format!("{}({})", minfo.c_name, rendered_args.join(", ")));
                            }
                        }
                    }
                }
                let c = if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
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
                                return Ok(format!("{}( (size_t)({rows}), (size_t)({cols}) )", tinfo.new_fn));
                            }
                            if name == "from_slice" && !args.is_empty() {
                                let s = self.emit_expr_str(&args[0].value)?;
                                return Ok(format!("{}( (size_t)({rows}), (size_t)({cols}), {s} )", tinfo.from_slice_fn));
                            }
                        }
                    }
                    if let Expr::Ident(mod_name) = obj.as_ref() {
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
                            return Ok(format!("{}({a_s}, {b_s})", tinfo.matmul_fn));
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
                            return Ok(format!("{}({a_s})", tinfo.relu_fn));
                        }
                        if mod_name == "env" && name == "arg_count" {
                            return Ok("((size_t)__zev_argc)".to_string());
                        }
                        if mod_name == "env" && name == "arg" && !args.is_empty() {
                            let idx_s = self.emit_expr_str(&args[0].value)?;
                            return Ok(format!(
                                "(((size_t)({idx_s}) < (size_t)__zev_argc) ? (const char*)__zev_argv[(size_t)({idx_s})] : \"\")"
                            ));
                        }
                        if mod_name == "gpu" && name == "global_id" {
                            return Ok("__zev_gid".to_string());
                        }
                        if mod_name == "gpu" && name == "default_device" {
                            return Ok("((int64_t)1)".to_string());
                        }
                        if (mod_name == "gpu" || matches!(self.infer_type_expr(obj), Some(TypeExpr::Named { name: ref tn, .. }) if tn == "GpuDevice"))
                            && name == "launch"
                            && args.len() >= 2
                        {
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
                                    "if (!zev_vk_dispatch(zev_spv_{kernel_name}, sizeof(zev_spv_{kernel_name}), (uint32_t)({total_expr}), {buf_arr}, {}, {push_ptr}, {push_sz})) {{ for (size_t {gvar} = 0; {gvar} < {total_expr}; {gvar}++) {{ {kernel_name}({call_args}); }} }}",
                                    buf_inits.len()
                                ));
                            } else {
                                self.pre_stmts.push(format!(
                                    "for (size_t {gvar} = 0; {gvar} < {total_expr}; {gvar}++) {{ {kernel_name}({call_args}); }}"
                                ));
                            }
                            return Ok("0".to_string());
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
                            return Ok(format!(
                                "({}){{ .ptr = ({elem_c}*)calloc((size_t)({count_s}), sizeof({elem_c})), .len = (size_t)({count_s}) }}",
                                sinfo.c_name
                            ));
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
                            self.pre_stmts.push(format!("{} {tmp_src} = {src_s};", sinfo.c_name));
                            self.pre_stmts.push(format!(
                                "{elem_c}* {tmp_ptr} = ({elem_c}*)malloc(sizeof({elem_c}) * {tmp_src}.len); if ({tmp_ptr} && {tmp_src}.len > 0) memcpy({tmp_ptr}, {tmp_src}.ptr, sizeof({elem_c}) * {tmp_src}.len);"
                            ));
                            return Ok(format!(
                                "({}){{ .ptr = {tmp_ptr}, .len = {tmp_src}.len }}",
                                sinfo.c_name
                            ));
                        }
                        if name == "download" && self.slice_elem_c_of_expr(obj).is_some() {
                            let elem_c = self.slice_elem_c_of_expr(obj).unwrap();
                            let sinfo = self.get_or_register_slice(&elem_c);
                            let src_s = self.emit_expr_str(obj)?;
                            let tmp_src = self.next_tmp("hsrc");
                            let tmp_ptr = self.next_tmp("hptr");
                            self.pre_stmts.push(format!("{} {tmp_src} = {src_s};", sinfo.c_name));
                            if let Some(a) = args.first() {
                                if let Expr::Ident(arena_name) = &a.value {
                                    if self.active_regions.contains(arena_name) {
                                        self.pre_stmts.push(format!(
                                            "{elem_c}* {tmp_ptr} = ({elem_c}*)zev_arena_alloc(&{arena_name}, sizeof({elem_c}) * {tmp_src}.len, _Alignof({elem_c})); if ({tmp_ptr} && {tmp_src}.len > 0) memcpy({tmp_ptr}, {tmp_src}.ptr, sizeof({elem_c}) * {tmp_src}.len);"
                                        ));
                                        return Ok(format!(
                                            "({}){{ .ptr = {tmp_ptr}, .len = {tmp_src}.len }}",
                                            sinfo.c_name
                                        ));
                                    }
                                }
                            }
                            self.pre_stmts.push(format!(
                                "{elem_c}* {tmp_ptr} = ({elem_c}*)malloc(sizeof({elem_c}) * {tmp_src}.len); if ({tmp_ptr} && {tmp_src}.len > 0) memcpy({tmp_ptr}, {tmp_src}.ptr, sizeof({elem_c}) * {tmp_src}.len);"
                            ));
                            return Ok(format!(
                                "({}){{ .ptr = {tmp_ptr}, .len = {tmp_src}.len }}",
                                sinfo.c_name
                            ));
                        }
                        if self.imported_modules.contains(mod_name) && !self.var_types.contains_key(mod_name) {
                            name.clone()
                        } else {
                            self.emit_expr_str(callee)?
                        }
                    } else {
                        self.emit_expr_str(callee)?
                    }
                } else {
                    self.emit_expr_str(callee)?
                };
                let mut rendered_args = Vec::new();
                for a in args {
                    if a.intent == Intent::Mut {
                        if let Expr::Ident(n) = &a.value {
                            if self.mut_vars.contains(n) {
                                rendered_args.push(n.clone());
                            } else {
                                rendered_args.push(format!("&{n}"));
                            }
                            continue;
                        }
                    }
                    rendered_args.push(self.emit_expr_str(&a.value)?);
                }
                format!("{c}({})", rendered_args.join(", "))
            }
            Expr::Tuple(items) => {
                let mut fcs = Vec::with_capacity(items.len());
                let mut vals = Vec::with_capacity(items.len());
                for it in items {
                    fcs.push(self.infer_c_type(it));
                    vals.push(self.emit_expr_str(it)?);
                }
                let tinfo = self.get_or_register_tuple(&fcs);
                let inits: Vec<String> = vals
                    .iter()
                    .enumerate()
                    .map(|(i, v)| format!(".f{i} = {v}"))
                    .collect();
                format!("({}){{ {} }}", tinfo.c_name, inits.join(", "))
            }
            Expr::Closure { params, ret, body } => {
                self.emit_closure_expr(params, ret.as_ref(), body)?
            }
            _ => return Err("unsupported expression in Stage 1 codegen".into()),
        })
    }

    fn emit_closure_expr(
        &mut self,
        params: &[Param],
        ret: Option<&TypeExpr>,
        body: &Block,
    ) -> Result<String, String> {
        let mut bound: std::collections::HashSet<String> =
            params.iter().map(|p| p.name.clone()).collect();
        let mut captures = Vec::new();
        let mut seen_caps = std::collections::HashSet::new();
        self.collect_closure_captures(body, &mut bound, &mut seen_caps, &mut captures);

        let cid = self.tmp_counter;
        self.tmp_counter += 1;
        let env_name = format!("ZevClosureEnv_{cid}");
        let fn_name = format!("zev_closure_fn_{cid}");

        let ret_ty = ret.cloned();
        let ret_c = ret_ty
            .as_ref()
            .map(|t| self.c_type(t))
            .unwrap_or_else(|| "void".to_string());

        let mut param_c_tys = Vec::new();
        let mut param_sigs = vec!["void* __zev_env".to_string()];
        for p in params {
            let mut c_ty = p
                .ty
                .as_ref()
                .map(|t| self.c_type(t))
                .unwrap_or_else(|| "int64_t".to_string());
            if p.intent == Intent::Mut {
                c_ty.push('*');
            }
            param_c_tys.push(c_ty.clone());
            param_sigs.push(format!("{c_ty} {}", p.name));
        }
        let finfo = self.get_or_register_fn_type(&param_c_tys, &ret_c);
        let c_name = finfo.c_name;

        let mut def_buf = String::new();
        if !captures.is_empty() {
            def_buf.push_str(&format!("typedef struct {{\n"));
            for (cname, cty) in &captures {
                let c_ty = self.c_type(cty);
                def_buf.push_str(&format!("    {c_ty} {cname};\n"));
            }
            def_buf.push_str(&format!("}} {env_name};\n"));
        }

        let saved_out = std::mem::take(&mut self.out);
        let saved_indent = self.indent;
        let saved_mut_vars = std::mem::take(&mut self.mut_vars);
        let saved_var_types = std::mem::take(&mut self.var_types);
        let saved_ret = self.current_fn_ret.clone();

        for p in params {
            if p.intent == Intent::Mut {
                self.mut_vars.insert(p.name.clone());
            }
            if let Some(ty) = &p.ty {
                self.var_types.insert(p.name.clone(), ty.clone());
            }
        }
        for (cname, cty) in &captures {
            self.var_types.insert(cname.clone(), cty.clone());
        }
        self.current_fn_ret = ret_ty.clone();
        self.indent = 1;

        self.out.push_str(&format!(
            "static {ret_c} {fn_name}({}) {{\n",
            param_sigs.join(", ")
        ));
        if !captures.is_empty() {
            self.out.push_str(&format!(
                "    {env_name}* __env = ({env_name}*)__zev_env;\n"
            ));
            for (cname, cty) in &captures {
                let c_ty = self.c_type(cty);
                self.out
                    .push_str(&format!("    {c_ty} {cname} = __env->{cname};\n"));
            }
        } else {
            self.out.push_str("    (void)__zev_env;\n");
        }
        for s in &body.stmts {
            self.emit_stmt(s)?;
        }
        self.out.push_str("}\n");

        let fn_def = std::mem::replace(&mut self.out, saved_out);
        self.indent = saved_indent;
        self.mut_vars = saved_mut_vars;
        self.var_types = saved_var_types;
        self.current_fn_ret = saved_ret;

        def_buf.push_str(&fn_def);
        self.task_fns.push(def_buf);
        self.last_closure_info = Some(crate::c_emit::ClosureInfo {
            c_name: c_name.clone(),
            ret_ty,
        });

        if captures.is_empty() {
            Ok(format!("(({c_name}){{ .env = NULL, .fn = {fn_name} }})"))
        } else {
            let env_var = self.next_tmp("cenv");
            self.pre_stmts.push(format!(
                "{env_name}* {env_var} = ({env_name}*)malloc(sizeof({env_name}));"
            ));
            for (cname, _) in &captures {
                self.pre_stmts
                    .push(format!("{env_var}->{cname} = {cname};"));
            }
            Ok(format!(
                "(({c_name}){{ .env = {env_var}, .fn = {fn_name} }})"
            ))
        }
    }

    fn collect_closure_captures(
        &self,
        block: &Block,
        bound: &mut std::collections::HashSet<String>,
        seen: &mut std::collections::HashSet<String>,
        out: &mut Vec<(String, TypeExpr)>,
    ) {
        for s in &block.stmts {
            match s {
                Stmt::Binding { pattern, value, .. } => {
                    self.collect_closure_captures_expr(value, bound, seen, out);
                    if let Pattern::Ident(n) = pattern {
                        bound.insert(n.clone());
                    }
                }
                Stmt::Assign { target, value, .. } => {
                    self.collect_closure_captures_expr(target, bound, seen, out);
                    self.collect_closure_captures_expr(value, bound, seen, out);
                }
                Stmt::Return(Some(e), _) | Stmt::Defer(e, _) | Stmt::Expr(e, _) => {
                    self.collect_closure_captures_expr(e, bound, seen, out);
                }
                Stmt::If {
                    cond,
                    then_block,
                    else_branch,
                    ..
                } => {
                    self.collect_closure_captures_expr(cond, bound, seen, out);
                    self.collect_closure_captures(then_block, bound, seen, out);
                    if let Some(eb) = else_branch {
                        let tmp = Block {
                            stmts: vec![(**eb).clone()],
                            span: block.span,
                        };
                        self.collect_closure_captures(&tmp, bound, seen, out);
                    }
                }
                Stmt::While { cond, body, .. } => {
                    self.collect_closure_captures_expr(cond, bound, seen, out);
                    self.collect_closure_captures(body, bound, seen, out);
                }
                Stmt::For {
                    var_name,
                    iter,
                    body,
                    ..
                } => {
                    self.collect_closure_captures_expr(iter, bound, seen, out);
                    bound.insert(var_name.clone());
                    self.collect_closure_captures(body, bound, seen, out);
                }
                Stmt::Loop { body, .. } | Stmt::Unsafe { body, .. } => {
                    self.collect_closure_captures(body, bound, seen, out);
                }
                _ => {}
            }
        }
    }

    fn collect_closure_captures_expr(
        &self,
        expr: &Expr,
        bound: &mut std::collections::HashSet<String>,
        seen: &mut std::collections::HashSet<String>,
        out: &mut Vec<(String, TypeExpr)>,
    ) {
        match expr {
            Expr::Ident(n) => {
                if !bound.contains(n) && !seen.contains(n) {
                    if let Some(ty) = self.var_types.get(n) {
                        seen.insert(n.clone());
                        out.push((n.clone(), ty.clone()));
                    }
                }
            }
            Expr::Unary { expr: inner, .. }
            | Expr::Cast { expr: inner, .. }
            | Expr::Try(inner) => {
                self.collect_closure_captures_expr(inner, bound, seen, out);
            }
            Expr::Binary { left, right, .. } | Expr::Range { start: left, end: right, .. } => {
                self.collect_closure_captures_expr(left, bound, seen, out);
                self.collect_closure_captures_expr(right, bound, seen, out);
            }
            Expr::Field { obj, .. } => {
                self.collect_closure_captures_expr(obj, bound, seen, out);
            }
            Expr::Index { obj, index } => {
                self.collect_closure_captures_expr(obj, bound, seen, out);
                self.collect_closure_captures_expr(index, bound, seen, out);
            }
            Expr::Call { callee, args, .. } => {
                self.collect_closure_captures_expr(callee, bound, seen, out);
                for a in args {
                    self.collect_closure_captures_expr(&a.value, bound, seen, out);
                }
            }
            Expr::Tuple(items) | Expr::Array(items) => {
                for item in items {
                    self.collect_closure_captures_expr(item, bound, seen, out);
                }
            }
            Expr::StructLit { fields, .. } => {
                for (_, v) in fields {
                    self.collect_closure_captures_expr(v, bound, seen, out);
                }
            }
            _ => {}
        }
    }

    fn emit_call_arg_str(&mut self, a: &CallArg) -> Result<String, String> {
        if a.intent == Intent::Mut {
            if matches!(&a.value, Expr::SelfVal) {
                if self.mut_vars.contains("self") {
                    return Ok("self".to_string());
                } else {
                    return Ok("&self".to_string());
                }
            }
            if let Expr::Ident(n) = &a.value {
                if self.mut_vars.contains(n) {
                    return Ok(n.clone());
                } else {
                    return Ok(format!("&{n}"));
                }
            }
        }
        self.emit_expr_str(&a.value)
    }

    pub(super) fn emit_io_print(&mut self, newline: bool, args: &[CallArg]) -> Result<String, String> {
        if args.is_empty() {
            return Ok(if newline {
                "printf(\"\\n\")".to_string()
            } else {
                "0".to_string()
            });
        }
        let arg = &args[0].value;
        let rendered = self.emit_expr_str(arg)?;
        let nl = if newline { "\\n" } else { "" };
        let fmt = match arg {
            Expr::String(_) => format!("\"%s{nl}\""),
            Expr::Float(_) => format!("\"%f{nl}\""),
            Expr::Bool(_) => format!("\"%d{nl}\""),
            _ => format!("\"%lld{nl}\""),
        };
        let cast = match arg {
            Expr::String(_) => rendered,
            Expr::Float(_) => format!("(double)({rendered})"),
            _ => format!("(long long)({rendered})"),
        };
        Ok(format!("printf({fmt}, {cast})"))
    }

}
