mod checker;
mod expr;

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
pub(super) struct FuncSig {
    pub(super) params: Vec<Type>,
    pub(super) ret_ty: Type,
}

#[derive(Debug, Clone)]
pub(super) struct VarInfo {
    pub(super) ty: Type,
    pub(super) mutable: bool,
    pub(super) region_depth: Option<usize>,
    pub(super) decl_region_depth: usize,
}


use checker::Checker;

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
        "sys_tcp_listen".to_string(),
        FuncSig {
            params: vec![Type::I64],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_tcp_accept".to_string(),
        FuncSig {
            params: vec![Type::I64],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_tcp_connect".to_string(),
        FuncSig {
            params: vec![Type::I64],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_set_nonblock".to_string(),
        FuncSig {
            params: vec![Type::I64],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_poll_read".to_string(),
        FuncSig {
            params: vec![Type::I64, Type::I64],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_epoll_create".to_string(),
        FuncSig {
            params: vec![],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_epoll_ctl".to_string(),
        FuncSig {
            params: vec![Type::I64, Type::I64, Type::I64],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_epoll_wait_one".to_string(),
        FuncSig {
            params: vec![Type::I64, Type::I64],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_ev_create".to_string(),
        FuncSig {
            params: vec![],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_ev_ctl".to_string(),
        FuncSig {
            params: vec![Type::I64, Type::I64, Type::I64],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_ev_wait_one".to_string(),
        FuncSig {
            params: vec![Type::I64, Type::I64],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_unlink".to_string(),
        FuncSig {
            params: vec![Type::Str],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_mkdir".to_string(),
        FuncSig {
            params: vec![Type::Str],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_stat_size".to_string(),
        FuncSig {
            params: vec![Type::Str],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_stat_is_dir".to_string(),
        FuncSig {
            params: vec![Type::Str],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_readdir".to_string(),
        FuncSig {
            params: vec![Type::Str, Type::Mut(Box::new(Type::StrBuf))],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_read_byte".to_string(),
        FuncSig {
            params: vec![Type::I64],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_spawn".to_string(),
        FuncSig {
            params: vec![Type::Str],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_env_get".to_string(),
        FuncSig {
            params: vec![Type::Str],
            ret_ty: Type::Option(Box::new(Type::Str)),
        },
    );
    checker.funcs.insert(
        "sys_read_echo".to_string(),
        FuncSig {
            params: vec![Type::I64],
            ret_ty: res_i64_i64.clone(),
        },
    );
    checker.funcs.insert(
        "sys_read_fd".to_string(),
        FuncSig {
            params: vec![Type::I64, Type::Mut(Box::new(Type::StrBuf))],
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
                Type::I64 | Type::I32 | Type::U64 | Type::U8 | Type::F64 | Type::Bool | Type::Fn(_, _) => 8,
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
