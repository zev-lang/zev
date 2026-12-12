use std::fmt::Write;

use zev_syntax::ast::*;

use super::LlvmEmitter;

pub(super) fn split_llvm_tuple_types(ty: &str) -> Vec<String> {
    let inner = ty.trim().trim_start_matches('{').trim_end_matches('}');
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut cur = String::new();
    for ch in inner.chars() {
        match ch {
            '{' | '<' => {
                depth += 1;
                cur.push(ch);
            }
            '}' | '>' => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if depth == 0 => {
                let s = cur.trim().to_string();
                if !s.is_empty() {
                    out.push(s);
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let s = cur.trim().to_string();
    if !s.is_empty() {
        out.push(s);
    }
    out
}

pub(super) fn ty_int_arg(args: &[TypeArg], idx: usize) -> Option<usize> {
    args.get(idx).and_then(|a| match a {
        TypeArg::Int(n) => n.parse::<usize>().ok(),
        _ => None,
    })
}

pub(super) fn sema_ty_to_llvm(ty: &zev_sema::types::Type) -> Option<String> {
    use zev_sema::types::{FloatKind, IntKind, Type};
    match ty {
        Type::Unit | Type::Never => Some("void".to_string()),
        Type::Bool => Some("i1".to_string()),
        Type::Int(IntKind::I8 | IntKind::U8) => Some("i8".to_string()),
        Type::Int(IntKind::I16 | IntKind::U16) => Some("i16".to_string()),
        Type::Int(IntKind::I32 | IntKind::U32) | Type::Char => Some("i32".to_string()),
        Type::Int(IntKind::I64 | IntKind::U64 | IntKind::Isize | IntKind::Usize) => {
            Some("i64".to_string())
        }
        Type::Float(FloatKind::F32) => Some("float".to_string()),
        Type::Float(FloatKind::F64) => Some("double".to_string()),
        Type::Str | Type::String | Type::View { .. } => Some("ptr".to_string()),
        Type::Slice(_) | Type::DeviceSlice(_) | Type::Array(_) => {
            Some("{ ptr, i64 }".to_string())
        }
        Type::Tuple(ts) => {
            let parts: Option<Vec<String>> = ts.iter().map(sema_ty_to_llvm).collect();
            parts.map(|ps| format!("{{ {} }}", ps.join(", ")))
        }
        _ => None,
    }
}

impl LlvmEmitter {
    pub(super) fn vec_elem_llvm_ty(&self, vec_ty: &str) -> Option<String> {
        let sname = vec_ty.strip_prefix("%struct.").unwrap_or(vec_ty);
        let elem = sname.strip_prefix("Vec__")?;
        Some(match elem {
            "i8" | "u8" => "i8".to_string(),
            "i16" | "u16" => "i16".to_string(),
            "i32" | "u32" => "i32".to_string(),
            "i64" | "u64" | "isize" | "usize" => "i64".to_string(),
            "i128" | "u128" => "i128".to_string(),
            "f32" => "float".to_string(),
            "f64" => "double".to_string(),
            "bool" => "i1".to_string(),
            "str" => "ptr".to_string(),
            other if self.structs.contains_key(other) => format!("%struct.{other}"),
            other if self.enums.contains_key(other) => format!("%enum.{other}"),
            _ => "i64".to_string(),
        })
    }

    pub(super) fn emit_vec_bounds_check(&mut self, vec_reg: &str, vec_ty: &str, idx_reg: &str) {
        let len = self.next_tmp();
        let _ = writeln!(self.out, "  {len} = extractvalue {vec_ty} {vec_reg}, 1");
        let neg = self.next_tmp();
        let _ = writeln!(self.out, "  {neg} = icmp slt i64 {idx_reg}, 0");
        self.emit_trap_if(&neg, true, "vec_oob");
        let oob = self.next_tmp();
        let _ = writeln!(self.out, "  {oob} = icmp uge i64 {idx_reg}, {len}");
        self.emit_trap_if(&oob, true, "vec_oob");
    }

    pub(super) fn sema_expr_type(&self, expr: &Expr) -> Option<&zev_sema::types::Type> {
        self.sema_expr_types.get(&((expr as *const Expr) as usize))
    }

    pub(super) fn sema_type_to_llvm(&self, ty: &zev_sema::types::Type) -> Option<String> {
        use zev_sema::types::{FloatKind, IntKind, Type};
        Some(match ty {
            Type::Unit | Type::Never => "void".to_string(),
            Type::Bool => "i1".to_string(),
            Type::Char => "i32".to_string(),
            Type::Int(k) => match k {
                IntKind::I8 | IntKind::U8 => "i8",
                IntKind::I16 | IntKind::U16 => "i16",
                IntKind::I32 | IntKind::U32 => "i32",
                IntKind::I64 | IntKind::U64 | IntKind::Isize | IntKind::Usize => "i64",
                IntKind::I128 | IntKind::U128 => "i128",
            }
            .to_string(),
            Type::IntLit => "i64".to_string(),
            Type::Float(k) => match k {
                FloatKind::F16 => "half",
                FloatKind::Bf16 => "bfloat",
                FloatKind::F32 => "float",
                FloatKind::F64 => "double",
            }
            .to_string(),
            Type::FloatLit => "double".to_string(),
            Type::Str => "ptr".to_string(),
            Type::RawPtr { .. } | Type::View { .. } | Type::Channel(_) => "ptr".to_string(),
            Type::Slice(_) | Type::MutSlice(_) | Type::DeviceSlice(_) => "{ ptr, i64 }".to_string(),
            Type::Struct { name, .. } => format!("%struct.{name}"),
            Type::Enum(name) => format!("%enum.{name}"),
            Type::Option(inner) => {
                let it = self.sema_type_to_llvm(inner)?;
                format!("{{ i1, {it} }}")
            }
            _ => return None,
        })
    }

    pub(super) fn infer_slice_elem_expr(&self, expr: &Expr) -> Option<String> {
        if let Some(ty) = self.sema_expr_type(expr) {
            use zev_sema::types::Type;
            match ty {
                Type::Slice(e)
                | Type::MutSlice(e)
                | Type::DeviceSlice(e)
                | Type::Array(e)
                | Type::View { inner: e, .. } => {
                    if let Some(lt) = self.sema_type_to_llvm(e) {
                        return Some(lt);
                    }
                }
                Type::Str => return Some("i8".to_string()),
                _ => {}
            }
        }
        match expr {
            Expr::Ident(n) => self.var_slice_elems.get(n).cloned(),
            Expr::Field { obj, name } => {
                let owner = match obj.as_ref() {
                    Expr::SelfVal => self.current_impl_type.clone(),
                    Expr::Ident(vn) => self.vars.get(vn).and_then(|(_, t)| t.strip_prefix("%struct.").map(|s| s.to_string())),
                    _ => None,
                }?;
                if let Some(te) = self.struct_field_type_exprs.get(&(owner, name.clone())) {
                    return self.slice_elem_llvm(te);
                }
                None
            }
            Expr::Index { obj, index } if matches!(index.as_ref(), Expr::Range { .. }) => {
                self.infer_slice_elem_expr(obj)
            }
            Expr::Try(inner) => self.infer_slice_elem_expr(inner),
            Expr::Call {
                callee,
                type_args,
                args,
            } => {
                if let Expr::Ident(fname) = callee.as_ref() {
                    if let Some(te) = self.fn_ret_type_exprs.get(fname) {
                        return self.slice_elem_llvm(te);
                    }
                } else if let Expr::Field { obj, name } = callee.as_ref() {
                    if name == "as_bytes" {
                        return Some("i8".to_string());
                    }
                    if name == "upload"
                        && let Some(a) = args.first() {
                            return self.infer_slice_elem_expr(&a.value);
                        }
                    if name == "download" {
                        return self.infer_slice_elem_expr(obj);
                    }
                    if let Expr::GenericRef { name: gname, args: gargs, .. } = obj.as_ref()
                        && matches!(gname.as_str(), "Slice" | "MutSlice" | "DeviceSlice") && name == "from_raw" {
                            let elem = gargs
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "i8".to_string());
                            return Some(elem);
                        }
                    if let Expr::Ident(rname) = obj.as_ref()
                        && name == "alloc" && self.regions.contains_key(rname) {
                            let elem_ty = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "i8".to_string());
                            return Some(elem_ty);
                        }
                    let owner = match obj.as_ref() {
                        Expr::SelfVal => self.current_impl_type.clone(),
                        Expr::Ident(vn) => self.vars.get(vn).and_then(|(_, t)| {
                            t.strip_prefix("%struct.").map(|s| s.to_string())
                        }),
                        _ => None,
                    };
                    if let Some(owner) = owner
                        && let Some(info) = self.impl_methods.get(&(owner, name.clone()))
                            && let Some(te) = &info.ret_type_expr {
                                return self.slice_elem_llvm(te);
                            }
                }
                None
            }
            _ => None,
        }
    }

    pub(super) fn slice_elem_llvm(&self, ty: &TypeExpr) -> Option<String> {
        if let TypeExpr::Named { name, args } = ty
            && matches!(name.as_str(), "Slice" | "MutSlice" | "DeviceSlice") {
                let elem = args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.llvm_ty(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "i8".to_string());
                return Some(elem);
            }
        None
    }

    pub(super) fn llvm_alignof(&self, ty: &str) -> i64 {
        let t = ty.trim();
        match t {
            "i1" | "i8" => 1,
            "i16" | "half" | "bfloat" => 2,
            "i32" | "float" => 4,
            "i64" | "double" | "ptr" => 8,
            "i128" => 16,
            _ if t.starts_with('<') && t.ends_with('>') => {
                if let Some((_, elem)) = t[1..t.len() - 1].split_once(" x ") {
                    let lanes: i64 = t[1..t.len() - 1]
                        .split_once(" x ")
                        .and_then(|(n, _)| n.trim().parse().ok())
                        .unwrap_or(4);
                    (lanes * self.llvm_sizeof(elem.trim())).clamp(4, 64)
                } else {
                    16
                }
            }
            _ if t.starts_with('[') && t.ends_with(']') => {
                if let Some((_, elem)) = t[1..t.len() - 1].split_once(" x ") {
                    self.llvm_alignof(elem.trim())
                } else {
                    8
                }
            }
            _ if t.starts_with('{') && t.ends_with('}') => {
                split_llvm_tuple_types(t)
                    .iter()
                    .map(|f| self.llvm_alignof(f))
                    .max()
                    .unwrap_or(1)
            }
            _ if t.starts_with("%struct.") => {
                let sname = &t["%struct.".len()..];
                self.structs
                    .get(sname)
                    .map(|fs| {
                        fs.iter()
                            .map(|(_, ft)| self.llvm_alignof(ft))
                            .max()
                            .unwrap_or(1)
                    })
                    .unwrap_or(8)
            }
            _ if t.starts_with("%enum.") => 8,
            _ => 8,
        }
    }

    pub(super) fn llvm_sizeof(&self, ty: &str) -> i64 {
        let t = ty.trim();
        match t {
            "void" => 0,
            "i8" | "i1" => 1,
            "i16" | "half" | "bfloat" => 2,
            "i32" | "float" => 4,
            "i64" | "double" | "ptr" => 8,
            "i128" => 16,
            _ if t.starts_with('<') && t.ends_with('>') => {
                if let Some((n_str, elem)) = t[1..t.len() - 1].split_once(" x ") {
                    let lanes: i64 = n_str.trim().parse().unwrap_or(4);
                    lanes * self.llvm_sizeof(elem.trim())
                } else {
                    16
                }
            }
            _ if t.starts_with('[') && t.ends_with(']') => {
                if let Some((n_str, elem)) = t[1..t.len() - 1].split_once(" x ") {
                    let count: i64 = n_str.trim().parse().unwrap_or(1);
                    let esz = self.llvm_sizeof(elem.trim());
                    let ealign = self.llvm_alignof(elem.trim()).max(1);
                    let stride = (esz + ealign - 1) & !(ealign - 1);
                    count * stride
                } else {
                    8
                }
            }
            _ if t.starts_with('{') && t.ends_with('}') => {
                let fields = split_llvm_tuple_types(t);
                let mut off = 0i64;
                let mut max_align = 1i64;
                for f in &fields {
                    let a = self.llvm_alignof(f).max(1);
                    let s = self.llvm_sizeof(f);
                    max_align = max_align.max(a);
                    off = (off + a - 1) & !(a - 1);
                    off += s;
                }
                (off + max_align - 1) & !(max_align - 1)
            }
            _ if t.starts_with("%struct.") => {
                let sname = &t["%struct.".len()..];
                if let Some(fs) = self.structs.get(sname) {
                    let mut off = 0i64;
                    let mut max_align = 1i64;
                    for (_, ft) in fs {
                        let a = self.llvm_alignof(ft).max(1);
                        let s = self.llvm_sizeof(ft);
                        max_align = max_align.max(a);
                        off = (off + a - 1) & !(a - 1);
                        off += s;
                    }
                    ((off + max_align - 1) & !(max_align - 1)).max(1)
                } else {
                    8
                }
            }
            _ if t.starts_with("%enum.") => {
                let ename = &t["%enum.".len()..];
                if let Some(vs) = self.enums.get(ename) {
                    let mut max_pay = 0i64;
                    let mut max_align = 8i64;
                    for v in vs {
                        let mut off = 0i64;
                        for pt in &v.payload_tys {
                            let a = self.llvm_alignof(pt).max(1);
                            max_align = max_align.max(a);
                            off = (off + a - 1) & !(a - 1);
                            off += self.llvm_sizeof(pt);
                        }
                        if off > max_pay {
                            max_pay = off;
                        }
                    }
                    if max_pay == 0 {
                        4
                    } else {
                        let storage = Self::payload_storage_ty(max_pay as usize, max_align);
                        self.llvm_sizeof(&format!("{{ i32, {storage} }}"))
                    }
                } else {
                    16
                }
            }
            _ => 8,
        }
    }

    pub(super) fn zero_val_for(ty: &str) -> &'static str {
        let t = ty.trim();
        if t == "ptr" {
            "null"
        } else if matches!(t, "float" | "double" | "half" | "bfloat") {
            "0.0"
        } else if t.starts_with('{')
            || t.starts_with('<')
            || t.starts_with('[')
            || t.starts_with("%struct.")
            || t.starts_with("%enum.")
        {
            "zeroinitializer"
        } else {
            "0"
        }
    }

    pub(super) fn is_unsigned_ty(ty: &TypeExpr) -> bool {
        match ty {
            TypeExpr::Named { name, args } => {
                if matches!(
                    name.as_str(),
                    "u8" | "u16" | "u32" | "u64" | "u128" | "usize"
                ) {
                    return true;
                }
                if name == "Simd"
                    && let Some(TypeArg::Type(elem)) = args.get(1)
                {
                    return Self::is_unsigned_ty(elem);
                }
                false
            }
            _ => false,
        }
    }

    fn infer_expr_type_expr(&self, expr: &Expr) -> Option<TypeExpr> {
        match expr {
            Expr::SelfVal => self.current_impl_type.as_ref().map(|s| TypeExpr::Named {
                name: s.clone(),
                args: Vec::new(),
            }),
            Expr::Ident(n) => self.var_type_exprs.get(n).cloned().or_else(|| {
                let llvm_t = if self.mut_vars.contains(n) {
                    self.mut_var_types
                        .get(n)
                        .or_else(|| self.vars.get(n).map(|(_, t)| t))?
                } else {
                    &self.vars.get(n)?.1
                };
                llvm_t.strip_prefix("%struct.").map(|s| TypeExpr::Named {
                    name: s.to_string(),
                    args: Vec::new(),
                })
            }),
            Expr::Field { obj, name } => {
                let owner = self.infer_expr_type_expr(obj).and_then(|te| match te {
                    TypeExpr::Named { name, .. } => Some(name),
                    _ => None,
                })?;
                self.struct_field_type_exprs.get(&(owner, name.clone())).cloned()
            }
            Expr::Index { obj, .. } => match self.infer_expr_type_expr(obj)? {
                TypeExpr::Array { elem, .. } | TypeExpr::RawPtr { inner: elem, .. } => Some(*elem),
                TypeExpr::Named { name, args } if name == "Slice" || name == "MutSlice" => {
                    args.first().and_then(|a| match a {
                        TypeArg::Type(t) => Some(t.clone()),
                        _ => None,
                    })
                }
                _ => None,
            },
            Expr::Try(inner) => self.infer_expr_type_expr(inner),
            _ => None,
        }
    }

    pub(super) fn infer_ptr_elem(&self, obj: &Expr) -> String {
        if let Some(zev_sema::types::Type::RawPtr { inner, .. }) = self.sema_expr_type(obj)
            && let Some(lt) = self.sema_type_to_llvm(inner)
        {
            return lt;
        }
        match obj {
            Expr::Ident(n) => self.var_ptr_elems.get(n).cloned().unwrap_or_else(|| "i8".to_string()),
            Expr::Field { obj: fobj, name: fname } => {
                let owner = match fobj.as_ref() {
                    Expr::SelfVal => self.current_impl_type.clone(),
                    Expr::Ident(vn) => self.vars.get(vn).and_then(|(_, t)| t.strip_prefix("%struct.").map(|s| s.to_string())),
                    _ => None,
                };
                owner
                    .and_then(|o| self.struct_field_type_exprs.get(&(o, fname.clone())))
                    .and_then(|te| match te {
                        TypeExpr::RawPtr { inner, .. } => Some(self.llvm_ty(inner)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "i8".to_string())
            }
            _ => "i8".to_string(),
        }
    }

    pub(super) fn expr_is_unsigned(&self, expr: &Expr) -> bool {
        if let Some(ty) = self.sema_expr_type(expr) {
            use zev_sema::types::{IntKind, Type};
            match ty {
                Type::Int(k) => {
                    return matches!(
                        k,
                        IntKind::U8
                            | IntKind::U16
                            | IntKind::U32
                            | IntKind::U64
                            | IntKind::U128
                            | IntKind::Usize
                    );
                }
                Type::IntLit | Type::Unknown => {}
                _ => return false,
            }
        }
        match expr {
            Expr::Int(raw) => {
                raw.ends_with("_u8")
                    || raw.ends_with("_u16")
                    || raw.ends_with("_u32")
                    || raw.ends_with("_u64")
                    || raw.ends_with("_u128")
                    || raw.ends_with("_usize")
            }
            Expr::Try(inner) => self.expr_is_unsigned(inner),
            Expr::Ident(n) => {
                self.unsigned_vars.contains(n)
                    || self
                        .var_type_exprs
                        .get(n)
                        .is_some_and(Self::is_unsigned_ty)
            }
            Expr::Field { .. } | Expr::Index { .. } => self
                .infer_expr_type_expr(expr)
                .as_ref()
                .is_some_and(Self::is_unsigned_ty),
            Expr::Cast { ty, .. } => Self::is_unsigned_ty(ty),
            Expr::Call { callee, type_args, .. } => match callee.as_ref() {
                Expr::Ident(fn_n) if fn_n == "try_cast" => {
                    matches!(type_args.first(), Some(TypeArg::Type(ty)) if Self::is_unsigned_ty(ty))
                }
                Expr::Ident(fn_n) => self.unsigned_fns.contains(fn_n),
                Expr::Field { obj, name }
                    if matches!(
                        name.as_str(),
                        "saturating_add"
                            | "saturating_sub"
                            | "saturating_mul"
                            | "wrapping_add"
                            | "wrapping_sub"
                            | "wrapping_mul"
                    ) =>
                {
                    self.expr_is_unsigned(obj)
                }
                Expr::Field { obj, .. } => match obj.as_ref() {
                    Expr::GenericRef { name: gname, args: gargs, .. } if gname == "Simd" => {
                        matches!(gargs.get(1), Some(TypeArg::Type(t)) if Self::is_unsigned_ty(t))
                    }
                    _ => false,
                },
                _ => false,
            },
            Expr::Binary { op, left, right } => {
                if matches!(op.as_str(), "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or") {
                    false
                } else {
                    self.expr_is_unsigned(left) || self.expr_is_unsigned(right)
                }
            }
            _ => false,
        }
    }

    pub(super) fn payload_storage_ty(max_bytes: usize, max_align: i64) -> String {
        if max_align >= 32 {
            let units = max_bytes.div_ceil(32).max(1);
            format!("[{units} x <4 x i64>]")
        } else if max_align >= 16 {
            let units = max_bytes.div_ceil(16).max(1);
            format!("[{units} x i128]")
        } else {
            let words = max_bytes.div_ceil(8).max(1);
            format!("[{words} x i64]")
        }
    }

    pub(super) fn llvm_ty(&self, ty: &TypeExpr) -> String {
        self.llvm_ty_depth(ty, 0)
    }

    pub(super) fn llvm_ty_depth(&self, ty: &TypeExpr, depth: usize) -> String {
        if depth > 32 {
            return "i64".to_string();
        }
        match ty {
            TypeExpr::Unit | TypeExpr::Never => "void".to_string(),
            TypeExpr::SelfType => self
                .current_impl_type
                .as_ref()
                .map(|n| self.self_llvm_ty(n))
                .unwrap_or_else(|| "i64".to_string()),
            TypeExpr::Named { name, args } => match name.as_str() {
                "i8" | "u8" => "i8".to_string(),
                "i16" | "u16" => "i16".to_string(),
                "i32" | "u32" | "char" => "i32".to_string(),
                "i64" | "u64" | "isize" | "usize" => "i64".to_string(),
                "i128" | "u128" => "i128".to_string(),
                "bool" => "i1".to_string(),
                "f16" => "half".to_string(),
                "bf16" => "bfloat".to_string(),
                "f32" => "float".to_string(),
                "f64" => "double".to_string(),
                "str" => "ptr".to_string(),
                "Slice" | "MutSlice" | "DeviceSlice" => "{ ptr, i64 }".to_string(),
                "Simd" => {
                    let lanes = ty_int_arg(args, 0).unwrap_or(4);
                    let elem = args
                        .get(1)
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.llvm_ty_depth(t, depth + 1)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "float".to_string());
                    format!("<{lanes} x {elem}>")
                }
                "TcpListener" | "TcpStream" => "i32".to_string(),
                "File" | "Channel" => "ptr".to_string(),
                "GpuDevice" => "i64".to_string(),
                "Option" => {
                    let inner_lt = args
                        .first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.llvm_ty_depth(t, depth + 1)),
                            _ => None,
                        })
                        .unwrap_or_else(|| "i64".to_string());
                    let inner_sz = self.llvm_sizeof(&inner_lt);
                    let inner_align = self.llvm_alignof(&inner_lt);
                    if inner_sz <= 8 && inner_align <= 8 {
                        "%enum.Option".to_string()
                    } else {
                        let storage = Self::payload_storage_ty(inner_sz as usize, inner_align);
                        format!("{{ i32, {storage} }}")
                    }
                }
                other if self.type_aliases.contains_key(other) => {
                    let aliased = self.type_aliases.get(other).unwrap().clone();
                    self.llvm_ty_depth(&aliased, depth + 1)
                }
                other if self.structs.contains_key(other) => format!("%struct.{other}"),
                other if self.enums.contains_key(other) => format!("%enum.{other}"),
                _ => "i64".to_string(),
            },
            TypeExpr::ErrorUnion { ok, err } => {
                let ok_lt = self.llvm_ty_depth(ok, depth + 1);
                let err_lt = self.llvm_ty_depth(err, depth + 1);
                let ok_sz = self.llvm_sizeof(&ok_lt) as usize;
                let err_sz = self.llvm_sizeof(&err_lt) as usize;
                let max_align = self.llvm_alignof(&ok_lt).max(self.llvm_alignof(&err_lt)).max(8);
                let storage = Self::payload_storage_ty(ok_sz.max(err_sz), max_align);
                format!("{{ i1, {storage} }}")
            }
            TypeExpr::Tuple(ts) => {
                let parts: Vec<String> = ts.iter().map(|t| self.llvm_ty_depth(t, depth + 1)).collect();
                format!("{{ {} }}", parts.join(", "))
            }
            TypeExpr::RawPtr { .. } | TypeExpr::View { .. } => "ptr".to_string(),
            TypeExpr::Fn { .. } => "{ ptr, ptr }".to_string(),
            TypeExpr::Array { elem, len } => {
                let n = self.eval_ctfe_int(len).unwrap_or(1).max(0);
                let et = self.llvm_ty_depth(elem, depth + 1);
                format!("[{n} x {et}]")
            }
        }
    }

    pub(super) fn eval_ctfe_int(&self, expr: &Expr) -> Option<i64> {
        let env = zev_syntax::ctfe::CtfeEnv {
            const_fns: self.ctfe_fns.iter().map(|(k, v)| (k.clone(), v)).collect(),
            consts: self.ctfe_consts.clone(),
        };
        env.eval_int(expr)
    }

    pub(super) fn coerce(&mut self, reg: &str, from: &str, to: &str) -> String {
        self.coerce_signedness(reg, from, to, false)
    }

    pub(super) fn coerce_signedness(&mut self, reg: &str, from: &str, to: &str, is_unsigned: bool) -> String {
        if from == to || to == "void" {
            return reg.to_string();
        }
        if from.starts_with('[') && from.ends_with(']') && to.starts_with('[') && to.ends_with(']')
            && let (Some((fn_s, fe)), Some((tn_s, te))) = (
                from[1..from.len() - 1].split_once(" x "),
                to[1..to.len() - 1].split_once(" x "),
            )
                && fn_s.trim() == tn_s.trim() {
                    let count: usize = fn_s.trim().parse().unwrap_or(0);
                    let mut cur = "undef".to_string();
                    for idx in 0..count {
                        let ex = self.next_tmp();
                        let _ = writeln!(self.out, "  {ex} = extractvalue {from} {reg}, {idx}");
                        let ce = self.coerce_signedness(&ex, fe.trim(), te.trim(), is_unsigned);
                        let ins = self.next_tmp();
                        let _ = writeln!(self.out, "  {ins} = insertvalue {to} {cur}, {} {ce}, {idx}", te.trim());
                        cur = ins;
                    }
                    return cur;
                }
        if (from.starts_with("%enum.Option") || from.starts_with("{ i32, ["))
            && (to.starts_with("%enum.Option") || to.starts_with("{ i32, ["))
        {
            let tmp_f = self.next_tmp();
            let tmp_t = self.next_tmp();
            let _ = writeln!(self.out, "  {tmp_f} = alloca {from}");
            let _ = writeln!(self.out, "  store {from} {reg}, ptr {tmp_f}");
            let _ = writeln!(self.out, "  {tmp_t} = alloca {to}");
            let _ = writeln!(self.out, "  store {to} zeroinitializer, ptr {tmp_t}");
            let copy_sz = self.llvm_sizeof(from).min(self.llvm_sizeof(to));
            let _ = writeln!(
                self.out,
                "  call void @llvm.memcpy.p0.p0.i64(ptr {tmp_t}, ptr {tmp_f}, i64 {copy_sz}, i1 false)"
            );
            let loaded = self.next_tmp();
            let _ = writeln!(self.out, "  {loaded} = load {to}, ptr {tmp_t}");
            return loaded;
        }
        let res = self.next_tmp();
        match (from, to) {
            ("i64", "i128")
            | ("i32", "i128")
            | ("i16", "i128")
            | ("i8", "i128")
            | ("i32", "i64")
            | ("i16", "i64")
            | ("i8", "i64")
            | ("i16", "i32")
            | ("i8", "i32")
            | ("i8", "i16") => {
                let op = if is_unsigned { "zext" } else { "sext" };
                let _ = writeln!(self.out, "  {res} = {op} {from} {reg} to {to}");
            }
            ("i1", "i128") | ("i1", "i32") | ("i1", "i64") | ("i1", "i16") | ("i1", "i8") => {
                let _ = writeln!(self.out, "  {res} = zext i1 {reg} to {to}");
            }
            ("i128", "i64")
            | ("i128", "i32")
            | ("i128", "i16")
            | ("i128", "i8")
            | ("i64", "i32")
            | ("i64", "i16")
            | ("i64", "i8")
            | ("i32", "i16")
            | ("i32", "i8")
            | ("i16", "i8") => {
                let _ = writeln!(self.out, "  {res} = trunc {from} {reg} to {to}");
            }
            ("i128", "i1") | ("i64", "i1") | ("i32", "i1") | ("i16", "i1") | ("i8", "i1") => {
                let _ = writeln!(self.out, "  {res} = icmp ne {from} {reg}, 0");
            }
            ("ptr", "i64") | ("ptr", "i32") => {
                let _ = writeln!(self.out, "  {res} = ptrtoint ptr {reg} to {to}");
            }
            ("i64", "ptr") | ("i32", "ptr") => {
                let _ = writeln!(self.out, "  {res} = inttoptr {from} {reg} to ptr");
            }
            ("float", "double")
            | ("half", "float")
            | ("half", "double")
            | ("bfloat", "float")
            | ("bfloat", "double") => {
                let _ = writeln!(self.out, "  {res} = fpext {from} {reg} to {to}");
            }
            ("double", "float")
            | ("float", "half")
            | ("double", "half")
            | ("float", "bfloat")
            | ("double", "bfloat") => {
                let _ = writeln!(self.out, "  {res} = fptrunc {from} {reg} to {to}");
            }
            ("i8", "float")
            | ("i16", "float")
            | ("i32", "float")
            | ("i64", "float")
            | ("i8", "double")
            | ("i16", "double")
            | ("i32", "double")
            | ("i64", "double") => {
                let op = if is_unsigned { "uitofp" } else { "sitofp" };
                let _ = writeln!(self.out, "  {res} = {op} {from} {reg} to {to}");
            }
            ("float", "i8")
            | ("float", "i16")
            | ("float", "i32")
            | ("float", "i64")
            | ("double", "i8")
            | ("double", "i16")
            | ("double", "i32")
            | ("double", "i64") => {
                let op = if is_unsigned { "fptoui" } else { "fptosi" };
                let _ = writeln!(self.out, "  {res} = {op} {from} {reg} to {to}");
            }
            _ => return reg.to_string(),
        }
        res
    }
}
