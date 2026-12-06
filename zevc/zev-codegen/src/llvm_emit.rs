use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use zev_syntax::ast::*;

pub fn emit_llvm_ir(prog: &Program) -> Result<String, String> {
    let mono = crate::monomorph::monomorphize(prog);
    let mut e = LlvmEmitter {
        out: String::new(),
        globals: String::new(),
        tmp_id: 0,
        str_id: 0,
        vars: HashMap::new(),
        var_slice_elems: HashMap::new(),
        unsigned_vars: HashSet::new(),
        mut_vars: HashSet::new(),
        fn_sigs: HashMap::new(),
        structs: HashMap::new(),
        impl_methods: HashMap::new(),
        regions: HashMap::new(),
        current_impl_type: None,
        loop_stack: Vec::new(),
    };
    e.emit_program(&mono)?;
    Ok(format!(
        "; Zev Stage 2 Direct LLVM IR\ntarget triple = \"x86_64-pc-linux-gnu\"\n\ndeclare i32 @printf(ptr, ...)\ndeclare ptr @malloc(i64)\ndeclare void @free(ptr)\n\n{}\n{}",
        e.globals, e.out
    ))
}

#[derive(Clone)]
struct LlvmImplInfo {
    ir_name: String,
    has_self: bool,
    mut_self: bool,
    ret_ty: String,
}

struct LlvmEmitter {
    out: String,
    globals: String,
    tmp_id: usize,
    str_id: usize,
    vars: HashMap<String, (String, String)>, // zev_name -> (alloca_reg, llvm_ty)
    var_slice_elems: HashMap<String, String>,
    unsigned_vars: HashSet<String>,
    mut_vars: HashSet<String>,
    fn_sigs: HashMap<String, String>,          // fn_name -> llvm_ret_ty
    structs: HashMap<String, Vec<(String, String)>>, // struct_name -> [(field_name, llvm_ty)]
    impl_methods: HashMap<(String, String), LlvmImplInfo>,
    regions: HashMap<String, (String, String)>, // region_name -> (buf_ptr_reg, off_alloca)
    current_impl_type: Option<String>,
    loop_stack: Vec<(String, String)>,         // (cond_lbl, end_lbl)
}

impl LlvmEmitter {
    fn next_tmp(&mut self) -> String {
        let id = self.tmp_id;
        self.tmp_id += 1;
        format!("%t{id}")
    }

    fn next_lbl(&mut self, prefix: &str) -> String {
        let id = self.tmp_id;
        self.tmp_id += 1;
        format!("{prefix}_{id}")
    }

    fn add_global_str(&mut self, text: &str) -> (String, usize) {
        let id = self.str_id;
        self.str_id += 1;
        let mut esc = String::new();
        let mut byte_len = 1usize; // NUL
        for b in text.bytes() {
            byte_len += 1;
            if b.is_ascii_graphic() && b != b'"' && b != b'\\' {
                esc.push(b as char);
            } else {
                let _ = write!(esc, "\\{b:02X}");
            }
        }
        let name = format!("@.str.{id}");
        let _ = writeln!(
            self.globals,
            "{name} = private unnamed_addr constant [{byte_len} x i8] c\"{esc}\\00\", align 1"
        );
        (name, byte_len)
    }

