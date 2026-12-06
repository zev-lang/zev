mod expr;
mod stmt;

use std::collections::{HashMap, HashSet};

use zev_diag::{Diagnostic, Span};
use zev_syntax::ast::*;

use crate::env::{Env, StructInfo, VarInfo};
use crate::types::{FloatKind, FnParamSig, FnSig, IntKind, Target, Type};

pub struct Checker<'a> {
    file: &'a str,
    pub env: Env,
    pub diagnostics: Vec<Diagnostic>,
    current_target: Target,
    current_ret: Type,
    in_unsafe: bool,
    in_region_escape_check: Option<String>,
    traits: HashMap<String, Vec<FnDecl>>,
    impl_traits: HashSet<(String, String)>,
    fn_generic_bounds: HashMap<String, Vec<(usize, Vec<String>)>>,
    fn_param_type_names: HashMap<String, Vec<Option<String>>>,
}

impl<'a> Checker<'a> {
    pub fn new(file: &'a str) -> Self {
        Self {
            file,
            env: Env::new(),
            diagnostics: Vec::new(),
            current_target: Target::Cpu,
            current_ret: Type::Unit,
            in_unsafe: false,
            in_region_escape_check: None,
            traits: HashMap::new(),
            impl_traits: HashSet::new(),
            fn_generic_bounds: HashMap::new(),
            fn_param_type_names: HashMap::new(),
        }
    }

    pub fn check_program(&mut self, prog: &Program) {
        for u in &prog.uses {
            if let Some(last) = u.path.last() {
                self.env.imported_modules.insert(last.clone());
            }
            if let Some(group) = &u.group {
                for g in group {
                    self.env.imported_modules.insert(g.clone());
                }
            }
        }

        // Pass 1: collect structs, enums, and function signatures
        for item in &prog.items {
            match item {
                Item::Struct(s) => self.collect_struct(s),
                Item::Trait(t) => {
                    self.traits.insert(t.name.clone(), t.methods.clone());
                }
                Item::Enum(e) => {
                    self.env.enums.insert(e.name.clone());
                }
                Item::Fn(f) => self.collect_fn(f, false),
                Item::ExternBlock { fns, .. } => {
                    for f in fns {
                        self.collect_fn(f, true);
                    }
                }
                Item::Impl(im) => {
                    if let (Some(trait_name), TypeExpr::Named { name: target_name, .. }) =
                        (&im.trait_name, &im.target)
                    {
                        self.impl_traits
                            .insert((target_name.clone(), trait_name.clone()));
                    }
                    for m in &im.methods {
                        self.collect_fn(m, false);
                    }
                }
                _ => {}
            }
        }

        // Pass 2: check function bodies and impl methods
        for item in &prog.items {
            match item {
                Item::Fn(f) => self.check_fn(f),
                Item::Impl(im) => {
                    self.check_impl_trait(im);
                    for m in &im.methods {
                        self.check_fn(m);
                    }
                }
                _ => {}
            }
        }
    }

