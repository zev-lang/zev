mod builtins_check;
mod checker;
mod expr;

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::diag::{Diagnostic, Span};

pub type CStructLayout = (Vec<(String, Type, usize)>, usize, usize);

#[derive(Debug, Clone)]
pub struct StructLayout {
    #[allow(dead_code)]
    pub name: String,
    pub fields: Vec<(String, Type, usize)>, // (name, ty, byte_offset)
    pub field_vis: HashMap<String, bool>,
    pub size: usize,
    #[allow(dead_code)]
    pub repr: StructRepr,
    /// Exact C ABI layout `(field_offsets, total_size, align)` when `repr` is `C` or `Packed`.
    #[allow(dead_code)]
    pub c_layout: Option<CStructLayout>,
    pub is_pub: bool,
    pub file: Option<String>,
}

impl StructLayout {
    /// Emit a C11 struct declaration for `@repr(C)` / `@repr(packed)` structs.
    #[allow(dead_code)]
    pub fn emit_c_decl(&self) -> Option<String> {
        let (c_fields, _, _) = self.c_layout.as_ref()?;
        let mut out = String::new();
        if self.repr == StructRepr::Packed {
            out.push_str(&format!(
                "typedef struct __attribute__((packed)) {} {{\n",
                self.name
            ));
        } else {
            out.push_str(&format!("typedef struct {} {{\n", self.name));
        }
        for (fname, fty, _) in c_fields {
            let cty = match fty {
                Type::Struct(s) => s.as_str(),
                other => other.c_scalar_type_name()?,
            };
            out.push_str(&format!("    {} {};\n", cty, fname));
        }
        out.push_str(&format!("}} {};\n", self.name));
        Some(out)
    }
    pub fn field(&self, name: &str) -> Option<(&Type, usize)> {
        self.fields
            .iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, ty, off)| (ty, *off))
    }

    pub fn is_field_pub(&self, name: &str) -> bool {
        self.field_vis.get(name).copied().unwrap_or(false)
    }
}

#[derive(Debug, Clone)]
pub struct EnumLayout {
    #[allow(dead_code)]
    pub name: String,
    /// (variant_name, tag_id, optional payload type)
    pub variants: Vec<(String, i64, Option<Type>)>,
    pub is_pub: bool,
    pub file: Option<String>,
}

impl EnumLayout {
    pub fn variant(&self, name: &str) -> Option<(i64, Option<&Type>)> {
        self.variants
            .iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, tag, p)| (*tag, p.as_ref()))
    }
}

#[derive(Debug, Clone)]
pub struct SemaResult {
    pub structs: HashMap<String, StructLayout>,
    pub enums: HashMap<String, EnumLayout>,
}