    fn infer_slice_elem_expr(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Ident(n) => self.var_slice_elems.get(n).cloned(),
            Expr::Call {
                callee, type_args, ..
            } => {
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Expr::Ident(rname) = obj.as_ref() {
                        if name == "alloc" && self.regions.contains_key(rname) {
                            let elem_ty = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "i8".to_string());
                            return Some(elem_ty);
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn slice_elem_llvm(&self, ty: &TypeExpr) -> Option<String> {
        if let TypeExpr::Named { name, args } = ty {
            if matches!(name.as_str(), "Slice" | "MutSlice" | "DeviceSlice") {
                let elem = args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.llvm_ty(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "i8".to_string());
                return Some(elem);
            }
        }
        None
    }

    fn llvm_sizeof(ty: &str) -> i64 {
        match ty {
            "i8" | "i1" => 1,
            "i16" => 2,
            "i32" | "float" => 4,
            "i64" | "double" | "ptr" => 8,
            "{ ptr, i64 }" => 16,
            _ => 8,
        }
    }

    fn is_unsigned_ty(ty: &TypeExpr) -> bool {
        matches!(
            ty,
            TypeExpr::Named { name, .. }
                if matches!(name.as_str(), "u8" | "u16" | "u32" | "u64" | "usize")
        )
    }

    fn expr_is_unsigned(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Ident(n) => self.unsigned_vars.contains(n),
            Expr::Cast { ty, .. } => Self::is_unsigned_ty(ty),
            Expr::Binary { left, right, .. } => {
                self.expr_is_unsigned(left) || self.expr_is_unsigned(right)
            }
            _ => false,
        }
    }

    fn llvm_ty(&self, ty: &TypeExpr) -> String {
        match ty {
            TypeExpr::Unit | TypeExpr::Never => "void".to_string(),
            TypeExpr::Named { name, .. } => match name.as_str() {
                "i8" | "u8" | "char" => "i8".to_string(),
                "i16" | "u16" => "i16".to_string(),
                "i32" | "u32" => "i32".to_string(),
                "i64" | "u64" | "isize" | "usize" => "i64".to_string(),
                "bool" => "i1".to_string(),
                "f32" => "float".to_string(),
                "f64" => "double".to_string(),
                "str" => "ptr".to_string(),
                "Slice" | "MutSlice" | "DeviceSlice" => "{ ptr, i64 }".to_string(),
                other if self.structs.contains_key(other) => format!("%struct.{other}"),
                _ => "i64".to_string(),
            },
            TypeExpr::RawPtr { .. } | TypeExpr::View { .. } => "ptr".to_string(),
            _ => "i64".to_string(),
        }
    }

    fn emit_program(&mut self, prog: &Program) -> Result<(), String> {
        for item in &prog.items {
            if let Item::Struct(s) = item {
                let mut fields = Vec::with_capacity(s.fields.len());
                let mut field_tys = Vec::with_capacity(s.fields.len());
                for f in &s.fields {
                    let ft = self.llvm_ty(&f.ty);
                    field_tys.push(ft.clone());
                    fields.push((f.name.clone(), ft));
                }
                let _ = writeln!(
                    self.globals,
                    "%struct.{} = type {{ {} }}",
                    s.name,
                    field_tys.join(", ")
                );
                self.structs.insert(s.name.clone(), fields);
            }
        }
        for item in &prog.items {
            if let Item::Fn(f) = item {
                let ret = if f.name == "main" && f.ret_type.is_none() {
                    "i32".to_string()
                } else {
                    f.ret_type
                        .as_ref()
                        .map(|t| self.llvm_ty(t))
                        .unwrap_or_else(|| "void".to_string())
                };
                self.fn_sigs.insert(f.name.clone(), ret);
            } else if let Item::ExternBlock { fns, .. } = item {
                for f in fns {
                    let ret = f
                        .ret_type
                        .as_ref()
                        .map(|t| self.llvm_ty(t))
                        .unwrap_or_else(|| "void".to_string());
                    self.fn_sigs.insert(f.name.clone(), ret.clone());
                    let params: Vec<String> = f
                        .params
                        .iter()
                        .map(|p| p.ty.as_ref().map(|t| self.llvm_ty(t)).unwrap_or_else(|| "i64".to_string()))
                        .collect();
                    let _ = writeln!(self.out, "declare {ret} @{}({})", f.name, params.join(", "));
                }
            } else if let Item::Impl(im) = item {
                if let TypeExpr::Named { name: target_name, .. } = &im.target {
                    for m in &im.methods {
                        let ir_name = format!("{target_name}_{}", m.name);
                        let has_self = m.params.first().is_some_and(|p| p.name == "self");
                        let mut_self = m
                            .params
                            .first()
                            .is_some_and(|p| p.name == "self" && p.intent == Intent::Mut);
                        let ret_ty = m
                            .ret_type
                            .as_ref()
                            .map(|t| match t {
                                TypeExpr::SelfType => format!("%struct.{target_name}"),
                                other => self.llvm_ty(other),
                            })
                            .unwrap_or_else(|| "void".to_string());
                        self.impl_methods.insert(
                            (target_name.clone(), m.name.clone()),
                            LlvmImplInfo {
                                ir_name,
                                has_self,
                                mut_self,
                                ret_ty,
                            },
                        );
                    }
                }
            }
        }

        for item in &prog.items {
            if let Item::Fn(f) = item {
                self.emit_fn(f, None)?;
            } else if let Item::Impl(im) = item {
                if let TypeExpr::Named { name: target_name, .. } = &im.target {
                    self.current_impl_type = Some(target_name.clone());
                    for m in &im.methods {
                        let ir_name = format!("{target_name}_{}", m.name);
                        self.emit_fn(m, Some(&ir_name))?;
                    }
                    self.current_impl_type = None;
                }
            }
        }
        Ok(())
    }

    fn emit_fn(&mut self, f: &FnDecl, override_name: Option<&str>) -> Result<(), String> {
        let Some(body) = &f.body else { return Ok(()) };
        self.vars.clear();
        self.var_slice_elems.clear();
        self.unsigned_vars.clear();
        self.mut_vars.clear();
        self.tmp_id = 0;

        let ir_name = override_name.unwrap_or(&f.name);
        let is_main = ir_name == "main" && f.ret_type.is_none();
        let ret_ty = if is_main {
            "i32".to_string()
        } else {
            f.ret_type
                .as_ref()
                .map(|t| match t {
                    TypeExpr::SelfType => self
                        .current_impl_type
                        .as_ref()
                        .map(|n| format!("%struct.{n}"))
                        .unwrap_or_else(|| "i64".to_string()),
                    other => self.llvm_ty(other),
                })
                .unwrap_or_else(|| "void".to_string())
        };

        let mut sig_params = Vec::new();
        for p in &f.params {
            let ty = if p.name == "self" {
                if p.intent == Intent::Mut {
                    "ptr".to_string()
                } else {
                    self.current_impl_type
                        .as_ref()
                        .map(|n| format!("%struct.{n}"))
                        .unwrap_or_else(|| "i64".to_string())
                }
            } else if p.intent == Intent::Mut {
                "ptr".to_string()
            } else {
                p.ty.as_ref()
                    .map(|t| self.llvm_ty(t))
                    .unwrap_or_else(|| "i64".to_string())
            };
            sig_params.push(format!("{ty} %arg_{}", p.name));
        }

        let _ = writeln!(
            self.out,
            "define {ret_ty} @{ir_name}({}) {{\nentry:",
            sig_params.join(", ")
        );

        for p in &f.params {
            if p.intent == Intent::Mut {
                self.mut_vars.insert(p.name.clone());
            }
            let ty = if p.name == "self" {
                if p.intent == Intent::Mut {
                    "ptr".to_string()
                } else {
                    self.current_impl_type
                        .as_ref()
                        .map(|n| format!("%struct.{n}"))
                        .unwrap_or_else(|| "i64".to_string())
                }
            } else if p.intent == Intent::Mut {
                "ptr".to_string()
            } else {
                p.ty.as_ref()
                    .map(|t| self.llvm_ty(t))
                    .unwrap_or_else(|| "i64".to_string())
            };
            let ptr = self.next_tmp();
            let _ = writeln!(self.out, "  {ptr} = alloca {ty}");
            let _ = writeln!(self.out, "  store {ty} %arg_{}, ptr {ptr}", p.name);
            self.vars.insert(p.name.clone(), (ptr, ty));
            if let Some(pty) = &p.ty {
                if Self::is_unsigned_ty(pty) {
                    self.unsigned_vars.insert(p.name.clone());
                }
                if let Some(elem) = self.slice_elem_llvm(pty) {
                    self.var_slice_elems.insert(p.name.clone(), elem);
                }
            }
        }

        let terminated = self.emit_block(body, &ret_ty)?;
        if !terminated {
            if is_main {
                self.out.push_str("  ret i32 0\n");
            } else if ret_ty == "void" {
                self.out.push_str("  ret void\n");
            } else {
                let _ = writeln!(self.out, "  ret {ret_ty} 0");
            }
        }
        self.out.push_str("}\n\n");
        Ok(())
    }

    fn emit_block(&mut self, block: &Block, ret_ty: &str) -> Result<bool, String> {
        for s in &block.stmts {
            if self.emit_stmt(s, ret_ty)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn emit_stmt(&mut self, stmt: &Stmt, ret_ty: &str) -> Result<bool, String> {
        match stmt {
            Stmt::Binding {
                pattern, ty, value, ..
            } => {
                let Pattern::Ident(name) = pattern else {
                    return Err("LLVM IR emitter supports identifier bindings only".into());
                };
                let (val_reg, val_ty) = self.emit_expr(value)?;
                let target_ty = ty.as_ref().map(|t| self.llvm_ty(t)).unwrap_or(val_ty.clone());
                let coerced = self.coerce(&val_reg, &val_ty, &target_ty);
                let ptr = self.next_tmp();
                let _ = writeln!(self.out, "  {ptr} = alloca {target_ty}");
                let _ = writeln!(self.out, "  store {target_ty} {coerced}, ptr {ptr}");
                self.vars.insert(name.clone(), (ptr, target_ty));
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
                    let elem_ty = self
                        .infer_slice_elem_expr(obj)
                        .unwrap_or_else(|| "i32".to_string());
                    let (sr, _) = self.emit_expr(obj)?;
                    let sptr = self.next_tmp();
                    let _ = writeln!(self.out, "  {sptr} = extractvalue {{ ptr, i64 }} {sr}, 0");
                    let (ir, it) = self.emit_expr(index)?;
                    let i64_reg = self.coerce(&ir, &it, "i64");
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
                        Expr::Ident(vname) => self.vars.get(vname).cloned(),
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
                let (ptr, var_ty) = self
                    .vars
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("unknown variable `{name}`"))?;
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
                    let c = self.coerce(&r, &t, ret_ty);
                    let _ = writeln!(self.out, "  ret {ret_ty} {c}");
                } else if ret_ty == "void" {
                    self.out.push_str("  ret void\n");
                } else {
                    let _ = writeln!(self.out, "  ret {ret_ty} 0");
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
                let _ = writeln!(self.out, "{then_lbl}:");
                let then_term = self.emit_block(then_block, ret_ty)?;
                if !then_term {
                    let _ = writeln!(self.out, "  br label %{merge_lbl}");
                }
                let mut else_term = false;
                if let Some(eb) = else_branch {
                    let _ = writeln!(self.out, "{else_lbl}:");
                    else_term = self.emit_stmt(eb, ret_ty)?;
                    if !else_term {
                        let _ = writeln!(self.out, "  br label %{merge_lbl}");
                    }
                }
                if then_term && else_term {
                    Ok(true)
                } else {
                    let _ = writeln!(self.out, "{merge_lbl}:");
                    Ok(false)
                }
            }
            Stmt::While { cond, body, .. } => {
                let cond_lbl = self.next_lbl("wcond");
                let body_lbl = self.next_lbl("wbody");
                let end_lbl = self.next_lbl("wend");
                let _ = writeln!(self.out, "  br label %{cond_lbl}");
                let _ = writeln!(self.out, "{cond_lbl}:");
                let (cr, ct) = self.emit_expr(cond)?;
                let cbool = self.coerce(&cr, &ct, "i1");
                let _ = writeln!(
                    self.out,
                    "  br i1 {cbool}, label %{body_lbl}, label %{end_lbl}"
                );
                let _ = writeln!(self.out, "{body_lbl}:");
                self.loop_stack.push((cond_lbl.clone(), end_lbl.clone()));
                let term = self.emit_block(body, ret_ty)?;
                self.loop_stack.pop();
                if !term {
                    let _ = writeln!(self.out, "  br label %{cond_lbl}");
                }
                let _ = writeln!(self.out, "{end_lbl}:");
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
            Stmt::Expr(e, _) => {
                let _ = self.emit_expr(e)?;
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    fn coerce(&mut self, reg: &str, from: &str, to: &str) -> String {
        if from == to || to == "void" {
            return reg.to_string();
        }
        let res = self.next_tmp();
        match (from, to) {
            ("i32", "i64") | ("i16", "i64") | ("i8", "i64") | ("i16", "i32") | ("i8", "i32") => {
                let _ = writeln!(self.out, "  {res} = sext {from} {reg} to {to}");
            }
            ("i1", "i32") | ("i1", "i64") => {
                let _ = writeln!(self.out, "  {res} = zext i1 {reg} to {to}");
            }
            ("i64", "i32") | ("i64", "i16") | ("i64", "i8") | ("i32", "i16") | ("i32", "i8") => {
                let _ = writeln!(self.out, "  {res} = trunc {from} {reg} to {to}");
            }
            ("i64", "i1") | ("i32", "i1") => {
                let _ = writeln!(self.out, "  {res} = icmp ne {from} {reg}, 0");
            }
            _ => return reg.to_string(),
        }
        res
    }

    fn emit_expr(&mut self, expr: &Expr) -> Result<(String, String), String> {
        match expr {
            Expr::Int(n) => {
                let clean: String = n.chars().filter(|&c| c != '_').collect();
                let (val, is_wide) = if let Some(hex) = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")) {
                    let v = u64::from_str_radix(hex, 16).unwrap_or(0);
                    (v.to_string(), v > i32::MAX as u64)
                } else if let Some(bin) = clean.strip_prefix("0b").or_else(|| clean.strip_prefix("0B")) {
                    let v = u64::from_str_radix(bin, 2).unwrap_or(0);
                    (v.to_string(), v > i32::MAX as u64)
                } else {
                    let v = clean.parse::<i64>().unwrap_or(0);
                    (v.to_string(), v > i32::MAX as i64 || v < i32::MIN as i64)
                };
                Ok((val, if is_wide { "i64" } else { "i32" }.to_string()))
            }
            Expr::Float(f) => {
                let norm = if f.contains('.') {
                    f.clone()
                } else {
                    format!("{f}.0")
                };
                Ok((norm, "double".to_string()))
            }
            Expr::Bool(b) => Ok((if *b { "1" } else { "0" }.to_string(), "i1".to_string())),
            Expr::String(s) => {
                let (gname, _) = self.add_global_str(s);
                Ok((gname, "ptr".to_string()))
            }
            Expr::SelfVal => {
                let (ptr, ty) = self
                    .vars
                    .get("self")
                    .cloned()
                    .ok_or_else(|| "self used outside impl in LLVM IR".to_string())?;
                let r = self.next_tmp();
                let _ = writeln!(self.out, "  {r} = load {ty}, ptr {ptr}");
                if self.mut_vars.contains("self") {
                    if let Some(tname) = &self.current_impl_type {
                        let sty = format!("%struct.{tname}");
                        let deref = self.next_tmp();
                        let _ = writeln!(self.out, "  {deref} = load {sty}, ptr {r}");
                        return Ok((deref, sty));
                    }
                }
                Ok((r, ty))
            }
            Expr::Ident(n) => {
                let (ptr, ty) = self
                    .vars
                    .get(n)
                    .cloned()
                    .ok_or_else(|| format!("unknown identifier `{n}` in LLVM IR"))?;
                let r = self.next_tmp();
                let _ = writeln!(self.out, "  {r} = load {ty}, ptr {ptr}");
                if self.mut_vars.contains(n) && ty == "ptr" {
                    // mut primitive/struct param passed as ptr
                    return Ok((r, ty));
                }
                Ok((r, ty))
            }
            Expr::Index { obj, index } => {
                let elem_ty = self
                    .infer_slice_elem_expr(obj)
                    .unwrap_or_else(|| "i32".to_string());
                let (sr, _) = self.emit_expr(obj)?;
                let sptr = self.next_tmp();
                let _ = writeln!(self.out, "  {sptr} = extractvalue {{ ptr, i64 }} {sr}, 0");
                let (ir, it) = self.emit_expr(index)?;
                let i64_reg = self.coerce(&ir, &it, "i64");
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
                let (r, from) = self.emit_expr(inner)?;
                let to = self.llvm_ty(ty);
                Ok((self.coerce(&r, &from, &to), to))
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
                let (or, ot) = self.emit_expr(obj)?;
                if let Some(sname) = ot.strip_prefix("%struct.") {
                    if let Some(fdefs) = self.structs.get(sname).cloned() {
                        if let Some((idx, (_, fty))) =
                            fdefs.iter().enumerate().find(|(_, (n, _))| n == name)
                        {
                            let res = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {res} = extractvalue {ot} {or}, {idx}"
                            );
                            return Ok((res, fty.clone()));
                        }
                    }
                }
                Err(format!("unsupported field `{name}` on `{ot}` in LLVM IR"))
            }
            Expr::Unary { op, expr: inner } => {
                let (r, ty) = self.emit_expr(inner)?;
                let res = self.next_tmp();
                if op == "-" {
                    let _ = writeln!(self.out, "  {res} = sub {ty} 0, {r}");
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
                let (lr, lt) = self.emit_expr(left)?;
                let (rr, rt) = self.emit_expr(right)?;
                let is_float = lt == "double" || rt == "double" || lt == "float" || rt == "float";
                let is_unsigned = self.expr_is_unsigned(left) || self.expr_is_unsigned(right);
                let common = if is_float {
                    if lt == "double" || rt == "double" {
                        "double"
                    } else {
                        "float"
                    }
                } else if lt == "i64" || rt == "i64" {
                    "i64"
                } else {
                    &lt
                };
                let l = self.coerce(&lr, &lt, common);
                let r = self.coerce(&rr, &rt, common);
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
                    "+" => {
                        let _ = writeln!(self.out, "  {res} = add {common} {l}, {r}");
                        Ok((res, common.to_string()))
                    }
                    "-" => {
                        let _ = writeln!(self.out, "  {res} = sub {common} {l}, {r}");
                        Ok((res, common.to_string()))
                    }
                    "*" => {
                        let _ = writeln!(self.out, "  {res} = mul {common} {l}, {r}");
                        Ok((res, common.to_string()))
                    }
                    "/" => {
                        let op_name = if is_unsigned { "udiv" } else { "sdiv" };
                        let _ = writeln!(self.out, "  {res} = {op_name} {common} {l}, {r}");
                        Ok((res, common.to_string()))
                    }
                    "%" => {
                        let op_name = if is_unsigned { "urem" } else { "srem" };
                        let _ = writeln!(self.out, "  {res} = {op_name} {common} {l}, {r}");
                        Ok((res, common.to_string()))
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
            Expr::Call {
                callee,
                type_args,
                args,
            } => {
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if name == "len" && args.is_empty() && self.infer_slice_elem_expr(obj).is_some() {
                        let (sr, _) = self.emit_expr(obj)?;
                        let len = self.next_tmp();
                        let _ = writeln!(self.out, "  {len} = extractvalue {{ ptr, i64 }} {sr}, 1");
                        return Ok((len, "i64".to_string()));
                    }
                    if let Expr::Ident(m) = obj.as_ref() {
                        if name == "alloc" && self.regions.contains_key(m) {
                            let (buf_reg, off_ptr) = self.regions.get(m).cloned().unwrap();
                            let elem_ty = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.llvm_ty(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "i8".to_string());
                            let elem_sz = Self::llvm_sizeof(&elem_ty);
                            let (cnt_r, cnt_t) = if let Some(a) = args.first() {
                                self.emit_expr(&a.value)?
                            } else {
                                ("1".to_string(), "i64".to_string())
                            };
                            let cnt_i64 = self.coerce(&cnt_r, &cnt_t, "i64");
                            let bytes = self.next_tmp();
                            let _ = writeln!(self.out, "  {bytes} = mul i64 {cnt_i64}, {elem_sz}");
                            let cur_off = self.next_tmp();
                            let _ = writeln!(self.out, "  {cur_off} = load i64, ptr {off_ptr}");
                            let next_off = self.next_tmp();
                            let _ = writeln!(self.out, "  {next_off} = add i64 {cur_off}, {bytes}");
                            let _ = writeln!(self.out, "  store i64 {next_off}, ptr {off_ptr}");
                            let slice_ptr = self.next_tmp();
                            let _ = writeln!(
                                self.out,
                                "  {slice_ptr} = getelementptr inbounds i8, ptr {buf_reg}, i64 {cur_off}"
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
                        if self.structs.contains_key(m) {
                            if let Some(minfo) = self.impl_methods.get(&(m.clone(), name.clone())).cloned() {
                                let mut cargs = Vec::new();
                                for a in args {
                                    let (ar, at) = self.emit_expr(&a.value)?;
                                    cargs.push(format!("{at} {ar}"));
                                }
                                if minfo.ret_ty == "void" {
                                    let _ = writeln!(self.out, "  call void @{}({})", minfo.ir_name, cargs.join(", "));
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
                        if m == "io" && (name == "println" || name == "print") {
                            let nl = if name == "println" { "\n" } else { "" };
                            if let Some(a) = args.first() {
                                let (ar, at) = self.emit_expr(&a.value)?;
                                let (fmt_str, arg_ty, arg_val) = if at == "ptr" {
                                    (format!("%s{nl}"), "ptr".to_string(), ar)
                                } else if at == "double" || at == "float" {
                                    let ext = if at == "float" {
                                        let tmp = self.next_tmp();
                                        let _ = writeln!(self.out, "  {tmp} = fpext float {ar} to double");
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
                                let (gfmt, _) = self.add_global_str(&fmt_str);
                                let res = self.next_tmp();
                                let _ = writeln!(
                                    self.out,
                                    "  {res} = call i32 (ptr, ...) @printf(ptr {gfmt}, {arg_ty} {arg_val})"
                                );
                                return Ok((res, "i32".to_string()));
                            }
                        }
                    }
                    // Instance method call: obj.method(args...)
                    let (or, ot) = self.emit_expr(obj)?;
                    if let Some(sname) = ot.strip_prefix("%struct.") {
                        if let Some(minfo) = self.impl_methods.get(&(sname.to_string(), name.clone())).cloned() {
                            if minfo.has_self {
                                let mut cargs = Vec::new();
                                if minfo.mut_self {
                                    if let Expr::Ident(vname) = obj.as_ref() {
                                        if let Some((ptr, _)) = self.vars.get(vname) {
                                            cargs.push(format!("ptr {ptr}"));
                                        }
                                    }
                                } else {
                                    cargs.push(format!("{ot} {or}"));
                                }
                                for a in args {
                                    let (ar, at) = self.emit_expr(&a.value)?;
                                    cargs.push(format!("{at} {ar}"));
                                }
                                if minfo.ret_ty == "void" {
                                    let _ = writeln!(self.out, "  call void @{}({})", minfo.ir_name, cargs.join(", "));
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
                }
                if let Expr::Ident(fname) = callee.as_ref() {
                    let ret = self
                        .fn_sigs
                        .get(fname)
                        .cloned()
                        .unwrap_or_else(|| "i64".to_string());
                    let mut cargs = Vec::new();
                    for a in args {
                        let (ar, at) = self.emit_expr(&a.value)?;
                        cargs.push(format!("{at} {ar}"));
                    }
                    if ret == "void" {
                        let _ = writeln!(self.out, "  call void @{fname}({})", cargs.join(", "));
                        return Ok(("0".to_string(), "void".to_string()));
                    } else {
                        let res = self.next_tmp();
                        let _ = writeln!(
                            self.out,
                            "  {res} = call {ret} @{fname}({})",
                            cargs.join(", ")
                        );
                        return Ok((res, ret));
                    }
                }
                Err("unsupported call in Stage 2 LLVM IR emitter".into())
            }
            _ => Err("unsupported expression in Stage 2 LLVM IR emitter".into()),
        }
    }
}