    fn check_impl_trait(&mut self, im: &ImplDecl) {
        let Some(trait_name) = &im.trait_name else {
            return;
        };
        let Some(req_methods) = self.traits.get(trait_name).cloned() else {
            self.diagnostics.push(Diagnostic::error(
                "E0401",
                "unknown_trait",
                self.file,
                im.span,
                format!("unknown trait `{trait_name}` in `impl`"),
            ));
            return;
        };
        for req in &req_methods {
            let found = im.methods.iter().find(|m| m.name == req.name);
            match found {
                None => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0402",
                        "missing_trait_method",
                        self.file,
                        im.span,
                        format!(
                            "`impl {trait_name}` is missing required method `{}`",
                            req.name
                        ),
                    ));
                }
                Some(m) => {
                    if m.params.len() != req.params.len() {
                        self.diagnostics.push(Diagnostic::error(
                            "E0403",
                            "trait_signature_mismatch",
                            self.file,
                            m.span,
                            format!(
                                "method `{}` in `impl {trait_name}` has {} param(s), expected {}",
                                m.name,
                                m.params.len(),
                                req.params.len()
                            ),
                        ));
                        continue;
                    }
                    for (idx, (mp, rp)) in m.params.iter().zip(req.params.iter()).enumerate() {
                        if mp.intent != rp.intent {
                            self.diagnostics.push(Diagnostic::error(
                                "E0403",
                                "trait_signature_mismatch",
                                self.file,
                                mp.span,
                                format!(
                                    "method `{}` param {} intent mismatch in `impl {trait_name}`",
                                    m.name,
                                    idx + 1
                                ),
                            ));
                        }
                        if mp.name != "self" && rp.name != "self" {
                            if let (Some(mt), Some(rt)) = (&mp.ty, &rp.ty) {
                                let mty = self.resolve_type(mt);
                                let rty = self.resolve_type(rt);
                                if mty != Type::Unknown
                                    && rty != Type::Unknown
                                    && !mty.is_compatible_with(&rty)
                                {
                                    self.diagnostics.push(Diagnostic::error(
                                        "E0403",
                                        "trait_signature_mismatch",
                                        self.file,
                                        mp.span,
                                        format!(
                                            "method `{}` param {} type mismatch: expected `{rty}`, found `{mty}`",
                                            m.name,
                                            idx + 1
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                    let mret = m
                        .ret_type
                        .as_ref()
                        .map(|t| self.resolve_type(t))
                        .unwrap_or(Type::Unit);
                    let rret = req
                        .ret_type
                        .as_ref()
                        .map(|t| self.resolve_type(t))
                        .unwrap_or(Type::Unit);
                    if mret != Type::Unknown && rret != Type::Unknown && !mret.is_compatible_with(&rret) {
                        self.diagnostics.push(Diagnostic::error(
                            "E0403",
                            "trait_signature_mismatch",
                            self.file,
                            m.span,
                            format!(
                                "method `{}` return type mismatch in `impl {trait_name}`: expected `{rret}`, found `{mret}`",
                                m.name
                            ),
                        ));
                    }
                }
            }
        }
    }

    fn collect_struct(&mut self, s: &StructDecl) {
        let has_region_param = s
            .generics
            .iter()
            .any(|g| matches!(g, GenericParam::Region(_)));
        let mut fields = HashMap::new();

        for f in &s.fields {
            let ty = self.resolve_type(&f.ty);
            if ty.is_view() && !has_region_param {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0301",
                        "memory_escape",
                        self.file,
                        f.span,
                        format!(
                            "non-escaping `view` cannot be stored in struct `{}` without a region parameter",
                            s.name
                        ),
                    )
                    .with_hint(format!(
                        "bind the struct to a region: `struct {}<region R> {{ {}: view<R> ... }}`",
                        s.name, f.name
                    ))
                    .with_patch(
                        "replace_struct",
                        format!(
                            "struct {}<region R> {{\n    {}: view<R> ...\n}}",
                            s.name, f.name
                        ),
                    ),
                );
            }
            fields.insert(f.name.clone(), ty);
        }

        self.env.structs.insert(
            s.name.clone(),
            StructInfo {
                has_region_param,
                fields,
            },
        );
    }

    fn collect_fn(&mut self, f: &FnDecl, is_extern: bool) {
        let mut bounds_list = Vec::new();
        let mut t_idx = 0usize;
        for g in &f.generics {
            match g {
                GenericParam::Type(_) => t_idx += 1,
                GenericParam::Bounded { bounds, .. } => {
                    bounds_list.push((t_idx, bounds.clone()));
                    t_idx += 1;
                }
                GenericParam::Region(_) => {}
            }
        }
        if !bounds_list.is_empty() {
            self.fn_generic_bounds.insert(f.name.clone(), bounds_list);
            let pnames: Vec<Option<String>> = f
                .params
                .iter()
                .map(|p| match &p.ty {
                    Some(TypeExpr::Named { name, args }) if args.is_empty() => Some(name.clone()),
                    _ => None,
                })
                .collect();
            self.fn_param_type_names.insert(f.name.clone(), pnames);
        }
        let target = Self::fn_target(&f.attrs);
        let params = f
            .params
            .iter()
            .map(|p| FnParamSig {
                intent: p.intent,
                ty: p
                    .ty
                    .as_ref()
                    .map(|t| self.resolve_type(t))
                    .unwrap_or(Type::Unknown),
            })
            .collect();
        let ret = f
            .ret_type
            .as_ref()
            .map(|t| self.resolve_type(t))
            .unwrap_or(Type::Unit);

        self.env.functions.insert(
            f.name.clone(),
            FnSig {
                target,
                is_extern,
                params,
                ret,
            },
        );
    }

    fn check_fn(&mut self, f: &FnDecl) {
        let Some(body) = &f.body else { return };

        let prev_target = self.current_target;
        let prev_ret = self.current_ret.clone();
        self.current_target = Self::fn_target(&f.attrs);
        self.current_ret = f
            .ret_type
            .as_ref()
            .map(|t| self.resolve_type(t))
            .unwrap_or(Type::Unit);

        self.env.push_scope();
        let depth = self.env.scope_depth();
        for p in &f.params {
            let ty = p
                .ty
                .as_ref()
                .map(|t| self.resolve_type(t))
                .unwrap_or(Type::Unknown);
            let region_origin = ty.view_region().map(str::to_string);
            self.env.define_var(
                p.name.clone(),
                VarInfo {
                    ty,
                    is_mut: p.intent == Intent::Mut,
                    moved: false,
                    region_origin,
                    scope_depth: depth,
                },
            );
        }

        for c in &f.contracts {
            if c.is_ensures {
                self.env.push_scope();
                let depth = self.env.scope_depth();
                self.env.define_var(
                    "result".to_string(),
                    VarInfo {
                        ty: self.current_ret.clone(),
                        is_mut: false,
                        moved: false,
                        region_origin: None,
                        scope_depth: depth,
                    },
                );
            }
            let ty = self.check_expr(&c.expr, c.span);
            if c.is_ensures {
                self.env.pop_scope();
            }
            if ty != Type::Bool && ty != Type::Unknown {
                self.error(
                    "E0202",
                    "type_mismatch",
                    c.span,
                    format!("contract condition must be `bool`, found `{ty}`"),
                );
            }
        }

        self.check_block(body);
        self.env.pop_scope();

        self.current_target = prev_target;
        self.current_ret = prev_ret;
    }

    fn fn_target(attrs: &[Attr]) -> Target {
        for a in attrs {
            match a.name.as_str() {
                "gpu" => return Target::Gpu,
                "npu" => return Target::Npu,
                _ => {}
            }
        }
        Target::Cpu
    }

    pub(super) fn resolve_type(&self, ty: &TypeExpr) -> Type {
        match ty {
            TypeExpr::Unit => Type::Unit,
            TypeExpr::Never => Type::Never,
            TypeExpr::SelfType => Type::Unknown,
            TypeExpr::Tuple(items) => {
                Type::Tuple(items.iter().map(|t| self.resolve_type(t)).collect())
            }
            TypeExpr::Array { elem, .. } => Type::Array(Box::new(self.resolve_type(elem))),
            TypeExpr::View { region, inner } => Type::View {
                region: region.clone(),
                inner: Box::new(self.resolve_type(inner)),
            },
            TypeExpr::ErrorUnion { ok, err } => Type::ErrorUnion {
                ok: Box::new(self.resolve_type(ok)),
                err: Box::new(self.resolve_type(err)),
            },
            TypeExpr::RawPtr { .. } | TypeExpr::Fn { .. } => Type::Unknown,
            TypeExpr::Named { name, args } => match name.as_str() {
                "bool" => Type::Bool,
                "char" => Type::Char,
                "str" => Type::Str,
                "String" => Type::String,
                "i8" => Type::Int(IntKind::I8),
                "i16" => Type::Int(IntKind::I16),
                "i32" => Type::Int(IntKind::I32),
                "i64" => Type::Int(IntKind::I64),
                "i128" => Type::Int(IntKind::I128),
                "isize" => Type::Int(IntKind::Isize),
                "u8" => Type::Int(IntKind::U8),
                "u16" => Type::Int(IntKind::U16),
                "u32" => Type::Int(IntKind::U32),
                "u64" => Type::Int(IntKind::U64),
                "u128" => Type::Int(IntKind::U128),
                "usize" => Type::Int(IntKind::Usize),
                "f16" => Type::Float(FloatKind::F16),
                "bf16" => Type::Float(FloatKind::Bf16),
                "f32" => Type::Float(FloatKind::F32),
                "f64" => Type::Float(FloatKind::F64),
                "Slice" | "MutSlice" => Type::Slice(Box::new(
                    args.first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.resolve_type(t)),
                            _ => None,
                        })
                        .unwrap_or(Type::Unknown),
                )),
                "DeviceSlice" => Type::DeviceSlice(Box::new(
                    args.first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.resolve_type(t)),
                            _ => None,
                        })
                        .unwrap_or(Type::Unknown),
                )),
                "Tensor" => Type::Tensor(Box::new(
                    args.first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.resolve_type(t)),
                            _ => None,
                        })
                        .unwrap_or(Type::Unknown),
                )),
                "Option" => Type::Option(Box::new(
                    args.first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.resolve_type(t)),
                            _ => None,
                        })
                        .unwrap_or(Type::Unknown),
                )),
                other => {
                    if self.env.structs.contains_key(other) {
                        let region_bound = args.first().and_then(|a| match a {
                            TypeArg::Type(TypeExpr::Named { name: r, .. }) => Some(r.clone()),
                            _ => None,
                        });
                        Type::Struct {
                            name: other.to_string(),
                            region_bound,
                        }
                    } else if self.env.enums.contains(other) {
                        Type::Enum(other.to_string())
                    } else {
                        Type::Unknown
                    }
                }
            },
        }
    }

    pub(super) fn error(
        &mut self,
        code: &'static str,
        category: &'static str,
        span: Span,
        message: impl Into<String>,
    ) {
        self.diagnostics.push(Diagnostic::error(
            code,
            category,
            self.file,
            span,
            message,
        ));
    }
}