#[derive(Debug, Clone)]
pub(super) struct FuncSig {
    pub(super) params: Vec<Type>,
    pub(super) ret_ty: Type,
    pub(super) is_pub: bool,
    pub(super) file: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct VarInfo {
    pub(super) ty: Type,
    pub(super) mutable: bool,
    pub(super) region_depth: Option<usize>,
    pub(super) decl_region_depth: usize,
    pub(super) decl_span: Option<Span>,
    pub(super) is_let: bool,
    /// When this binding holds a `Slice[T]` view derived from a `Vec` local,
    /// records the source `Vec` variable name so mutation/rebinding is rejected.
    pub(super) slice_source: Option<String>,
}

use checker::Checker;

/// Collect non-fatal warnings (`W0001` unused local variable, `W0002` unreachable code).
pub fn collect_warnings(program: &Program) -> Vec<Diagnostic> {
    let mut warnings = Vec::new();
    for f in &program.functions {
        let mut declared: Vec<(String, Span)> = Vec::new();
        let mut used: HashSet<String> = HashSet::new();
        warn_walk_block(&f.body, &mut declared, &mut used, &mut warnings);
        for (name, span) in declared {
            if !name.starts_with('_') && !used.contains(&name) {
                warnings.push(
                    Diagnostic::warning("W0001", format!("unused variable '{}'", name), span)
                        .with_help(format!("prefix with '_' (`_{}`) if intentional", name)),
                );
            }
        }
    }
    warnings
}

fn warn_walk_expr(expr: &Expr, used: &mut HashSet<String>) {
    match &expr.kind {
        ExprKind::Ident(name) | ExprKind::Borrow { name, .. } => {
            used.insert(name.clone());
        }
        ExprKind::Unary { expr: inner, .. }
        | ExprKind::Try(inner)
        | ExprKind::Cast { expr: inner, .. } => {
            warn_walk_expr(inner, used);
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            warn_walk_expr(lhs, used);
            warn_walk_expr(rhs, used);
        }
        ExprKind::If {
            cond,
            then_expr,
            else_expr,
        } => {
            warn_walk_expr(cond, used);
            warn_walk_expr(then_expr, used);
            warn_walk_expr(else_expr, used);
        }
        ExprKind::Closure { .. } => {}
        ExprKind::Call { args, .. } => {
            for a in args {
                warn_walk_expr(a, used);
            }
        }
        ExprKind::StrInterp(parts) => {
            for p in parts {
                if let StrPart::Expr(e) = p {
                    warn_walk_expr(e, used);
                }
            }
        }
        ExprKind::Field { base, .. } => warn_walk_expr(base, used),
        ExprKind::StructInit { fields, .. } => {
            for (_, v) in fields {
                warn_walk_expr(v, used);
            }
        }
        ExprKind::VariantInit {
            payload: Some(p), ..
        } => warn_walk_expr(p, used),
        _ => {}
    }
}

fn warn_walk_block(
    block: &Block,
    declared: &mut Vec<(String, Span)>,
    used: &mut HashSet<String>,
    warnings: &mut Vec<Diagnostic>,
) {
    let mut terminated = false;
    for stmt in &block.stmts {
        if terminated {
            let sp = match stmt {
                Stmt::Let { span, .. }
                | Stmt::Assign { span, .. }
                | Stmt::If { span, .. }
                | Stmt::While { span, .. }
                | Stmt::ForRange { span, .. }
                | Stmt::Match { span, .. }
                | Stmt::Region { span, .. }
                | Stmt::Unsafe { span, .. }
                | Stmt::Defer { span, .. }
                | Stmt::Return { span, .. }
                | Stmt::Break { span }
                | Stmt::Continue { span }
                | Stmt::Expr { span, .. } => *span,
            };
            warnings.push(Diagnostic::warning("W0002", "unreachable statement", sp));
            continue;
        }
        match stmt {
            Stmt::Let {
                name, init, span, ..
            } => {
                warn_walk_expr(init, used);
                declared.push((name.clone(), *span));
            }
            Stmt::Assign { target, value, .. } => {
                if let AssignTarget::Var(name) = target {
                    used.insert(name.clone());
                } else if let AssignTarget::Field { base, .. } = target {
                    used.insert(base.clone());
                }
                warn_walk_expr(value, used);
            }
            Stmt::If {
                cond,
                then_bb,
                else_bb,
                ..
            } => {
                warn_walk_expr(cond, used);
                warn_walk_block(then_bb, declared, used, warnings);
                if let Some(eb) = else_bb {
                    warn_walk_block(eb, declared, used, warnings);
                }
            }
            Stmt::While { cond, body, .. } => {
                warn_walk_expr(cond, used);
                warn_walk_block(body, declared, used, warnings);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                warn_walk_expr(start, used);
                warn_walk_expr(end, used);
                warn_walk_block(body, declared, used, warnings);
            }
            Stmt::Match { expr, arms, .. } => {
                warn_walk_expr(expr, used);
                for arm in arms {
                    warn_walk_block(&arm.body, declared, used, warnings);
                }
            }
            Stmt::Region { body, .. } | Stmt::Unsafe { body, .. } | Stmt::Defer { body, .. } => {
                warn_walk_block(body, declared, used, warnings)
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    warn_walk_expr(v, used);
                }
                terminated = true;
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {
                terminated = true;
            }
            Stmt::Expr { expr, .. } => warn_walk_expr(expr, used),
        }
    }
}

pub fn check(program: &Program) -> Result<SemaResult, Vec<Diagnostic>> {
    check_with_main(program, true, None)
}

pub fn check_lib(program: &Program) -> Result<SemaResult, Vec<Diagnostic>> {
    check_with_main(program, false, None)
}

pub(crate) fn check_incremental(
    program: &Program,
    require_main: bool,
    only_funcs: &HashSet<String>,
) -> Result<SemaResult, Vec<Diagnostic>> {
    check_with_main(program, require_main, Some(only_funcs))
}

fn check_with_main(
    program: &Program,
    require_main: bool,
    only_funcs: Option<&HashSet<String>>,
) -> Result<SemaResult, Vec<Diagnostic>> {
    let mut checker = Checker {
        structs: HashMap::new(),
        enums: HashMap::new(),
        funcs: HashMap::new(),
        scopes: Vec::new(),
        regions: Vec::new(),
        current_ret: Type::Unit,
        current_file: None,
        loop_depth: 0,
        unsafe_depth: 0,
        defer_depth: 0,
        diags: Vec::new(),
    };

    // 0. Register user-defined enum declarations (tagged union { tag, payload } = 16 bytes)
    for e in &program.enums {
        if checker.enums.contains_key(&e.name) {
            checker.diags.push(Diagnostic::new(
                "Z1001",
                format!("duplicate enum '{}'", e.name),
                e.span,
            ));
            continue;
        }
        let mut variants = Vec::new();
        let mut seen = HashSet::new();
        for (idx, v) in e.variants.iter().enumerate() {
            if !seen.insert(&v.name) {
                checker.diags.push(Diagnostic::new(
                    "Z1001",
                    format!("duplicate variant '{}' in enum '{}'", v.name, e.name),
                    v.span,
                ));
                continue;
            }
            variants.push((v.name.clone(), idx as i64, v.payload.clone()));
        }
        checker.enums.insert(
            e.name.clone(),
            EnumLayout {
                name: e.name.clone(),
                variants,
                is_pub: e.is_pub,
                file: e.file.clone(),
            },
        );
    }

    // Built-in direct syscall stdout/stderr writers & OS primitives (zero libc!)
    for b in crate::builtins::ALL {
        if let (Some(params), Some(ret)) = (b.params, b.ret) {
            checker.funcs.insert(
                b.name.to_string(),
                FuncSig {
                    params: params.iter().map(|p| p.to_ast_type()).collect(),
                    ret_ty: ret.to_ast_type(),
                    is_pub: true,
                    file: None,
                },
            );
        }
    }

    // 1. Register raw struct declarations & reject duplicate names / borrow fields.
    let mut struct_decls: HashMap<String, &StructDecl> = HashMap::new();
    for s in &program.structs {
        if struct_decls.contains_key(&s.name) {
            checker.diags.push(Diagnostic::new(
                "Z1001",
                format!("duplicate struct '{}'", s.name),
                s.span,
            ));
            continue;
        }
        let mut seen = HashSet::new();
        for f in &s.fields {
            if !seen.insert(&f.name) {
                checker.diags.push(Diagnostic::new(
                    "Z1001",
                    format!("duplicate field '{}' in struct '{}'", f.name, s.name),
                    f.span,
                ));
                continue;
            }
            if f.ty.is_borrow() {
                checker.diags.push(
                    Diagnostic::new(
                        "Z2003",
                        format!(
                            "cannot store borrowed type '{}' in struct field '{}.{}'",
                            f.ty.name(),
                            s.name,
                            f.name
                        ),
                        f.span,
                    )
                    .with_help("references are second-class in Zev; store an owned value instead"),
                );
            }
        }
        struct_decls.insert(s.name.clone(), s);
    }

    // 2. Compute deterministic layouts recursively (supports nested structs, rejects cycles).
    fn compute_layout(
        name: &str,
        struct_decls: &HashMap<String, &StructDecl>,
        enums: &HashMap<String, EnumLayout>,
        visiting: &mut HashSet<String>,
        layouts: &mut HashMap<String, StructLayout>,
        diags: &mut Vec<Diagnostic>,
    ) -> usize {
        if let Some(existing) = layouts.get(name) {
            return existing.size;
        }
        let Some(decl) = struct_decls.get(name).copied() else {
            return 8;
        };
        if !visiting.insert(name.to_string()) {
            diags.push(
                Diagnostic::new(
                    "Z1009",
                    format!("recursive struct '{}' has infinite size", name),
                    decl.span,
                )
                .with_help(
                    "use a region-allocated handle instead of embedding a struct inside itself",
                ),
            );
            return 8;
        }
        let mut fields = Vec::new();
        let mut field_vis = HashMap::new();
        let mut offset = 0usize;
        let mut seen = HashSet::new();
        for f in &decl.fields {
            if !seen.insert(&f.name) || f.ty.is_borrow() {
                continue;
            }
            field_vis.insert(f.name.clone(), f.is_pub);
            let norm_ty = match &f.ty {
                Type::Struct(n) if enums.contains_key(n) => Type::Enum(n.clone()),
                other => other.clone(),
            };
            let fsize = match &norm_ty {
                Type::I64
                | Type::Isize
                | Type::I32
                | Type::I16
                | Type::I8
                | Type::U64
                | Type::Usize
                | Type::U32
                | Type::U16
                | Type::U8
                | Type::F64
                | Type::F32
                | Type::Bool
                | Type::Fn(_, _) => 8,
                Type::Str
                | Type::Slice(_)
                | Type::Option(_)
                | Type::Result(_, _)
                | Type::Enum(_) => 16,
                Type::Vec(_) | Type::StrBuf => 24,
                Type::Unit => 0,
                Type::Struct(sub) => {
                    if !struct_decls.contains_key(sub) {
                        diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown struct type '{}'", sub),
                            f.span,
                        ));
                        8
                    } else {
                        compute_layout(sub, struct_decls, enums, visiting, layouts, diags)
                    }
                }
                Type::TypeParam(_) => 8,
                Type::Ref(_) | Type::Mut(_) => unreachable!(),
            };
            fields.push((f.name.clone(), norm_ty, offset));
            offset += fsize;
        }
        visiting.remove(name);
        let c_layout = if matches!(decl.repr, StructRepr::C | StructRepr::Packed) {
            let packed = decl.repr == StructRepr::Packed;
            let mut c_fields = Vec::with_capacity(fields.len());
            let mut c_off = 0usize;
            let mut c_align = 1usize;
            let mut valid = true;
            for (fname, fty, _) in &fields {
                let (fsz, fal) = if let Some(sa) = fty.c_scalar_size_align() {
                    sa
                } else if let Type::Struct(sub) = fty
                    && let Some(sub_l) = layouts.get(sub)
                    && let Some((_, ss, sa)) = sub_l.c_layout
                {
                    (ss, sa)
                } else {
                    let fspan = decl
                        .fields
                        .iter()
                        .find(|df| &df.name == fname)
                        .map(|df| df.span)
                        .unwrap_or(decl.span);
                    diags.push(Diagnostic::new(
                        "Z1005",
                        format!(
                            "field '{}' of @repr({}) struct '{}' has non-C-ABI type '{}'",
                            fname,
                            if packed { "packed" } else { "C" },
                            decl.name,
                            fty.name()
                        ),
                        fspan,
                    ));
                    valid = false;
                    continue;
                };
                let align = if packed { 1 } else { fal };
                c_align = c_align.max(align);
                let rem = c_off % align;
                if rem != 0 {
                    c_off += align - rem;
                }
                c_fields.push((fname.clone(), fty.clone(), c_off));
                c_off += fsz;
            }
            if valid {
                let rem = c_off % c_align;
                if rem != 0 {
                    c_off += c_align - rem;
                }
                Some((c_fields, c_off, c_align))
            } else {
                None
            }
        } else {
            None
        };
        let (final_fields, final_size) = if let Some((ref c_fields, c_size, _)) = c_layout {
            (c_fields.clone(), c_size.max(1))
        } else {
            (fields, offset.max(8))
        };
        layouts.insert(
            name.to_string(),
            StructLayout {
                name: name.to_string(),
                fields: final_fields,
                field_vis,
                size: final_size,
                repr: decl.repr,
                c_layout,
                is_pub: decl.is_pub,
                file: decl.file.clone(),
            },
        );
        final_size
    }

    let mut visiting = HashSet::new();
    for s in &program.structs {
        compute_layout(
            &s.name,
            &struct_decls,
            &checker.enums,
            &mut visiting,
            &mut checker.structs,
            &mut checker.diags,
        );
    }

    // 3. Register function signatures and reject returning borrows
    // Register extern C function declarations (scalar/pointer params & returns in v0.1).
    for ef in &program.externs {
        if checker.funcs.contains_key(&ef.name) {
            checker.diags.push(Diagnostic::new(
                "Z1001",
                format!("duplicate function '{}'", ef.name),
                ef.span,
            ));
            continue;
        }
        checker.funcs.insert(
            ef.name.clone(),
            FuncSig {
                params: ef.params.iter().map(|p| p.ty.clone()).collect(),
                ret_ty: ef.ret_ty.clone(),
                is_pub: ef.is_pub,
                file: ef.file.clone(),
            },
        );
    }

    for f in &program.functions {
        if checker.funcs.contains_key(&f.name) {
            checker.diags.push(Diagnostic::new(
                "Z1001",
                format!("duplicate function '{}'", f.name),
                f.span,
            ));
            continue;
        }
        if f.ret_ty.is_borrow() {
            checker.diags.push(
                Diagnostic::new(
                    "Z2002",
                    format!(
                        "function '{}' cannot return borrowed type '{}'",
                        f.name,
                        f.ret_ty.name()
                    ),
                    f.span,
                )
                .with_help(
                    "references cannot escape functions in Zev; return an owned value instead",
                ),
            );
        }
        checker.funcs.insert(
            f.name.clone(),
            FuncSig {
                params: f.params.iter().map(|p| checker.norm_ty(&p.ty)).collect(),
                ret_ty: checker.norm_ty(&f.ret_ty),
                is_pub: f.is_pub,
                file: f.file.clone(),
            },
        );
    }

    // Validate declared traits (no duplicates) and static `impl Trait for Type` blocks.
    let mut trait_map: HashMap<&str, &TraitDecl> = HashMap::new();
    for t in &program.traits {
        if trait_map.contains_key(t.name.as_str()) {
            checker.diags.push(Diagnostic::new(
                "Z1001",
                format!("duplicate trait '{}'", t.name),
                t.span,
            ));
        } else {
            trait_map.insert(t.name.as_str(), t);
        }
    }
    for ti in &program.trait_impls {
        let Some(tr) = trait_map.get(ti.trait_name.as_str()) else {
            checker.diags.push(Diagnostic::new(
                "Z1004",
                format!("unknown trait '{}'", ti.trait_name),
                ti.span,
            ));
            continue;
        };
        let self_ty = match ti.type_name.as_str() {
            "i64" => Type::I64,
            "isize" => Type::Isize,
            "i32" => Type::I32,
            "i16" => Type::I16,
            "i8" => Type::I8,
            "u64" => Type::U64,
            "usize" => Type::Usize,
            "u32" => Type::U32,
            "u16" => Type::U16,
            "u8" => Type::U8,
            "f64" => Type::F64,
            "f32" => Type::F32,
            "bool" => Type::Bool,
            "str" => Type::Str,
            other => {
                if checker.enums.contains_key(other) {
                    Type::Enum(other.to_string())
                } else {
                    Type::Struct(other.to_string())
                }
            }
        };
        let subst_self = |ty: &Type, self_ty: &Type| -> Type {
            fn go(t: &Type, s: &Type) -> Type {
                match t {
                    Type::Struct(n) if n == "Self" => s.clone(),
                    Type::Ref(inner) => Type::Ref(Box::new(go(inner, s))),
                    Type::Mut(inner) => Type::Mut(Box::new(go(inner, s))),
                    Type::Vec(inner) => Type::Vec(Box::new(go(inner, s))),
                    Type::Slice(inner) => Type::Slice(Box::new(go(inner, s))),
                    Type::Option(inner) => Type::Option(Box::new(go(inner, s))),
                    Type::Result(ok, err) => {
                        Type::Result(Box::new(go(ok, s)), Box::new(go(err, s)))
                    }
                    Type::Fn(ps, r) => {
                        Type::Fn(ps.iter().map(|p| go(p, s)).collect(), Box::new(go(r, s)))
                    }
                    other => other.clone(),
                }
            }
            go(ty, self_ty)
        };
        for m in &tr.methods {
            let mangled = format!("{}__{}", ti.type_name, m.name);
            if tr.is_pub
                && let Some(sig) = checker.funcs.get_mut(&mangled)
            {
                sig.is_pub = true;
            }
            match checker.funcs.get(&mangled) {
                None => checker.diags.push(
                    Diagnostic::new(
                        "Z1005",
                        format!(
                            "missing method '{}' in impl '{}' for '{}'",
                            m.name, ti.trait_name, ti.type_name
                        ),
                        ti.span,
                    )
                    .with_help(format!(
                        "add `fn {}(...)` inside `impl {} for {}`",
                        m.name, ti.trait_name, ti.type_name
                    )),
                ),
                Some(sig) if sig.params.len() != m.params.len() => {
                    checker.diags.push(Diagnostic::new(
                        "Z1006",
                        format!(
                            "method '{}' in impl '{}' for '{}' expects {} parameter(s), found {}",
                            m.name,
                            ti.trait_name,
                            ti.type_name,
                            m.params.len(),
                            sig.params.len()
                        ),
                        ti.span,
                    ))
                }
                Some(sig) => {
                    for (idx, expected_raw) in m.params.iter().enumerate() {
                        let expected = subst_self(expected_raw, &self_ty);
                        let actual = &sig.params[idx];
                        if expected != *actual {
                            checker.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "method '{}' in impl '{}' for '{}' parameter {} expects '{}', found '{}'",
                                    m.name,
                                    ti.trait_name,
                                    ti.type_name,
                                    idx + 1,
                                    expected.name(),
                                    actual.name()
                                ),
                                ti.span,
                            ));
                        }
                    }
                    let expected_ret = subst_self(&m.ret_ty, &self_ty);
                    if expected_ret != sig.ret_ty {
                        checker.diags.push(Diagnostic::new(
                            "Z1005",
                            format!(
                                "method '{}' in impl '{}' for '{}' return type expects '{}', found '{}'",
                                m.name,
                                ti.trait_name,
                                ti.type_name,
                                expected_ret.name(),
                                sig.ret_ty.name()
                            ),
                            ti.span,
                        ));
                    }
                }
            }
        }
    }

    match checker.funcs.get("main") {
        None => {
            if require_main {
                checker.diags.push(Diagnostic::new(
                    "Z1002",
                    "missing 'fn main() -> i64' entry point",
                    Span::new(0, 0),
                ));
            }
        }
        Some(sig) => {
            let valid_ret = sig.ret_ty == Type::I64
                || matches!(
                    &sig.ret_ty,
                    Type::Result(ok, err) if **ok == Type::I64 && **err == Type::I64
                );
            if !sig.params.is_empty() || !valid_ret {
                checker.diags.push(
                    Diagnostic::new(
                        "Z1002",
                        "'main' must have signature 'fn main() -> i64' or 'fn main() -> Result[i64, i64]'",
                        Span::new(0, 0),
                    )
                    .with_help("change signature to `fn main() -> i64` or `fn main() -> Result[i64, i64]`"),
                );
            }
        }
    }

    for c in &program.consts {
        checker.current_file = c.file.clone();
        checker.push_scope();
        let expected = checker.norm_ty(&c.ty);
        if let Some(actual) = checker.check_expr(&c.value)
            && !expr::types_match(&expected, &actual)
        {
            checker.diags.push(Diagnostic::new(
                "Z1005",
                format!(
                    "const '{}' expects '{}', found '{}'",
                    c.name,
                    expected.name(),
                    actual.name()
                ),
                c.value.span,
            ));
        }
        checker.pop_scope();
    }

    for f in &program.functions {
        if let Some(filter) = only_funcs
            && !filter.contains(&f.name)
        {
            continue;
        }
        let prev = checker.diags.len();
        checker.check_func(f);
        if let Some(ref file) = f.file {
            for d in &mut checker.diags[prev..] {
                if d.file.is_none() {
                    d.file = Some(file.clone());
                }
            }
        }
    }

    if checker.diags.is_empty() {
        Ok(SemaResult {
            structs: checker.structs,
            enums: checker.enums,
        })
    } else {
        Err(checker.diags)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_src(src: &str) -> Result<SemaResult, Vec<Diagnostic>> {
        let tokens = crate::lexer::lex(src)?;
        let ast = crate::parser::parse(tokens)?;
        check(&ast)
    }

    #[test]
    fn repr_c_and_packed_layouts_and_c_decl() {
        let src = r#"
@repr(C)
struct Packet {
    a: u8,
    b: u32,
    c: u8,
}
@repr(packed)
struct PackedPacket {
    a: u8,
    b: u32,
    c: u8,
}
fn main() -> i64 { return 0 }
"#;
        let res = check_src(src).expect("should check");
        let pkt = &res.structs["Packet"];
        let (fields, sz, al) = pkt.c_layout.as_ref().unwrap();
        assert_eq!((*sz, *al), (12, 4));
        assert_eq!(fields[0].2, 0);
        assert_eq!(fields[1].2, 4);
        assert_eq!(fields[2].2, 8);
        let hdr = pkt.emit_c_decl().unwrap();
        assert!(hdr.contains("uint8_t a;"));
        assert!(hdr.contains("uint32_t b;"));

        let pp = &res.structs["PackedPacket"];
        let (pfields, psz, pal) = pp.c_layout.as_ref().unwrap();
        assert_eq!((*psz, *pal), (6, 1));
        assert_eq!(pfields[0].2, 0);
        assert_eq!(pfields[1].2, 1);
        assert_eq!(pfields[2].2, 5);
        assert!(
            pp.emit_c_decl()
                .unwrap()
                .contains("__attribute__((packed))")
        );
    }

    #[test]
    fn repr_c_rejects_non_c_abi_field() {
        let src = r#"
@repr(C)
struct Bad {
    name: str,
}
fn main() -> i64 { return 0 }
"#;
        let diags = check_src(src).unwrap_err();
        assert!(diags.iter().any(|d| d.code == "Z1005"));
    }
}
