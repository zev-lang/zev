use zev_syntax::ast::*;

use crate::c_emit::{
    CEmitter, ChannelTypeInfo, FnTypeInfo, ResultTypeInfo, SimdTypeInfo, SliceTypeInfo,
    TensorTypeInfo, TupleTypeInfo,
};

impl CEmitter {
    pub(super) fn sanitize_c_ident(s: &str) -> String {
        s.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect()
    }

    pub(super) fn get_or_register_fn_type(
        &mut self,
        param_cs: &[String],
        ret_c: &str,
    ) -> FnTypeInfo {
        let key = (param_cs.to_vec(), ret_c.to_string());
        if let Some(existing) = self.fn_types.get(&key) {
            return existing.clone();
        }
        let c_name = format!("ZevFn_{}", self.fn_defs.len());
        let info = FnTypeInfo {
            c_name: c_name.clone(),
            param_cs: param_cs.to_vec(),
            ret_c: ret_c.to_string(),
        };
        self.fn_types.insert(key, info.clone());
        self.fn_defs.push(info.clone());
        info
    }

    pub(super) fn get_or_register_tuple(&mut self, field_cs: &[String]) -> TupleTypeInfo {
        if let Some(existing) = self.tuple_types.get(field_cs) {
            return existing.clone();
        }
        let c_name = format!("ZevTuple_{}", self.tuple_defs.len());
        let info = TupleTypeInfo {
            c_name: c_name.clone(),
            field_cs: field_cs.to_vec(),
        };
        self.tuple_types.insert(field_cs.to_vec(), info.clone());
        self.tuple_defs.push(info.clone());
        info
    }

    pub(super) fn get_or_register_tensor(&mut self, elem_c: &str) -> TensorTypeInfo {
        if let Some(existing) = self.tensor_types.get(elem_c) {
            return existing.clone();
        }
        self.get_or_register_slice(elem_c);
        let safe = Self::sanitize_c_ident(elem_c);
        let c_name = format!("ZevTensor_{safe}_{}", self.tensor_defs.len());
        let info = TensorTypeInfo {
            c_name: c_name.clone(),
            elem_c: elem_c.to_string(),
            new_fn: format!("{c_name}_new"),
            from_slice_fn: format!("{c_name}_from_slice"),
            matmul_fn: format!("{c_name}_matmul"),
            relu_fn: format!("{c_name}_relu"),
        };
        self.tensor_types.insert(elem_c.to_string(), info.clone());
        self.tensor_defs.push(info.clone());
        info
    }

    pub(super) fn get_or_register_slice(&mut self, elem_c: &str) -> SliceTypeInfo {
        if let Some(existing) = self.slice_types.get(elem_c) {
            return existing.clone();
        }
        let safe = Self::sanitize_c_ident(elem_c);
        let c_name = format!("ZevSlice_{safe}_{}", self.slice_defs.len());
        let at_fn = format!("zev_slice_at_{safe}_{}", self.slice_defs.len());
        let sub_fn = format!("zev_slice_sub_{safe}_{}", self.slice_defs.len());
        let info = SliceTypeInfo {
            c_name,
            elem_c: elem_c.to_string(),
            at_fn,
            sub_fn,
        };
        self.slice_types.insert(elem_c.to_string(), info.clone());
        self.slice_defs.push(info.clone());
        info
    }

    pub(super) fn register_slices_in_type(&mut self, ty: &TypeExpr) {
        match ty {
            TypeExpr::Named { name, args } if name == "Simd" => {
                let (lanes, elem_c) = self.extract_simd_args(args);
                self.get_or_register_simd(&elem_c, lanes);
            }
            TypeExpr::Named { name, args } if name == "Channel" => {
                let elem_c = args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.c_type(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "int32_t".to_string());
                self.get_or_register_channel(&elem_c);
            }
            TypeExpr::Named { name, args } if name == "Tensor" => {
                let elem_c = args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.c_type(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "float".to_string());
                self.get_or_register_tensor(&elem_c);
            }
            TypeExpr::Named { name, args }
                if name == "Slice" || name == "MutSlice" || name == "DeviceSlice" => {
                let elem_c = args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.c_type(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "uint8_t".to_string());
                self.get_or_register_slice(&elem_c);
            }
            TypeExpr::View { inner, .. } => self.register_slices_in_type(inner),
            TypeExpr::ErrorUnion { ok, err } => {
                self.register_slices_in_type(ok);
                self.register_slices_in_type(err);
            }
            TypeExpr::Tuple(items) => {
                let mut fcs = Vec::with_capacity(items.len());
                for it in items {
                    self.register_slices_in_type(it);
                    fcs.push(self.c_type(it));
                }
                self.get_or_register_tuple(&fcs);
            }
            TypeExpr::Fn { params, ret } => {
                let mut pcs = Vec::with_capacity(params.len());
                for p in params {
                    self.register_slices_in_type(p);
                    pcs.push(self.c_type(p));
                }
                self.register_slices_in_type(ret);
                let rc = self.c_type(ret);
                self.get_or_register_fn_type(&pcs, &rc);
            }
            _ => {}
        }
    }

