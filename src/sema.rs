use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::diag::{Diagnostic, Span};

#[derive(Debug, Clone)]
pub struct StructLayout {
    pub name: String,
    pub fields: Vec<(String, Type, usize)>, // (name, ty, byte_offset)
    pub size: usize,
}

impl StructLayout {
    pub fn field(&self, name: &str) -> Option<(&Type, usize)> {
        self.fields
            .iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, ty, off)| (ty, *off))
    }
}

#[derive(Debug, Clone)]
pub struct EnumLayout {
    pub name: String,
    /// (variant_name, tag_id, optional payload type)
    pub variants: Vec<(String, i64, Option<Type>)>,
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
struct FuncSig {
    params: Vec<Type>,
    ret_ty: Type,
}

#[derive(Debug, Clone)]
struct VarInfo {
    ty: Type,
    mutable: bool,
    region_depth: Option<usize>,
    decl_region_depth: usize,
}

pub fn check(program: &Program) -> Result<SemaResult, Vec<Diagnostic>> {
    let mut checker = Checker {
        structs: HashMap::new(),
        enums: HashMap::new(),
        funcs: HashMap::new(),
        scopes: Vec::new(),
        regions: Vec::new(),
        current_ret: Type::Unit,
        loop_depth: 0,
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
            },
        );
    }

    // Built-in direct syscall stdout/stderr writers & OS primitives (zero libc!)
    checker.funcs.insert(
        "write_str".to_string(),
        FuncSig {
            params: vec![Type::Str],
            ret_ty: Type::I64,
        },
    );
    checker.funcs.insert(
        "eprint_str".to_string(),
        FuncSig {
            params: vec![Type::Str],
            ret_ty: Type::I64,
        },
    );
    checker.funcs.insert(
        "str_len".to_string(),
        FuncSig {
            params: vec![Type::Str],
            ret_ty: Type::I64,
        },
    );
    checker.funcs.insert(
        "str_eq".to_string(),
        FuncSig {
            params: vec![Type::Str, Type::Str],
            ret_ty: Type::Bool,
        },
    );
    checker.funcs.insert(
        "str_byte_at".to_string(),
        FuncSig {
            params: vec![Type::Str, Type::I64],
            ret_ty: Type::I64,
        },
    );
    checker.funcs.insert(
        "str_slice".to_string(),
        FuncSig {
            params: vec![Type::Str, Type::I64, Type::I64],
            ret_ty: Type::Str,
        },
    );
    checker.funcs.insert(
        "sbuf_push_str".to_string(),
        FuncSig {
            params: vec![Type::Mut(Box::new(Type::StrBuf)), Type::Str],
            ret_ty: Type::Unit,
        },
    );
    checker.funcs.insert(
        "sbuf_push_byte".to_string(),
        FuncSig {
            params: vec![Type::Mut(Box::new(Type::StrBuf)), Type::I64],
            ret_ty: Type::Unit,
        },
    );
    checker.funcs.insert(
        "sbuf_as_str".to_string(),
        FuncSig {
            params: vec![Type::Ref(Box::new(Type::StrBuf))],
            ret_ty: Type::Str,
        },
    );
    checker.funcs.insert(
        "argc".to_string(),
        FuncSig {
            params: Vec::new(),
            ret_ty: Type::I64,
        },
    );
    checker.funcs.insert(
        "arg_at".to_string(),
        FuncSig {
            params: vec![Type::I64],
            ret_ty: Type::Str,
        },
    );
    checker.funcs.insert(
        "print_i64".to_string(),
        FuncSig {
            params: vec![Type::I64],
            ret_ty: Type::I64,
        },
    );
    checker.funcs.insert(
        "exit".to_string(),
        FuncSig {
            params: vec![Type::I64],
            ret_ty: Type::Unit,
        },
    );
    let res_i64_i64 = Type::Result(Box::new(Type::I64), Box::new(Type::I64));
    checker.funcs.insert(
        "sys_open_read".to_string(),
        FuncSig {
            params: vec![Type::Str],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_open_write".to_string(),
        FuncSig {
            params: vec![Type::Str],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_write_fd".to_string(),
        FuncSig {
            params: vec![Type::I64, Type::Str],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_close".to_string(),
        FuncSig {
            params: vec![Type::I64],
            ret_ty: Type::I64,
        },
    );
    checker.funcs.insert(
        "sys_read_echo".to_string(),
        FuncSig {
            params: vec![Type::I64],
            ret_ty: res_i64_i64,
        },
    );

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
                .with_help("use a region-allocated handle instead of embedding a struct inside itself"),
            );
            return 8;
        }
        let mut fields = Vec::new();
        let mut offset = 0usize;
        let mut seen = HashSet::new();
        for f in &decl.fields {
            if !seen.insert(&f.name) || f.ty.is_borrow() {
                continue;
            }
            let norm_ty = match &f.ty {
                Type::Struct(n) if enums.contains_key(n) => Type::Enum(n.clone()),
                other => other.clone(),
            };
            let fsize = match &norm_ty {
                Type::I64 | Type::I32 | Type::U64 | Type::U8 | Type::F64 | Type::Bool => 8,
                Type::Str | Type::Option(_) | Type::Result(_, _) | Type::Enum(_) => 16,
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
        let size = offset.max(8);
        layouts.insert(
            name.to_string(),
            StructLayout {
                name: name.to_string(),
                fields,
                size,
            },
        );
        size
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
                .with_help("references cannot escape functions in Zev; return an owned value instead"),
            );
        }
        checker.funcs.insert(
            f.name.clone(),
            FuncSig {
                params: f.params.iter().map(|p| checker.norm_ty(&p.ty)).collect(),
                ret_ty: checker.norm_ty(&f.ret_ty),
            },
        );
    }

    match checker.funcs.get("main") {
        None => checker.diags.push(Diagnostic::new(
            "Z1002",
            "missing 'fn main() -> i64' entry point",
            Span::new(0, 0),
        )),
        Some(sig) => {
            if !sig.params.is_empty() || sig.ret_ty != Type::I64 {
                checker.diags.push(
                    Diagnostic::new(
                        "Z1002",
                        "'main' must have signature 'fn main() -> i64'",
                        Span::new(0, 0),
                    )
                    .with_help("change signature to `fn main() -> i64`"),
                );
            }
        }
    }

    for f in &program.functions {
        checker.check_func(f);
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

struct Checker {
    structs: HashMap<String, StructLayout>,
    enums: HashMap<String, EnumLayout>,
    funcs: HashMap<String, FuncSig>,
    scopes: Vec<HashMap<String, VarInfo>>,
    regions: Vec<String>,
    current_ret: Type,
    loop_depth: usize,
    diags: Vec<Diagnostic>,
}

impl Checker {
    fn norm_ty(&self, ty: &Type) -> Type {
        match ty {
            Type::Struct(n) if self.enums.contains_key(n) => Type::Enum(n.clone()),
            Type::Ref(inner) => Type::Ref(Box::new(self.norm_ty(inner))),
            Type::Mut(inner) => Type::Mut(Box::new(self.norm_ty(inner))),
            other => other.clone(),
        }
    }
    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn lookup_var(&self, name: &str) -> Option<&VarInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(info) = scope.get(name) {
                return Some(info);
            }
        }
        None
    }

    fn lookup_region(&self, name: &str) -> Option<usize> {
        for (i, r) in self.regions.iter().enumerate().rev() {
            if r == name {
                return Some(i + 1);
            }
        }
        None
    }

    fn expr_region_origin(&self, expr: &Expr) -> Option<usize> {
        match &expr.kind {
            ExprKind::Ident(name) => self.lookup_var(name).and_then(|v| v.region_depth),
            ExprKind::Borrow { name, .. } => self.lookup_var(name).and_then(|v| v.region_depth),
            ExprKind::Call { callee, args, .. }
                if callee == "arena_new" || callee == "vec_new" || callee == "sbuf_new" => {
                if let Some(Expr {
                    kind: ExprKind::Ident(rname),
                    ..
                }) = args.first()
                {
                    self.lookup_region(rname)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn check_func(&mut self, f: &FuncDecl) {
        self.current_ret = self.norm_ty(&f.ret_ty);
        self.loop_depth = 0;
        self.regions.clear();
        self.push_scope();
        for p in &f.params {
            let pty = self.norm_ty(&p.ty);
            let mutable = matches!(pty, Type::Mut(_));
            if let Some(scope) = self.scopes.last_mut() {
                scope.insert(
                    p.name.clone(),
                    VarInfo {
                        ty: pty,
                        mutable,
                        region_depth: None,
                        decl_region_depth: 0,
                    },
                );
            }
        }
        for req in &f.requires {
            if let Some(rt) = self.check_expr(req) {
                if rt != Type::Bool {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!("'requires' contract must be 'bool', found '{}'", rt.name()),
                        req.span,
                    ));
                }
            }
        }
        if !f.ensures.is_empty() {
            self.push_scope();
            if f.ret_ty != Type::Unit {
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(
                        "result".to_string(),
                        VarInfo {
                            ty: f.ret_ty.clone(),
                            mutable: false,
                            region_depth: None,
                            decl_region_depth: 0,
                        },
                    );
                }
            }
            for ens in &f.ensures {
                if let Some(et) = self.check_expr(ens) {
                    if et != Type::Bool {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("'ensures' contract must be 'bool', found '{}'", et.name()),
                            ens.span,
                        ));
                    }
                }
            }
            self.pop_scope();
        }
        let always_returns = self.check_block(&f.body);
        self.pop_scope();

        if f.ret_ty != Type::Unit && !always_returns {
            self.diags.push(Diagnostic::new(
                "Z1008",
                format!(
                    "function '{}' does not return a value of type '{}' on all paths",
                    f.name,
                    f.ret_ty.name()
                ),
                f.span,
            ));
        }
    }

    fn check_block(&mut self, block: &Block) -> bool {
        self.push_scope();
        let mut always_returns = false;
        for stmt in &block.stmts {
            if self.check_stmt(stmt) {
                always_returns = true;
            }
        }
        self.pop_scope();
        always_returns
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Let {
                name,
                mutable,
                ty,
                init,
                span,
            } => {
                let init_ty = self.check_expr(init);
                let ty_norm = ty.as_ref().map(|t| self.norm_ty(t));
                let final_ty = match (&ty_norm, init_ty) {
                    (Some(annotated), Some(actual)) => {
                        if !types_match(annotated, &actual) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "type mismatch: expected '{}', found '{}'",
                                    annotated.name(),
                                    actual.name()
                                ),
                                *span,
                            ));
                        }
                        annotated.clone()
                    }
                    (Some(annotated), None) => annotated.clone(),
                    (None, Some(actual)) => {
                        if actual == Type::Unit {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("cannot bind unit value '()' to '{}'", name),
                                *span,
                            ));
                        }
                        actual
                    }
                    (None, None) => Type::I64,
                };
                if final_ty.is_borrow() {
                    self.diags.push(Diagnostic::new(
                        "Z2003",
                        "cannot bind a borrowed reference to a local variable in v0.1",
                        *span,
                    ));
                }
                let origin = self.expr_region_origin(init);
                let decl_depth = self.regions.len();
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(
                        name.clone(),
                        VarInfo {
                            ty: final_ty,
                            mutable: *mutable,
                            region_depth: origin,
                            decl_region_depth: decl_depth,
                        },
                    );
                }
                false
            }
            Stmt::Assign {
                target,
                value,
                span,
            } => {
                let val_ty = self.check_expr(value);
                match target {
                    AssignTarget::Var(name) => match self.lookup_var(name).cloned() {
                        None => self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown variable '{}'", name),
                            *span,
                        )),
                        Some(info) => {
                            if let Some(val_region) = self.expr_region_origin(value) {
                                if val_region > info.decl_region_depth {
                                    self.diags.push(
                                        Diagnostic::new(
                                            "Z2006",
                                            format!(
                                                "region-allocated value cannot escape into outer variable '{}'",
                                                name
                                            ),
                                            *span,
                                        )
                                        .with_help("keep the variable inside the same `region` block or copy scalar fields out"),
                                    );
                                }
                            }
                            if !info.mutable {
                                self.diags.push(
                                    Diagnostic::new(
                                        "Z2001",
                                        format!("cannot assign to immutable variable '{}'", name),
                                        *span,
                                    )
                                    .with_help(format!(
                                        "declare '{}' with `var` instead of `let`",
                                        name
                                    )),
                                );
                            }
                            if let Some(vt) = val_ty {
                                if !types_match(&info.ty, &vt) {
                                    self.diags.push(Diagnostic::new(
                                        "Z1005",
                                        format!(
                                            "cannot assign '{}' to variable '{}' of type '{}'",
                                            vt.name(),
                                            name,
                                            info.ty.name()
                                        ),
                                        *span,
                                    ));
                                }
                            }
                        }
                    },
                    AssignTarget::Field { base, field } => match self.lookup_var(base).cloned() {
                        None => self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown variable '{}'", base),
                            *span,
                        )),
                        Some(info) => {
                            let (struct_name, can_mutate) = match &info.ty {
                                Type::Struct(s) => (Some(s.clone()), info.mutable),
                                Type::Mut(inner) => match inner.as_ref() {
                                    Type::Struct(s) => (Some(s.clone()), true),
                                    _ => (None, false),
                                },
                                Type::Ref(inner) => match inner.as_ref() {
                                    Type::Struct(s) => (Some(s.clone()), false),
                                    _ => (None, false),
                                },
                                _ => (None, false),
                            };
                            let Some(sname) = struct_name else {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!("cannot access field '{}' on type '{}'", field, info.ty.name()),
                                    *span,
                                ));
                                return false;
                            };
                            if !can_mutate {
                                self.diags.push(
                                    Diagnostic::new(
                                        "Z2005",
                                        format!("cannot mutate field '{}.{}' through immutable binding", base, field),
                                        *span,
                                    )
                                    .with_help(format!("use `var {}` or parameter type `mut {}`", base, sname)),
                                );
                            }
                            if let Some(layout) = self.structs.get(&sname) {
                                match layout.field(field) {
                                    None => self.diags.push(Diagnostic::new(
                                        "Z1003",
                                        format!("struct '{}' has no field '{}'", sname, field),
                                        *span,
                                    )),
                                    Some((fty, _)) => {
                                        if let Some(vt) = val_ty {
                                            if vt != *fty {
                                                self.diags.push(Diagnostic::new(
                                                    "Z1005",
                                                    format!(
                                                        "field '{}.{}' expects '{}', found '{}'",
                                                        sname,
                                                        field,
                                                        fty.name(),
                                                        vt.name()
                                                    ),
                                                    *span,
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                }
                false
            }
            Stmt::If {
                cond,
                then_bb,
                else_bb,
                ..
            } => {
                if let Some(ct) = self.check_expr(cond) {
                    if ct != Type::Bool {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("if condition must be 'bool', found '{}'", ct.name()),
                            cond.span,
                        ));
                    }
                }
                let then_ret = self.check_block(then_bb);
                let else_ret = match else_bb {
                    Some(b) => self.check_block(b),
                    None => false,
                };
                then_ret && else_ret
            }
            Stmt::While { cond, body, .. } => {
                if let Some(ct) = self.check_expr(cond) {
                    if ct != Type::Bool {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("while condition must be 'bool', found '{}'", ct.name()),
                            cond.span,
                        ));
                    }
                }
                self.loop_depth += 1;
                self.check_block(body);
                self.loop_depth -= 1;
                false
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
                ..
            } => {
                if let Some(st) = self.check_expr(start) {
                    if st != Type::I64 {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("for range start must be 'i64', found '{}'", st.name()),
                            start.span,
                        ));
                    }
                }
                if let Some(et) = self.check_expr(end) {
                    if et != Type::I64 {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("for range end must be 'i64', found '{}'", et.name()),
                            end.span,
                        ));
                    }
                }
                let decl_depth = self.regions.len();
                self.push_scope();
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(
                        var.clone(),
                        VarInfo {
                            ty: Type::I64,
                            mutable: false,
                            region_depth: None,
                            decl_region_depth: decl_depth,
                        },
                    );
                }
                self.loop_depth += 1;
                self.check_block(body);
                self.loop_depth -= 1;
                self.pop_scope();
                false
            }
            Stmt::Match { expr, arms, .. } => {
                let scrut_ty = self.check_expr(expr);
                let mut has_wildcard = false;
                let mut has_true = false;
                let mut has_false = false;
                let mut matched_variants: HashSet<String> = HashSet::new();
                let mut all_return = !arms.is_empty();
                for arm in arms {
                    let mut arm_binding: Option<(String, Type)> = None;
                    match (&arm.pattern, &scrut_ty) {
                        (Pattern::Wildcard, _) => has_wildcard = true,
                        (Pattern::Int(_), Some(Type::I64)) => {}
                        (Pattern::Bool(true), Some(Type::Bool)) => has_true = true,
                        (Pattern::Bool(false), Some(Type::Bool)) => has_false = true,
                        (
                            Pattern::Variant {
                                enum_name,
                                variant,
                                binding,
                            },
                            Some(Type::Enum(sc_enum)),
                        ) => {
                            let base_sc = sc_enum.split("__").next().unwrap_or(sc_enum);
                            if enum_name != sc_enum && enum_name != base_sc {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "pattern enum '{}' does not match scrutinee enum '{}'",
                                        enum_name, sc_enum
                                    ),
                                    arm.span,
                                ));
                            } else if let Some(layout) = self.enums.get(sc_enum).cloned() {
                                match layout.variant(variant) {
                                    None => self.diags.push(Diagnostic::new(
                                        "Z1003",
                                        format!("enum '{}' has no variant '{}'", enum_name, variant),
                                        arm.span,
                                    )),
                                    Some((_, payload_ty)) => {
                                        matched_variants.insert(variant.clone());
                                        match (binding, payload_ty) {
                                            (Some(b), Some(pt)) => {
                                                arm_binding = Some((b.clone(), pt.clone()));
                                            }
                                            (Some(_), None) => self.diags.push(Diagnostic::new(
                                                "Z1005",
                                                format!("variant '{}.{}' carries no payload", enum_name, variant),
                                                arm.span,
                                            )),
                                            (None, Some(_)) => self.diags.push(Diagnostic::new(
                                                "Z1005",
                                                format!("variant '{}.{}' requires a payload binding", enum_name, variant),
                                                arm.span,
                                            )),
                                            (None, None) => {}
                                        }
                                    }
                                }
                            }
                        }
                        (pat, Some(ty)) => {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("pattern {:?} does not match type '{}'", pat, ty.name()),
                                arm.span,
                            ));
                        }
                        _ => {}
                    }
                    self.push_scope();
                    if let Some((bname, bty)) = arm_binding {
                        let decl_depth = self.regions.len();
                        if let Some(scope) = self.scopes.last_mut() {
                            scope.insert(
                                bname,
                                VarInfo {
                                    ty: bty,
                                    mutable: false,
                                    region_depth: None,
                                    decl_region_depth: decl_depth,
                                },
                            );
                        }
                    }
                    let mut arm_ret = false;
                    for stmt in &arm.body.stmts {
                        if self.check_stmt(stmt) {
                            arm_ret = true;
                        }
                    }
                    self.pop_scope();
                    if !arm_ret {
                        all_return = false;
                    }
                }
                let enum_exhaustive = match &scrut_ty {
                    Some(Type::Enum(en)) => self
                        .enums
                        .get(en)
                        .map(|l| matched_variants.len() == l.variants.len())
                        .unwrap_or(false),
                    _ => false,
                };
                let exhaustive = has_wildcard
                    || (scrut_ty == Some(Type::Bool) && has_true && has_false)
                    || enum_exhaustive;
                exhaustive && all_return
            }
            Stmt::Region { name, body, .. } => {
                self.regions.push(name.clone());
                let returns = self.check_block(body);
                self.regions.pop();
                returns
            }
            Stmt::Return { value, span } => {
                if let Some(expr) = value {
                    if self.expr_region_origin(expr).is_some() {
                        self.diags.push(
                            Diagnostic::new(
                                "Z2006",
                                "cannot return a region-allocated handle from function",
                                expr.span,
                            )
                            .with_help("return a scalar/Copy field value instead (the region is freed on exit)"),
                        );
                    }
                }
                match (value, self.current_ret.clone()) {
                    (None, Type::Unit) => {}
                    (None, expected) => self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!("expected return value of type '{}'", expected.name()),
                        *span,
                    )),
                    (Some(expr), expected) => {
                        if let Some(actual) = self.check_expr(expr) {
                            if !types_match(&expected, &actual) {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "return type mismatch: expected '{}', found '{}'",
                                        expected.name(),
                                        actual.name()
                                    ),
                                    expr.span,
                                ));
                            }
                        }
                    }
                }
                true
            }
            Stmt::Break { span } => {
                if self.loop_depth == 0 {
                    self.diags.push(Diagnostic::new(
                        "Z1007",
                        "'break' used outside of loop",
                        *span,
                    ));
                }
                false
            }
            Stmt::Continue { span } => {
                if self.loop_depth == 0 {
                    self.diags.push(Diagnostic::new(
                        "Z1007",
                        "'continue' used outside of loop",
                        *span,
                    ));
                }
                false
            }
            Stmt::Expr { expr, .. } => {
                self.check_expr(expr);
                false
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr) -> Option<Type> {
        match &expr.kind {
            ExprKind::Int(_) => Some(Type::I64),
            ExprKind::FloatBits(_) => Some(Type::F64),
            ExprKind::Bool(_) => Some(Type::Bool),
            ExprKind::Str(_) => Some(Type::Str),
            ExprKind::Ident(name) if name == "None" => {
                Some(Type::Option(Box::new(Type::TypeParam("_".to_string()))))
            }
            ExprKind::Ident(name) => match self.lookup_var(name) {
                Some(info) => Some(info.ty.clone()),
                None => {
                    self.diags.push(Diagnostic::new(
                        "Z1003",
                        format!("unknown variable '{}'", name),
                        expr.span,
                    ));
                    None
                }
            },
            ExprKind::Borrow { mutable, name } => {
                let info = match self.lookup_var(name).cloned() {
                    Some(i) => i,
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown variable '{}'", name),
                            expr.span,
                        ));
                        return None;
                    }
                };
                if *mutable && !info.mutable {
                    self.diags.push(
                        Diagnostic::new(
                            "Z2005",
                            format!("cannot borrow immutable variable '{}' as 'mut'", name),
                            expr.span,
                        )
                        .with_help(format!("declare '{}' with `var` instead of `let`", name)),
                    );
                }
                let inner = match info.ty {
                    Type::Ref(t) | Type::Mut(t) => *t,
                    other => other,
                };
                Some(if *mutable {
                    Type::Mut(Box::new(inner))
                } else {
                    Type::Ref(Box::new(inner))
                })
            }
            ExprKind::StructInit { name, fields, .. } => {
                let layout = match self.structs.get(name).cloned() {
                    Some(l) => l,
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown struct '{}'", name),
                            expr.span,
                        ));
                        return None;
                    }
                };
                let mut provided = HashSet::new();
                for (fname, fexpr) in fields {
                    provided.insert(fname.as_str());
                    let actual = self.check_expr(fexpr);
                    match layout.field(fname) {
                        None => self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("struct '{}' has no field '{}'", name, fname),
                            fexpr.span,
                        )),
                        Some((expected, _)) => {
                            if let Some(at) = actual {
                                if at != *expected {
                                    self.diags.push(Diagnostic::new(
                                        "Z1005",
                                        format!(
                                            "field '{}.{}' expects '{}', found '{}'",
                                            name,
                                            fname,
                                            expected.name(),
                                            at.name()
                                        ),
                                        fexpr.span,
                                    ));
                                }
                            }
                        }
                    }
                }
                for (expected_name, _, _) in &layout.fields {
                    if !provided.contains(expected_name.as_str()) {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!(
                                "missing field '{}' in initializer for struct '{}'",
                                expected_name, name
                            ),
                            expr.span,
                        ));
                    }
                }
                Some(Type::Struct(name.clone()))
            }
            ExprKind::Field { base, field } => {
                let base_ty = self.check_expr(base)?;
                let struct_name = match base_ty {
                    Type::Struct(s) => s,
                    Type::Ref(inner) | Type::Mut(inner) => match *inner {
                        Type::Struct(s) => s,
                        other => {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("cannot access field '{}' on '{}'", field, other.name()),
                                expr.span,
                            ));
                            return None;
                        }
                    },
                    other => {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("cannot access field '{}' on '{}'", field, other.name()),
                            expr.span,
                        ));
                        return None;
                    }
                };
                let layout = self.structs.get(&struct_name)?;
                match layout.field(field) {
                    Some((fty, _)) => Some(fty.clone()),
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("struct '{}' has no field '{}'", struct_name, field),
                            expr.span,
                        ));
                        None
                    }
                }
            }
            ExprKind::Unary { op, expr: inner } => {
                let inner_ty = self.check_expr(inner)?;
                match (op, &inner_ty) {
                    (UnaryOp::Neg, t) if t.is_int() || *t == Type::F64 => Some(inner_ty),
                    (UnaryOp::Not, Type::Bool) => Some(Type::Bool),
                    (_, other) => {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("invalid unary operand type '{}'", other.name()),
                            expr.span,
                        ));
                        None
                    }
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let lt = self.check_expr(lhs)?;
                let rt = self.check_expr(rhs)?;
                if lt != rt {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!(
                            "mismatched operand types '{}' and '{}'",
                            lt.name(),
                            rt.name()
                        ),
                        expr.span,
                    ));
                    return None;
                }
                match op {
                    BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::Div => {
                        if !lt.is_int() && lt != Type::F64 {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("arithmetic requires numeric type, found '{}'", lt.name()),
                                expr.span,
                            ));
                            return None;
                        }
                        Some(lt)
                    }
                    BinaryOp::Rem
                    | BinaryOp::BitAnd
                    | BinaryOp::BitOr
                    | BinaryOp::BitXor
                    | BinaryOp::Shl
                    | BinaryOp::Shr => {
                        if !lt.is_int() {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("bitwise/remainder operator requires integer type, found '{}'", lt.name()),
                                expr.span,
                            ));
                            return None;
                        }
                        Some(lt)
                    }
                    BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq => {
                        if !lt.is_int() && lt != Type::F64 {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "ordering comparison requires numeric type, found '{}'",
                                    lt.name()
                                ),
                                expr.span,
                            ));
                            return None;
                        }
                        Some(Type::Bool)
                    }
                    BinaryOp::Eq | BinaryOp::NotEq => Some(Type::Bool),
                    BinaryOp::And | BinaryOp::Or => {
                        if lt != Type::Bool {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("logical operator requires 'bool', found '{}'", lt.name()),
                                expr.span,
                            ));
                            return None;
                        }
                        Some(Type::Bool)
                    }
                }
            }
            ExprKind::VariantInit {
                enum_name,
                variant,
                payload,
                ..
            } => {
                let layout = match self.enums.get(enum_name).cloned() {
                    Some(l) => l,
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown enum '{}'", enum_name),
                            expr.span,
                        ));
                        return None;
                    }
                };
                match layout.variant(variant) {
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("enum '{}' has no variant '{}'", enum_name, variant),
                            expr.span,
                        ));
                        None
                    }
                    Some((_, expected_payload)) => {
                        match (payload, expected_payload) {
                            (Some(pexpr), Some(expected_ty)) => {
                                if let Some(at) = self.check_expr(pexpr) {
                                    if at != *expected_ty {
                                        self.diags.push(Diagnostic::new(
                                            "Z1005",
                                            format!(
                                                "variant '{}.{}' expects payload '{}', found '{}'",
                                                enum_name,
                                                variant,
                                                expected_ty.name(),
                                                at.name()
                                            ),
                                            pexpr.span,
                                        ));
                                    }
                                }
                            }
                            (Some(_), None) => self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("variant '{}.{}' takes no payload", enum_name, variant),
                                expr.span,
                            )),
                            (None, Some(_)) => self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("variant '{}.{}' requires a payload", enum_name, variant),
                                expr.span,
                            )),
                            (None, None) => {}
                        }
                        Some(Type::Enum(enum_name.clone()))
                    }
                }
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                // Option/Result constructors & helpers
                if callee == "Some" {
                    let inner = if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'Some' expects 1 argument", expr.span));
                        Type::I64
                    } else if let Some(t) = self.check_expr(&args[0]) {
                        if !t.is_word_scalar() {
                            self.diags.push(Diagnostic::new(
                                "Z0103",
                                format!("'Some' currently supports 1-word types, found '{}'", t.name()),
                                args[0].span,
                            ));
                        }
                        t
                    } else {
                        Type::I64
                    };
                    return Some(Type::Option(Box::new(inner)));
                }
                if callee == "Ok" {
                    let ok_t = if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'Ok' expects 1 argument", expr.span));
                        Type::I64
                    } else if let Some(t) = self.check_expr(&args[0]) {
                        if !t.is_word_scalar() {
                            self.diags.push(Diagnostic::new(
                                "Z0103",
                                format!("'Ok' currently supports 1-word types, found '{}'", t.name()),
                                args[0].span,
                            ));
                        }
                        t
                    } else {
                        Type::I64
                    };
                    return Some(Type::Result(
                        Box::new(ok_t),
                        Box::new(Type::TypeParam("_".to_string())),
                    ));
                }
                if callee == "Err" {
                    let err_t = if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'Err' expects 1 argument", expr.span));
                        Type::I64
                    } else if let Some(t) = self.check_expr(&args[0]) {
                        if !t.is_word_scalar() {
                            self.diags.push(Diagnostic::new(
                                "Z0103",
                                format!("'Err' currently supports 1-word types, found '{}'", t.name()),
                                args[0].span,
                            ));
                        }
                        t
                    } else {
                        Type::I64
                    };
                    return Some(Type::Result(
                        Box::new(Type::TypeParam("_".to_string())),
                        Box::new(err_t),
                    ));
                }
                if callee == "unwrap_or" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new("Z1006", "'unwrap_or' expects 2 arguments (opt/res, default)", expr.span));
                        return Some(Type::I64);
                    }
                    let ot = self.check_expr(&args[0]);
                    let inner_ty = match &ot {
                        Some(Type::Option(t)) => (**t).clone(),
                        Some(Type::Result(t, _)) => (**t).clone(),
                        _ => {
                            self.diags.push(Diagnostic::new("Z1005", "'unwrap_or' requires Option[T] or Result[T, E]", args[0].span));
                            Type::I64
                        }
                    };
                    let dt = self.check_expr(&args[1]);
                    if let Some(d) = dt {
                        if !types_match(&inner_ty, &d) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("'unwrap_or' default must be '{}', found '{}'", inner_ty.name(), d.name()),
                                args[1].span,
                            ));
                        }
                        if inner_ty == Type::TypeParam("_".to_string()) {
                            return Some(d);
                        }
                    }
                    return Some(inner_ty);
                }
                if callee == "is_some" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'is_some' expects 1 argument", expr.span));
                        return Some(Type::Bool);
                    }
                    let ot = self.check_expr(&args[0]);
                    if !matches!(ot, Some(Type::Option(_))) {
                        self.diags.push(Diagnostic::new("Z1005", "'is_some' expects 'Option[T]'", args[0].span));
                    }
                    return Some(Type::Bool);
                }
                if callee == "is_ok" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'is_ok' expects 1 argument", expr.span));
                        return Some(Type::Bool);
                    }
                    let ot = self.check_expr(&args[0]);
                    if !matches!(ot, Some(Type::Result(_, _))) {
                        self.diags.push(Diagnostic::new("Z1005", "'is_ok' expects 'Result[T, E]'", args[0].span));
                    }
                    return Some(Type::Bool);
                }

                // Built-in region StrBuf allocation: sbuf_new(region_name, cap: i64) -> StrBuf
                if callee == "sbuf_new" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("'sbuf_new' expects 2 arguments (region, cap), found {}", args.len()),
                            expr.span,
                        ));
                        return Some(Type::StrBuf);
                    }
                    match &args[0].kind {
                        ExprKind::Ident(rname) => {
                            if self.lookup_region(rname).is_none() {
                                self.diags.push(Diagnostic::new(
                                    "Z2006",
                                    format!("unknown or out-of-scope region '{}'", rname),
                                    args[0].span,
                                ));
                            }
                        }
                        _ => self.diags.push(Diagnostic::new(
                            "Z2006",
                            "first argument to 'sbuf_new' must be a region name",
                            args[0].span,
                        )),
                    }
                    if let Some(ct) = self.check_expr(&args[1]) {
                        if ct != Type::I64 {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("'sbuf_new' capacity must be 'i64', found '{}'", ct.name()),
                                args[1].span,
                            ));
                        }
                    }
                    return Some(Type::StrBuf);
                }

                // Built-in region Vec allocation: vec_new[T](region_name, cap: i64) -> Vec[T]
                if callee == "vec_new" {
                    let elem_ty = if type_args.is_empty() {
                        Type::I64
                    } else if type_args.len() == 1 {
                        let t = self.norm_ty(&type_args[0]);
                        if !matches!(t, Type::I64 | Type::F64 | Type::Bool) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "Vec[T] currently supports scalar 8-byte types (i64, f64, bool), found '{}'",
                                    t.name()
                                ),
                                expr.span,
                            ));
                        }
                        t
                    } else {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("'vec_new' expects at most 1 type argument, found {}", type_args.len()),
                            expr.span,
                        ));
                        Type::I64
                    };
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("'vec_new' expects 2 arguments (region, cap), found {}", args.len()),
                            expr.span,
                        ));
                        return None;
                    }
                    match &args[0].kind {
                        ExprKind::Ident(rname) => {
                            if self.lookup_region(rname).is_none() {
                                self.diags.push(Diagnostic::new(
                                    "Z2006",
                                    format!("unknown or out-of-scope region '{}'", rname),
                                    args[0].span,
                                ));
                            }
                        }
                        _ => self.diags.push(Diagnostic::new(
                            "Z2006",
                            "first argument to 'vec_new' must be a region name",
                            args[0].span,
                        )),
                    }
                    if let Some(ct) = self.check_expr(&args[1]) {
                        if ct != Type::I64 {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("'vec_new' capacity must be 'i64', found '{}'", ct.name()),
                                args[1].span,
                            ));
                        }
                    }
                    return Some(Type::Vec(Box::new(elem_ty)));
                }

                // Built-in Vec ops: vec_push(mut v, val), vec_get(ref v, idx), vec_set(mut v, idx, val), vec_len(ref v)
                if callee == "vec_push" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_push' expects (mut v, val)", expr.span));
                        return Some(Type::Unit);
                    }
                    let vt = self.check_expr(&args[0]);
                    let elem_ty = match vt {
                        Some(Type::Mut(ref inner)) => match inner.as_ref() {
                            Type::Vec(e) => Some(e.as_ref().clone()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if elem_ty.is_none() {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_push' requires first arg 'mut Vec[T]'", args[0].span));
                    }
                    let val_t = self.check_expr(&args[1]);
                    if let (Some(expected), Some(actual)) = (elem_ty, val_t) {
                        if actual != expected {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("'vec_push' expects '{}', found '{}'", expected.name(), actual.name()),
                                args[1].span,
                            ));
                        }
                    }
                    return Some(Type::Unit);
                }
                if callee == "vec_get" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_get' expects (ref v, idx)", expr.span));
                        return Some(Type::I64);
                    }
                    let vt = self.check_expr(&args[0]);
                    let elem_ty = match vt {
                        Some(Type::Ref(ref inner)) | Some(Type::Mut(ref inner)) => match inner.as_ref() {
                            Type::Vec(e) => Some(e.as_ref().clone()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if elem_ty.is_none() {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_get' requires first arg 'ref Vec[T]' or 'mut Vec[T]'", args[0].span));
                    }
                    let it = self.check_expr(&args[1]);
                    if it != Some(Type::I64) {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_get' index must be 'i64'", args[1].span));
                    }
                    return Some(elem_ty.unwrap_or(Type::I64));
                }
                if callee == "vec_set" {
                    if args.len() != 3 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_set' expects (mut v, idx, val)", expr.span));
                        return Some(Type::Unit);
                    }
                    let vt = self.check_expr(&args[0]);
                    let elem_ty = match vt {
                        Some(Type::Mut(ref inner)) => match inner.as_ref() {
                            Type::Vec(e) => Some(e.as_ref().clone()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if elem_ty.is_none() {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_set' requires first arg 'mut Vec[T]'", args[0].span));
                    }
                    let it = self.check_expr(&args[1]);
                    if it != Some(Type::I64) {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_set' index must be 'i64'", args[1].span));
                    }
                    let val_t = self.check_expr(&args[2]);
                    if let (Some(expected), Some(actual)) = (elem_ty, val_t) {
                        if actual != expected {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("'vec_set' expects '{}', found '{}'", expected.name(), actual.name()),
                                args[2].span,
                            ));
                        }
                    }
                    return Some(Type::Unit);
                }
                if callee == "vec_len" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_len' expects (ref v)", expr.span));
                        return Some(Type::I64);
                    }
                    let vt = self.check_expr(&args[0]);
                    if !matches!(vt, Some(Type::Ref(ref t)) | Some(Type::Mut(ref t)) if matches!(t.as_ref(), Type::Vec(_))) {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_len' requires 'ref Vec[T]' or 'mut Vec[T]'", args[0].span));
                    }
                    return Some(Type::I64);
                }

                // Built-in region bump allocation: arena_new(region_name, Struct { ... })
                if callee == "arena_new" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("'arena_new' expects 2 arguments (region, struct_init), found {}", args.len()),
                            expr.span,
                        ));
                        return None;
                    }
                    match &args[0].kind {
                        ExprKind::Ident(rname) => {
                            if self.lookup_region(rname).is_none() {
                                self.diags.push(Diagnostic::new(
                                    "Z2006",
                                    format!("unknown or out-of-scope region '{}'", rname),
                                    args[0].span,
                                ));
                            }
                        }
                        _ => {
                            self.diags.push(Diagnostic::new(
                                "Z2006",
                                "first argument to 'arena_new' must be a region name",
                                args[0].span,
                            ));
                        }
                    }
                    if !matches!(args[1].kind, ExprKind::StructInit { .. }) {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            "second argument to 'arena_new' must be a struct initializer",
                            args[1].span,
                        ));
                    }
                    return self.check_expr(&args[1]);
                }

                let sig = match self.funcs.get(callee).cloned() {
                    Some(s) => s,
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1004",
                            format!("unknown function '{}'", callee),
                            expr.span,
                        ));
                        for a in args {
                            self.check_expr(a);
                        }
                        return None;
                    }
                };
                if args.len() != sig.params.len() {
                    self.diags.push(Diagnostic::new(
                        "Z1006",
                        format!(
                            "function '{}' expects {} argument(s), found {}",
                            callee,
                            sig.params.len(),
                            args.len()
                        ),
                        expr.span,
                    ));
                }

                // Aliasing exclusivity check across arguments in the same call (Z2004)
                let mut ref_borrows: HashSet<&str> = HashSet::new();
                let mut mut_borrows: HashSet<&str> = HashSet::new();
                for arg in args {
                    if let ExprKind::Borrow { mutable, name } = &arg.kind {
                        if *mutable {
                            if mut_borrows.contains(name.as_str())
                                || ref_borrows.contains(name.as_str())
                            {
                                self.diags.push(Diagnostic::new(
                                    "Z2004",
                                    format!(
                                        "conflicting borrow of '{}' in call to '{}'",
                                        name, callee
                                    ),
                                    arg.span,
                                ).with_help("a variable cannot be borrowed as `mut` alongside any other borrow in the same call"));
                            }
                            mut_borrows.insert(name.as_str());
                        } else {
                            if mut_borrows.contains(name.as_str()) {
                                self.diags.push(Diagnostic::new(
                                    "Z2004",
                                    format!(
                                        "conflicting borrow of '{}' in call to '{}'",
                                        name, callee
                                    ),
                                    arg.span,
                                ).with_help("a variable cannot be borrowed as `ref` while also borrowed as `mut`"));
                            }
                            ref_borrows.insert(name.as_str());
                        }
                    }
                }

                for (i, arg) in args.iter().enumerate() {
                    if let Some(at) = self.check_expr(arg) {
                        if let Some(expected) = sig.params.get(i) {
                            if !types_match(expected, &at) {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "argument {} to '{}': expected '{}', found '{}'",
                                        i + 1,
                                        callee,
                                        expected.name(),
                                        at.name()
                                    ),
                                    arg.span,
                                ));
                            }
                        }
                    }
                }
                Some(sig.ret_ty)
            }
            ExprKind::Try(inner) => {
                let it = self.check_expr(inner)?;
                match &it {
                    Type::Option(ok_t) => {
                        let ok_compat = matches!(&self.current_ret, Type::Option(_));
                        if !ok_compat {
                            self.diags.push(
                                Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "'?' cannot propagate '{}' inside function returning '{}'",
                                        it.name(),
                                        self.current_ret.name()
                                    ),
                                    expr.span,
                                )
                                .with_help(format!("change return type to `{}` or use `unwrap_or`", it.name())),
                            );
                            return None;
                        }
                        Some((**ok_t).clone())
                    }
                    Type::Result(ok_t, err_t) => {
                        let ok_compat = match &self.current_ret {
                            Type::Result(_, ret_e) => types_match(ret_e, err_t),
                            _ => false,
                        };
                        if !ok_compat {
                            self.diags.push(
                                Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "'?' cannot propagate '{}' inside function returning '{}'",
                                        it.name(),
                                        self.current_ret.name()
                                    ),
                                    expr.span,
                                )
                                .with_help(format!("change return type to `{}` or use `unwrap_or`", it.name())),
                            );
                            return None;
                        }
                        Some((**ok_t).clone())
                    }
                    _ => {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("'?' requires Option[T] or Result[T, E], found '{}'", it.name()),
                            expr.span,
                        ));
                        None
                    }
                }
            }
            ExprKind::Cast { expr: inner, target } => {
                let src_ty = self.check_expr(inner)?;
                let target_ty = self.norm_ty(target);
                let ok = (src_ty.is_int() && target_ty.is_int())
                    || (src_ty.is_int() && target_ty == Type::F64)
                    || (src_ty == Type::F64 && target_ty.is_int())
                    || (src_ty == Type::Bool && target_ty.is_int())
                    || src_ty == target_ty;
                if !ok {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!("cannot cast '{}' as '{}'", src_ty.name(), target_ty.name()),
                        expr.span,
                    ));
                    return None;
                }
                Some(target_ty)
            }
        }
    }
}

fn types_match(expected: &Type, actual: &Type) -> bool {
    if expected == actual {
        return true;
    }
    let hole = Type::TypeParam("_".to_string());
    if *expected == hole || *actual == hole {
        return true;
    }
    match (expected, actual) {
        (Type::Option(a), Type::Option(b)) => types_match(a, b),
        (Type::Result(a1, a2), Type::Result(b1, b2)) => types_match(a1, b1) && types_match(a2, b2),
        _ => false,
    }
}