    pub(super) fn get_or_register_channel(&mut self, elem_c: &str) -> ChannelTypeInfo {
        if let Some(existing) = self.channel_types.get(elem_c) {
            return existing.clone();
        }
        let safe = Self::sanitize_c_ident(elem_c);
        let id = self.channel_defs.len();
        let c_name = format!("ZevChan_{safe}_{id}");
        let info = ChannelTypeInfo {
            c_name,
            elem_c: elem_c.to_string(),
            new_fn: format!("zev_chan_new_{safe}_{id}"),
            send_fn: format!("zev_chan_send_{safe}_{id}"),
            recv_fn: format!("zev_chan_recv_{safe}_{id}"),
            close_fn: format!("zev_chan_close_{safe}_{id}"),
        };
        self.channel_types.insert(elem_c.to_string(), info.clone());
        self.channel_defs.push(info.clone());
        info
    }

    pub(super) fn get_or_register_simd(&mut self, elem_c: &str, lanes: usize) -> SimdTypeInfo {
        let key = (elem_c.to_string(), lanes);
        if let Some(existing) = self.simd_types.get(&key) {
            return existing.clone();
        }
        let safe = Self::sanitize_c_ident(elem_c);
        let id = self.simd_defs.len();
        let c_name = format!("ZevSimd_{safe}_{lanes}_{id}");
        let info = SimdTypeInfo {
            c_name,
            elem_c: elem_c.to_string(),
            lanes,
            splat_fn: format!("zev_simd_splat_{safe}_{lanes}_{id}"),
            reduce_add_fn: format!("zev_simd_radd_{safe}_{lanes}_{id}"),
            reduce_max_fn: format!("zev_simd_rmax_{safe}_{lanes}_{id}"),
        };
        self.simd_types.insert(key, info.clone());
        self.simd_defs.push(info.clone());
        info
    }

    pub(super) fn get_or_register_result(&mut self, ok_ty: &TypeExpr, err_ty: &TypeExpr) -> ResultTypeInfo {
        let ok_c = self.c_type(ok_ty);
        let err_c = self.c_type(err_ty);
        let key = (ok_c.clone(), err_c.clone());
        if let Some(existing) = self.result_types.get(&key) {
            return existing.clone();
        }
        let c_name = format!("ZevResult_{}", self.result_defs.len());
        let info = ResultTypeInfo {
            c_name,
            ok_c,
            err_c,
        };
        self.result_types.insert(key, info.clone());
        self.result_defs.push(info.clone());
        info
    }


    pub(super) fn collect_slices_in_block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Binding { ty, value, .. } => {
                    if let Some(t) = ty {
                        self.register_slices_in_type(t);
                    }
                    self.collect_slices_in_expr(value);
                }
                Stmt::Region { name, body, .. } => {
                    self.active_regions.insert(name.clone());
                    self.collect_slices_in_block(body);
                    self.active_regions.remove(name);
                }
                Stmt::If {
                    then_block,
                    else_branch,
                    ..
                } => {
                    self.collect_slices_in_block(then_block);
                    if let Some(eb) = else_branch {
                        if let Stmt::If { then_block: b, .. } = eb.as_ref() {
                            self.collect_slices_in_block(b);
                        }
                    }
                }
                Stmt::For { body, .. }
                | Stmt::While { body, .. }
                | Stmt::Loop { body, .. }
                | Stmt::Unsafe { body, .. } => self.collect_slices_in_block(body),
                Stmt::Expr(e, _) => self.collect_slices_in_expr(e),
                _ => {}
            }
        }
    }

    pub(super) fn collect_slices_in_expr(&mut self, expr: &Expr) {
        if let Expr::Call {
            callee, type_args, args, ..
        } = expr
        {
            if let Expr::Field { obj, name } = callee.as_ref() {
                if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
                    if gname == "Simd" {
                        let (lanes, elem_c) = self.extract_simd_args(gargs);
                        self.get_or_register_simd(&elem_c, lanes);
                    }
                    if gname == "Channel" && name == "new" {
                        let elem_c = gargs
                            .first()
                            .and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.c_type(t)),
                                _ => None,
                            })
                            .unwrap_or_else(|| "int32_t".to_string());
                        self.get_or_register_channel(&elem_c);
                    }
                    if gname == "Tensor" {
                        let elem_c = gargs
                            .first()
                            .and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.c_type(t)),
                                _ => None,
                            })
                            .unwrap_or_else(|| "float".to_string());
                        self.get_or_register_tensor(&elem_c);
                    }
                }
                if let Expr::Ident(rname) = obj.as_ref() {
                    if name == "alloc" && self.active_regions.contains(rname) {
                        let elem_c = type_args
                            .first()
                            .and_then(|a| match a {
                                TypeArg::Type(t) => Some(self.c_type(t)),
                                _ => None,
                            })
                            .unwrap_or_else(|| "uint8_t".to_string());
                        self.get_or_register_slice(&elem_c);
                    }
                }
            }
            for a in args {
                if let Expr::Closure { body, .. } = &a.value {
                    self.collect_slices_in_block(body);
                }
            }
        } else if let Expr::Try(inner) = expr {
            self.collect_slices_in_expr(inner);
        }
    }


    pub(super) fn slice_elem_c_of_expr(&self, expr: &Expr) -> Option<String> {
        let ty = self.infer_type_expr(expr)?;
        self.slice_elem_c_of_type(&ty)
    }

    pub(super) fn slice_elem_c_of_type(&self, ty: &TypeExpr) -> Option<String> {
        match ty {
            TypeExpr::Named { name, args }
                if name == "Slice" || name == "MutSlice" || name == "DeviceSlice" => {
                let elem_c = args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.c_type(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "uint8_t".to_string());
                Some(elem_c)
            }
            TypeExpr::View { inner, .. } => self.slice_elem_c_of_type(inner),
            _ => None,
        }
    }

    pub(super) fn extract_simd_args(&self, args: &[TypeArg]) -> (usize, String) {
        let lanes = args
            .first()
            .and_then(|a| match a {
                TypeArg::Int(n) => n.parse::<usize>().ok(),
                _ => None,
            })
            .unwrap_or(4);
        let elem_c = args
            .get(1)
            .and_then(|a| match a {
                TypeArg::Type(t) => Some(self.c_type(t)),
                _ => None,
            })
            .unwrap_or_else(|| "float".to_string());
        (lanes, elem_c)
    }

    pub(super) fn extract_arena_cap(expr: &Expr) -> &Expr {
        let inner = match expr {
            Expr::Try(e) => e.as_ref(),
            other => other,
        };
        if let Expr::Call { args, .. } = inner {
            if let Some(first) = args.first() {
                return &first.value;
            }
        }
        inner
    }

    pub(super) fn infer_type_expr(&self, expr: &Expr) -> Option<TypeExpr> {
        match expr {
            Expr::SelfVal => self.var_types.get("self").cloned().or_else(|| {
                self.current_impl_type.as_ref().map(|tname| TypeExpr::Named {
                    name: tname.clone(),
                    args: Vec::new(),
                })
            }),
            Expr::Tuple(items) => {
                let mut tys = Vec::with_capacity(items.len());
                for it in items {
                    tys.push(self.infer_type_expr(it).unwrap_or(TypeExpr::Named {
                        name: match it {
                            Expr::Int(_) => "i32",
                            Expr::Float(_) => "f64",
                            Expr::Bool(_) => "bool",
                            Expr::String(_) => "str",
                            Expr::Char(_) => "char",
                            _ => "i64",
                        }
                        .to_string(),
                        args: Vec::new(),
                    }));
                }
                Some(TypeExpr::Tuple(tys))
            }
            Expr::Closure { params, ret, .. } => Some(TypeExpr::Fn {
                params: params.iter().filter_map(|p| p.ty.clone()).collect(),
                ret: Box::new(ret.clone().unwrap_or(TypeExpr::Unit)),
            }),
            Expr::Ident(n) => self.var_types.get(n).cloned(),
            Expr::StructLit { name, args, .. } => Some(TypeExpr::Named {
                name: name.clone(),
                args: args.clone(),
            }),
            Expr::Field { obj, name } => {
                if let Expr::Ident(enum_name) = obj.as_ref() {
                    if self.enums.contains_key(enum_name) {
                        return Some(TypeExpr::Named {
                            name: enum_name.clone(),
                            args: Vec::new(),
                        });
                    }
                }
                if let Some(TypeExpr::Named { name: struct_name, .. }) = self.infer_type_expr(obj) {
                    if let Some(fty) = self.struct_fields.get(&(struct_name, name.clone())) {
                        return Some(fty.clone());
                    }
                }
                None
            }
            Expr::Call {
                callee,
                type_args,
                args,
            } => {
                if let Expr::Ident(fname) = callee.as_ref() {
                    if let Some(cinfo) = self.closure_vars.get(fname) {
                        return cinfo.ret_ty.clone();
                    }
                    if fname == "sizeof" {
                        return Some(TypeExpr::Named {
                            name: "usize".to_string(),
                            args: Vec::new(),
                        });
                    }
                    self.fn_ret_types.get(fname).cloned()
                } else if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Expr::GenericRef { name: gname, args: gargs } = obj.as_ref() {
                        if gname == "Simd" && (name == "splat" || name == "from") {
                            return Some(TypeExpr::Named {
                                name: "Simd".to_string(),
                                args: gargs.clone(),
                            });
                        }
                        if gname == "Channel" && name == "new" {
                            return Some(TypeExpr::Named {
                                name: "Channel".to_string(),
                                args: gargs.clone(),
                            });
                        }
                        if gname == "Tensor" && (name == "zeros" || name == "from_slice") {
                            return Some(TypeExpr::Named {
                                name: "Tensor".to_string(),
                                args: gargs.clone(),
                            });
                        }
                    }
                    if let Expr::Ident(mod_name) = obj.as_ref() {
                        if mod_name == "npu" && (name == "matmul" || name == "relu") {
                            if let Some(a) = args.first() {
                                if let Some(ref t @ TypeExpr::Named { name: ref tn, .. }) =
                                    self.infer_type_expr(&a.value)
                                {
                                    if tn == "Tensor" {
                                        return Some(t.clone());
                                    }
                                }
                            }
                        }
                    }
                    if let Some(TypeExpr::Named { name: ch_name, args: ch_args }) = self.infer_type_expr(obj) {
                        if ch_name == "TcpListener" && name == "accept" {
                            return Some(TypeExpr::Named {
                                name: "TcpStream".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if ch_name == "TcpListener" && name == "local_port" {
                            return Some(TypeExpr::Named {
                                name: "u16".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if ch_name == "Simd" && (name == "reduce_add" || name == "reduce_max") {
                            return ch_args.get(1).and_then(|a| match a {
                                TypeArg::Type(t) => Some(t.clone()),
                                _ => None,
                            });
                        }
                        if ch_name == "Channel" && name == "recv" {
                            return ch_args.first().and_then(|a| match a {
                                TypeArg::Type(t) => Some(t.clone()),
                                _ => None,
                            });
                        }
                        if let Some(minfo) = self.impl_methods.get(&(ch_name.clone(), name.clone())) {
                            return minfo.ret_type.clone().map(|t| match t {
                                TypeExpr::SelfType => TypeExpr::Named {
                                    name: ch_name.clone(),
                                    args: Vec::new(),
                                },
                                other => other,
                            });
                        }
                        if ch_name == "GpuDevice" && name == "upload" {
                            if let Some(a) = args.first() {
                                if let Some(TypeExpr::Named { args: sargs, .. }) = self.infer_type_expr(&a.value) {
                                    return Some(TypeExpr::Named {
                                        name: "DeviceSlice".to_string(),
                                        args: sargs,
                                    });
                                }
                            }
                        }
                        if ch_name == "GpuDevice" && name == "alloc" {
                            let inner = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(t.clone()),
                                    _ => None,
                                })
                                .unwrap_or(TypeExpr::Named {
                                    name: "u8".to_string(),
                                    args: Vec::new(),
                                });
                            return Some(TypeExpr::Named {
                                name: "DeviceSlice".to_string(),
                                args: vec![TypeArg::Type(inner)],
                            });
                        }
                        if (ch_name == "Slice" || ch_name == "MutSlice" || ch_name == "DeviceSlice")
                            && name == "download"
                        {
                            return Some(TypeExpr::Named {
                                name: "Slice".to_string(),
                                args: ch_args,
                            });
                        }
                        if ch_name == "Tensor" && (name == "rows" || name == "cols" || name == "len") {
                            return Some(TypeExpr::Named {
                                name: "usize".to_string(),
                                args: Vec::new(),
                            });
                        }
                    }
                    if let Expr::Ident(obj_name) = obj.as_ref() {
                        if obj_name == "TcpListener" && name == "bind" {
                            return Some(TypeExpr::Named {
                                name: "TcpListener".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if obj_name == "TcpStream" && name == "connect" {
                            return Some(TypeExpr::Named {
                                name: "TcpStream".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if obj_name == "File" && (name == "create" || name == "open") {
                            return Some(TypeExpr::Named {
                                name: "File".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if obj_name == "env" && name == "arg_count" {
                            return Some(TypeExpr::Named {
                                name: "usize".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if obj_name == "env" && name == "arg" {
                            return Some(TypeExpr::Named {
                                name: "str".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if obj_name == "gpu" && name == "global_id" {
                            return Some(TypeExpr::Named {
                                name: "usize".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if obj_name == "gpu" && name == "default_device" {
                            return Some(TypeExpr::Named {
                                name: "GpuDevice".to_string(),
                                args: Vec::new(),
                            });
                        }
                        if name == "alloc" && self.active_regions.contains(obj_name) {
                            let inner = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(t.clone()),
                                    _ => None,
                                })
                                .unwrap_or(TypeExpr::Named {
                                    name: "u8".to_string(),
                                    args: Vec::new(),
                                });
                            return Some(TypeExpr::Named {
                                name: "Slice".to_string(),
                                args: vec![TypeArg::Type(inner)],
                            });
                        }
                        if self.structs.contains(obj_name) || self.enums.contains_key(obj_name) {
                            if let Some(minfo) = self.impl_methods.get(&(obj_name.clone(), name.clone())) {
                                return minfo.ret_type.clone().map(|t| match t {
                                    TypeExpr::SelfType => TypeExpr::Named {
                                        name: obj_name.clone(),
                                        args: Vec::new(),
                                    },
                                    other => other,
                                });
                            }
                        }
                        if self.enums.contains_key(obj_name) {
                            return Some(TypeExpr::Named {
                                name: obj_name.clone(),
                                args: Vec::new(),
                            });
                        }
                        if self.imported_modules.contains(obj_name) {
                            return self.fn_ret_types.get(name).cloned();
                        }
                    }
                    None
                } else {
                    None
                }
            }
            Expr::Index { obj, index } => {
                if matches!(index.as_ref(), Expr::Range { .. }) {
                    self.infer_type_expr(obj)
                } else {
                    None
                }
            }
            Expr::Binary { left, op, right } => {
                if matches!(op.as_str(), "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or") {
                    Some(TypeExpr::Named {
                        name: "bool".to_string(),
                        args: Vec::new(),
                    })
                } else {
                    self.infer_type_expr(left)
                        .or_else(|| self.infer_type_expr(right))
                }
            }
            Expr::Cast { ty, .. } => Some(ty.clone()),
            Expr::Try(inner) => {
                if let Some(TypeExpr::ErrorUnion { ok, .. }) = self.infer_type_expr(inner) {
                    Some(*ok)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub(super) fn infer_c_type(&self, expr: &Expr) -> String {
        if let Some(t) = self.infer_type_expr(expr) {
            return self.c_type(&t);
        }
        match expr {
            Expr::Int(_) => "int32_t".to_string(),
            Expr::Float(_) => "double".to_string(),
            Expr::String(_) => "const char*".to_string(),
            Expr::Char(_) => "char".to_string(),
            Expr::Bool(_) => "bool".to_string(),
            Expr::StructLit { name, .. } => name.clone(),
            Expr::Call {
                callee,
                type_args,
                args: _,
            } => {
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Expr::Ident(rname) = obj.as_ref() {
                        if name == "alloc" && self.active_regions.contains(rname) {
                            let elem_c = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.c_type(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "uint8_t".to_string());
                            if let Some(sinfo) = self.slice_types.get(&elem_c) {
                                return sinfo.c_name.clone();
                            }
                        }
                    }
                }
                "int64_t".to_string()
            }
            _ => "int64_t".to_string(),
        }
    }

    pub(super) fn c_type(&self, ty: &TypeExpr) -> String {
        match ty {
            TypeExpr::Unit => "void".to_string(),
            TypeExpr::SelfType => self
                .current_impl_type
                .clone()
                .unwrap_or_else(|| "int64_t".to_string()),
            TypeExpr::View { inner, .. } => self.c_type(inner),
            TypeExpr::ErrorUnion { ok, err } => {
                let key = (self.c_type(ok), self.c_type(err));
                self.result_types
                    .get(&key)
                    .map(|r| r.c_name.clone())
                    .unwrap_or_else(|| "int64_t".to_string())
            }
            TypeExpr::Named { name, args } => match name.as_str() {
                "Simd" => {
                    let (lanes, elem_c) = self.extract_simd_args(args);
                    self.simd_types
                        .get(&(elem_c, lanes))
                        .map(|s| s.c_name.clone())
                        .unwrap_or_else(|| "int64_t".to_string())
                }
                "Channel" => {
                    let elem_c = args
                        .first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.c_type(t)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "int32_t".to_string());
                    self.channel_types
                        .get(&elem_c)
                        .map(|c| format!("{}*", c.c_name))
                        .unwrap_or_else(|| "void*".to_string())
                }
                "GpuDevice" => "int64_t".to_string(),
                "Tensor" => {
                    let elem_c = args
                        .first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.c_type(t)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "float".to_string());
                    self.tensor_types
                        .get(&elem_c)
                        .map(|t| t.c_name.clone())
                        .unwrap_or_else(|| "int64_t".to_string())
                }
                "Slice" | "MutSlice" | "DeviceSlice" => {
                    let elem_c = args
                        .first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.c_type(t)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "uint8_t".to_string());
                    self.slice_types
                        .get(&elem_c)
                        .map(|s| s.c_name.clone())
                        .unwrap_or_else(|| "int64_t".to_string())
                }
                "i8" => "int8_t".to_string(),
                "i16" => "int16_t".to_string(),
                "i32" => "int32_t".to_string(),
                "i64" => "int64_t".to_string(),
                "isize" => "intptr_t".to_string(),
                "u8" => "uint8_t".to_string(),
                "u16" => "uint16_t".to_string(),
                "u32" => "uint32_t".to_string(),
                "u64" => "uint64_t".to_string(),
                "usize" => "size_t".to_string(),
                "f16" => "_Float16".to_string(),
                "f32" => "float".to_string(),
                "f64" => "double".to_string(),
                "bool" => "bool".to_string(),
                "char" => "char".to_string(),
                "str" => "const char*".to_string(),
                "TcpListener" => "ZevTcpListener".to_string(),
                "TcpStream" => "ZevTcpStream".to_string(),
                "File" => "ZevFile".to_string(),
                other => other.to_string(),
            },
            TypeExpr::RawPtr { is_mut, inner } => {
                let c = self.c_type(inner);
                if *is_mut {
                    format!("{c}*")
                } else {
                    format!("const {c}*")
                }
            }
            TypeExpr::Tuple(items) => {
                let fcs: Vec<String> = items.iter().map(|t| self.c_type(t)).collect();
                self.tuple_types
                    .get(&fcs)
                    .map(|t| t.c_name.clone())
                    .unwrap_or_else(|| "int64_t".to_string())
            }
            TypeExpr::Fn { params, ret } => {
                let pcs: Vec<String> = params.iter().map(|t| self.c_type(t)).collect();
                let rc = self.c_type(ret);
                self.fn_types
                    .get(&(pcs, rc))
                    .map(|f| f.c_name.clone())
                    .unwrap_or_else(|| "void*".to_string())
            }
            _ => "int64_t".to_string(),
        }
    }
}
