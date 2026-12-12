mod expr;
mod stmt;

use std::collections::{HashMap, HashSet};

use zev_diag::{codes, DiagCode, Diagnostic, Span};
use zev_syntax::ast::*;

use crate::env::{Env, StructInfo, VarInfo};
use crate::types::{FloatKind, FnParamSig, FnSig, IntKind, Target, Type};

type FnGenericBoundsMap = HashMap<(Option<String>, String), Vec<(String, Vec<String>)>>;

pub struct Checker<'a> {
    file: &'a str,
    pub env: Env,
    pub diagnostics: Vec<Diagnostic>,
    current_target: Target,
    current_ret: Type,
    expected_type: Option<Type>,
    in_unsafe: bool,
    in_defer: bool,
    in_closure: bool,
    in_region_escape_check: Option<String>,
    loop_entry_depth: Option<usize>,
    current_impl_type: Option<String>,
    current_impl_args: Vec<TypeArg>,
    current_fn_generics: HashMap<String, Vec<String>>,
    traits: HashMap<String, Vec<FnDecl>>,
    trait_generics: HashMap<String, Vec<GenericParam>>,
    impl_traits: HashSet<(String, String)>,
    from_impls: HashMap<(String, String), String>,
    fn_generic_params: HashMap<(Option<String>, String), Vec<String>>,
    fn_generic_bounds: FnGenericBoundsMap,
    fn_param_type_names: HashMap<String, Vec<Option<String>>>,
    block_region_origins: HashMap<usize, Vec<String>>,
    expr_region_origins: HashMap<usize, Vec<String>>,
    pub(crate) expr_types: HashMap<usize, Type>,
    pub(crate) try_conversions: HashMap<usize, String>,
    pub(crate) closure_mut_captures: HashMap<usize, Vec<(String, usize)>>,
}

impl<'a> Checker<'a> {
    pub fn new(file: &'a str) -> Self {
        let mut traits = HashMap::new();
        traits.insert(
            "Drop".to_string(),
            vec![FnDecl {
                is_pub: true,
                is_const: false,
                module_name: None,
                attrs: Vec::new(),
                name: "drop".to_string(),
                generics: Vec::new(),
                params: vec![Param {
                    intent: Intent::Mut,
                    name: "self".to_string(),
                    ty: None,
                    span: Span::new(0, 0, 0, 0),
                }],
                ret_type: None,
                contracts: Vec::new(),
                body: None,
                span: Span::new(0, 0, 0, 0),
            }],
        );
        for cap_trait in ["Copy", "Send", "Sync"] {
            traits.insert(cap_trait.to_string(), Vec::new());
        }
        traits.insert(
            "Clone".to_string(),
            vec![FnDecl {
                is_pub: true,
                is_const: false,
                module_name: None,
                attrs: Vec::new(),
                name: "clone".to_string(),
                generics: Vec::new(),
                params: vec![Param {
                    intent: Intent::Borrow,
                    name: "self".to_string(),
                    ty: None,
                    span: Span::new(0, 0, 0, 0),
                }],
                ret_type: Some(TypeExpr::SelfType),
                contracts: Vec::new(),
                body: None,
                span: Span::new(0, 0, 0, 0),
            }],
        );
        let mut trait_generics = HashMap::new();
        trait_generics.insert(
            "From".to_string(),
            vec![GenericParam::Type("T".to_string())],
        );
        traits.insert(
            "From".to_string(),
            vec![FnDecl {
                is_pub: true,
                is_const: false,
                module_name: None,
                attrs: Vec::new(),
                name: "from".to_string(),
                generics: Vec::new(),
                params: vec![Param {
                    intent: Intent::Borrow,
                    name: "val".to_string(),
                    ty: Some(TypeExpr::Named {
                        name: "T".to_string(),
                        args: Vec::new(),
                    }),
                    span: Span::new(0, 0, 0, 0),
                }],
                ret_type: Some(TypeExpr::SelfType),
                contracts: Vec::new(),
                body: None,
                span: Span::new(0, 0, 0, 0),
            }],
        );
        Self {
            file,
            env: Env::new(),
            diagnostics: Vec::new(),
            current_target: Target::Cpu,
            current_ret: Type::Unit,
            expected_type: None,
            in_unsafe: false,
            in_defer: false,
            in_closure: false,
            in_region_escape_check: None,
            loop_entry_depth: None,
            current_impl_type: None,
            current_impl_args: Vec::new(),
            current_fn_generics: HashMap::new(),
            traits,
            trait_generics,
            impl_traits: HashSet::new(),
            from_impls: HashMap::new(),
            fn_generic_params: HashMap::new(),
            fn_generic_bounds: HashMap::new(),
            fn_param_type_names: HashMap::new(),
            block_region_origins: HashMap::new(),
            expr_region_origins: HashMap::new(),
            expr_types: HashMap::new(),
            try_conversions: HashMap::new(),
            closure_mut_captures: HashMap::new(),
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

        // Pass 1: collect structs, enums, type aliases, consts, and function signatures
        for item in &prog.items {
            match item {
                Item::TypeAlias { name, ty, .. } => {
                    let resolved = self.resolve_type(ty);
                    self.env.type_aliases.insert(name.clone(), resolved);
                }
                Item::Const { name, ty, .. } => {
                    let resolved = ty
                        .as_ref()
                        .map(|t| self.resolve_type(t))
                        .unwrap_or(Type::IntLit);
                    self.env.consts.insert(name.clone(), resolved);
                }
                Item::Struct(s) => self.collect_struct(s),
                Item::Trait(t) => {
                    self.traits.insert(t.name.clone(), t.methods.clone());
                    self.trait_generics.insert(t.name.clone(), t.generics.clone());
                }
                Item::Enum(e) => {
                    let prev_gens = self.current_fn_generics.clone();
                    let mut enum_generics = Vec::new();
                    for g in &e.generics {
                        match g {
                            GenericParam::Type(n) => {
                                self.current_fn_generics.insert(n.clone(), Vec::new());
                                enum_generics.push(n.clone());
                            }
                            GenericParam::Bounded { name, bounds } => {
                                self.current_fn_generics.insert(name.clone(), bounds.clone());
                                enum_generics.push(name.clone());
                            }
                            GenericParam::Region(_) => {}
                        }
                    }
                    let mut variants = HashMap::new();
                    let mut variant_order = Vec::new();
                    for v in &e.variants {
                        let ptys: Vec<Type> = v.payload.iter().map(|(_, t)| self.resolve_type(t)).collect();
                        variant_order.push(v.name.clone());
                        variants.insert(v.name.clone(), ptys);
                    }
                    self.current_fn_generics = prev_gens;
                    self.env.enums.insert(
                        e.name.clone(),
                        crate::env::EnumInfo {
                            generics: enum_generics,
                            variants,
                            variant_order,
                        },
                    );
                }
                Item::Fn(f) => {
                    let sig = self.build_fn_sig(f, false);
                    if let Some(m) = &f.module_name {
                        self.env
                            .module_functions
                            .insert((m.clone(), f.name.clone()), (sig.clone(), f.is_pub));
                        self.env.functions.entry(f.name.clone()).or_insert(sig);
                    } else {
                        self.env.functions.insert(f.name.clone(), sig);
                    }
                }
                Item::ExternBlock { fns, .. } => {
                    for f in fns {
                        let sig = self.build_fn_sig(f, true);
                        self.env.functions.insert(f.name.clone(), sig);
                    }
                }
                Item::Impl(im) => {
                    let target_name = match &im.target {
                        TypeExpr::Named { name, .. } => Some(name.clone()),
                        _ => None,
                    };
                    if let (Some(trait_name), Some(tname)) = (&im.trait_name, &target_name) {
                        if trait_name == "From" {
                            if let Some(TypeArg::Type(src_te)) = im.trait_args.first() {
                                let src_ty = self.resolve_type(src_te);
                                let src_key = src_ty.to_string();
                                let sanitized: String = src_key
                                    .chars()
                                    .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
                                    .collect();
                                let ir_name = format!("{tname}_from_{sanitized}");
                                if self
                                    .from_impls
                                    .insert((tname.clone(), src_key.clone()), ir_name)
                                    .is_some()
                                {
                                    self.error(
                                        codes::TRAIT_SIGNATURE_MISMATCH,
                                        im.span,
                                        format!("duplicate `impl From<{src_key}> for {tname}`"),
                                    );
                                }
                            }
                        } else if !self.impl_traits.insert((tname.clone(), trait_name.clone())) {
                            self.error(
                                codes::TRAIT_SIGNATURE_MISMATCH,
                                im.span,
                                format!("duplicate `impl {trait_name} for {tname}`"),
                            );
                        }
                    }
                    let prev_impl = self.current_impl_type.clone();
                    let prev_impl_args = self.current_impl_args.clone();
                    let prev_gens = self.push_impl_generics(&im.target);
                    self.current_impl_type = target_name.clone();
                    self.current_impl_args = match &im.target {
                        TypeExpr::Named { args, .. } => args.clone(),
                        _ => Vec::new(),
                    };
                    for m in &im.methods {
                        let sig = self.build_fn_sig(m, false);
                        if let Some(tname) = &target_name {
                            self.env
                                .methods
                                .insert((tname.clone(), m.name.clone()), sig);
                        } else {
                            self.env.functions.insert(m.name.clone(), sig);
                        }
                    }
                    self.current_fn_generics = prev_gens;
                    self.current_impl_args = prev_impl_args;
                    self.current_impl_type = prev_impl;
                }
            }
        }

        // Pass 2: check constants, function bodies, and impl methods
        for item in &prog.items {
            match item {
                Item::Const {
                    name,
                    ty,
                    value,
                    span,
                    ..
                } => {
                    let vty = self.check_expr(value, *span);
                    if let Some(decl_ty) = ty {
                        let expected = self.resolve_type(decl_ty);
                        if !vty.is_compatible_with(&expected) {
                            self.error(
                                codes::TYPE_MISMATCH,
                                *span,
                                format!("const `{name}` type mismatch: expected `{expected}`, found `{vty}`"),
                            );
                        }
                    } else {
                        self.env.consts.insert(name.clone(), vty);
                    }
                }
                Item::Fn(f) => self.check_fn(f),
                Item::Impl(im) => {
                    let prev_impl = self.current_impl_type.clone();
                    let prev_impl_args = self.current_impl_args.clone();
                    let prev_gens = self.push_impl_generics(&im.target);
                    self.current_impl_type = match &im.target {
                        TypeExpr::Named { name, .. } => Some(name.clone()),
                        _ => None,
                    };
                    self.current_impl_args = match &im.target {
                        TypeExpr::Named { args, .. } => args.clone(),
                        _ => Vec::new(),
                    };
                    self.check_impl_trait(im);
                    for m in &im.methods {
                        self.check_fn(m);
                    }
                    self.current_fn_generics = prev_gens;
                    self.current_impl_args = prev_impl_args;
                    self.current_impl_type = prev_impl;
                }
                Item::ExternBlock { fns, .. } => {
                    for f in fns {
                        self.check_fn(f);
                    }
                }
                Item::Trait(t) => {
                    let prev_gens = self.current_fn_generics.clone();
                    for g in &t.generics {
                        match g {
                            GenericParam::Type(name) => {
                                self.current_fn_generics.insert(name.clone(), Vec::new());
                            }
                            GenericParam::Bounded { name, bounds } => {
                                self.current_fn_generics.insert(name.clone(), bounds.clone());
                            }
                            GenericParam::Region(_) => {}
                        }
                    }
                    for m in &t.methods {
                        self.check_fn(m);
                    }
                    self.current_fn_generics = prev_gens;
                }
                _ => {}
            }
        }
    }

    fn check_impl_trait(&mut self, im: &ImplDecl) {
        let Some(trait_name) = &im.trait_name else {
            return;
        };
        if let TypeExpr::Named { name: tname, .. } = &im.target {
            if (trait_name == "Copy" && self.impl_traits.contains(&(tname.clone(), "Drop".to_string())))
                || (trait_name == "Drop"
                    && self.impl_traits.contains(&(tname.clone(), "Copy".to_string())))
            {
                self.error(
                    codes::TRAIT_SIGNATURE_MISMATCH,
                    im.span,
                    format!("type `{tname}` cannot implement both `Copy` and `Drop`"),
                );
            }
            let is_local_trait = self.traits.contains_key(trait_name);
            let is_local_type =
                self.env.structs.contains_key(tname) || self.env.enums.contains_key(tname);
            if !is_local_trait && !is_local_type {
                self.error(
                    codes::TRAIT_SIGNATURE_MISMATCH,
                    im.span,
                    format!(
                        "orphan `impl {trait_name} for {tname}`: neither trait nor type is defined in this package"
                    ),
                );
            }
            if trait_name == "Copy" {
                if let Some(sinfo) = self.env.structs.get(tname).cloned() {
                    for (fname, fty) in &sinfo.fields {
                        if !self.is_type_copy(fty) {
                            self.error(
                                codes::TRAIT_SIGNATURE_MISMATCH,
                                im.span,
                                format!(
                                    "cannot implement `Copy` for `{tname}`: field `{fname}` (`{fty}`) is not `Copy`"
                                ),
                            );
                        }
                    }
                }
            } else if trait_name == "Send"
                && let Some(sinfo) = self.env.structs.get(tname).cloned() {
                    for (fname, fty) in &sinfo.fields {
                        if !self.is_type_send(fty) {
                            self.error(
                                codes::TRAIT_SIGNATURE_MISMATCH,
                                im.span,
                                format!(
                                    "cannot implement `Send` for `{tname}`: field `{fname}` (`{fty}`) is not `Send`"
                                ),
                            );
                        }
                    }
                }
        }
        let Some(req_methods) = self.traits.get(trait_name).cloned() else {
            self.error(
                codes::UNKNOWN_TRAIT,
                im.span,
                format!("unknown trait `{trait_name}` in `impl`"),
            );
            return;
        };
        let trait_gens = self
            .trait_generics
            .get(trait_name)
            .cloned()
            .unwrap_or_default();
        let mut trait_subst: HashMap<String, Type> = HashMap::new();
        for (gp, arg) in trait_gens.iter().zip(im.trait_args.iter()) {
            let gname = match gp {
                GenericParam::Type(n) | GenericParam::Bounded { name: n, .. } => Some(n.clone()),
                GenericParam::Region(_) => None,
            };
            if let (Some(gname), TypeArg::Type(te)) = (gname, arg) {
                trait_subst.insert(gname, self.resolve_type(te));
            }
        }
        let prev_gens_for_trait = self.current_fn_generics.clone();
        for gp in &trait_gens {
            match gp {
                GenericParam::Type(n) => {
                    self.current_fn_generics.entry(n.clone()).or_default();
                }
                GenericParam::Bounded { name, bounds } => {
                    self.current_fn_generics
                        .entry(name.clone())
                        .or_insert_with(|| bounds.clone());
                }
                GenericParam::Region(_) => {}
            }
        }
        for req in &req_methods {
            let found = im.methods.iter().find(|m| m.name == req.name);
            match found {
                None => {
                    if req.body.is_none() {
                        self.error(
                            codes::MISSING_TRAIT_METHOD,
                            im.span,
                            format!(
                                "`impl {trait_name}` is missing required method `{}`",
                                req.name
                            ),
                        );
                    }
                }
                Some(m) => {
                    if m.params.len() != req.params.len() {
                        self.error(
                            codes::TRAIT_SIGNATURE_MISMATCH,
                            m.span,
                            format!(
                                "method `{}` in `impl {trait_name}` has {} param(s), expected {}",
                                m.name,
                                m.params.len(),
                                req.params.len()
                            ),
                        );
                        continue;
                    }
                    for (idx, (mp, rp)) in m.params.iter().zip(req.params.iter()).enumerate() {
                        if mp.intent != rp.intent {
                            self.error(
                                codes::TRAIT_SIGNATURE_MISMATCH,
                                mp.span,
                                format!(
                                    "method `{}` param {} intent mismatch in `impl {trait_name}`",
                                    m.name,
                                    idx + 1
                                ),
                            );
                        }
                        if mp.name != "self" && rp.name != "self"
                            && let (Some(mt), Some(rt)) = (&mp.ty, &rp.ty) {
                                let mty = self.resolve_type(mt);
                                let raw_rty = self.resolve_type(rt);
                                let rty = expr::calls::subst_type_map(&raw_rty, &trait_subst);
                                if mty != Type::Unknown
                                    && rty != Type::Unknown
                                    && !mty.is_compatible_with(&rty)
                                {
                                    self.error(
                                        codes::TRAIT_SIGNATURE_MISMATCH,
                                        mp.span,
                                        format!(
                                            "method `{}` param {} type mismatch: expected `{rty}`, found `{mty}`",
                                            m.name,
                                            idx + 1
                                        ),
                                    );
                                }
                            }
                    }
                    let mret = m
                        .ret_type
                        .as_ref()
                        .map(|t| self.resolve_type(t))
                        .unwrap_or(Type::Unit);
                    let raw_rret = req
                        .ret_type
                        .as_ref()
                        .map(|t| self.resolve_type(t))
                        .unwrap_or(Type::Unit);
                    let rret = expr::calls::subst_type_map(&raw_rret, &trait_subst);
                    if mret != Type::Unknown && rret != Type::Unknown && !mret.is_compatible_with(&rret) {
                        self.error(
                            codes::TRAIT_SIGNATURE_MISMATCH,
                            m.span,
                            format!(
                                "method `{}` return type mismatch in `impl {trait_name}`: expected `{rret}`, found `{mret}`",
                                m.name
                            ),
                        );
                    }
                }
            }
        }
        self.current_fn_generics = prev_gens_for_trait;
    }

    fn push_impl_generics(&mut self, target: &TypeExpr) -> HashMap<String, Vec<String>> {
        let prev = self.current_fn_generics.clone();
        if let TypeExpr::Named { args, .. } = target {
            for arg in args {
                if let TypeArg::Type(TypeExpr::Named { name, args: inner }) = arg
                    && inner.is_empty()
                        && !matches!(
                            name.as_str(),
                            "bool"
                                | "char"
                                | "str"
                                | "String"
                                | "i8"
                                | "i16"
                                | "i32"
                                | "i64"
                                | "i128"
                                | "isize"
                                | "u8"
                                | "u16"
                                | "u32"
                                | "u64"
                                | "u128"
                                | "usize"
                                | "f16"
                                | "bf16"
                                | "f32"
                                | "f64"
                        )
                        && !self.env.structs.contains_key(name)
                        && !self.env.enums.contains_key(name)
                        && !self.env.type_aliases.contains_key(name)
                    {
                        self.current_fn_generics.entry(name.clone()).or_default();
                    }
            }
        }
        prev
    }

    fn collect_struct(&mut self, s: &StructDecl) {
        let has_region_param = s
            .generics
            .iter()
            .any(|g| matches!(g, GenericParam::Region(_)));
        let prev_gens = self.current_fn_generics.clone();
        let mut struct_generics = Vec::new();
        for g in &s.generics {
            match g {
                GenericParam::Type(n) => {
                    self.current_fn_generics.insert(n.clone(), Vec::new());
                    struct_generics.push(n.clone());
                }
                GenericParam::Bounded { name, bounds } => {
                    self.current_fn_generics.insert(name.clone(), bounds.clone());
                    struct_generics.push(name.clone());
                }
                GenericParam::Region(_) => {}
            }
        }
        let mut fields = HashMap::new();

        for f in &s.fields {
            let ty = self.resolve_type(&f.ty);
            if ty.is_view() && !has_region_param {
                let diag = self
                    .diag(
                        codes::MEMORY_ESCAPE,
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
                    );
                self.diagnostics.push(diag);
            }
            fields.insert(f.name.clone(), ty);
        }

        self.current_fn_generics = prev_gens;
        self.env.structs.insert(
            s.name.clone(),
            StructInfo {
                has_region_param,
                generics: struct_generics,
                fields,
            },
        );
    }

    fn build_fn_sig(&mut self, f: &FnDecl, is_extern: bool) -> FnSig {
        let mut generic_bounds: HashMap<String, Vec<String>> = HashMap::new();
        let mut generic_names: HashSet<String> = HashSet::new();
        let mut ordered_generic_names: Vec<String> = Vec::new();
        for g in &f.generics {
            match g {
                GenericParam::Type(n) => {
                    generic_names.insert(n.clone());
                    ordered_generic_names.push(n.clone());
                }
                GenericParam::Bounded { name, bounds } => {
                    generic_names.insert(name.clone());
                    ordered_generic_names.push(name.clone());
                    generic_bounds.insert(name.clone(), bounds.clone());
                }
                GenericParam::Region(_) => {}
            }
        }
        let fn_qual = self
            .current_impl_type
            .clone()
            .or_else(|| f.module_name.clone());
        if !ordered_generic_names.is_empty() {
            self.fn_generic_params
                .insert((fn_qual.clone(), f.name.clone()), ordered_generic_names);
        }
        let prev_gens = self.current_fn_generics.clone();
        for gname in &generic_names {
            self.current_fn_generics.insert(
                gname.clone(),
                generic_bounds.get(gname).cloned().unwrap_or_default(),
            );
        }

        let bounds_list: Vec<(String, Vec<String>)> = f
            .generics
            .iter()
            .filter_map(|g| match g {
                GenericParam::Bounded { name, bounds } if !bounds.is_empty() => {
                    Some((name.clone(), bounds.clone()))
                }
                _ => None,
            })
            .collect();
        if !bounds_list.is_empty() {
            self.fn_generic_bounds
                .insert((fn_qual, f.name.clone()), bounds_list);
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
                    .unwrap_or_else(|| {
                        if p.name == "self" {
                            self.resolve_impl_self_type()
                        } else {
                            Type::Unknown
                        }
                    }),
            })
            .collect();
        let ret = f
            .ret_type
            .as_ref()
            .map(|t| self.resolve_type(t))
            .unwrap_or(Type::Unit);

        let has_self = f.params.first().is_some_and(|p| p.name == "self");
        self.current_fn_generics = prev_gens;
        FnSig {
            target,
            is_extern,
            has_self,
            params,
            ret,
        }
    }

    fn check_fn(&mut self, f: &FnDecl) {
        let prev_gens = self.current_fn_generics.clone();
        for g in &f.generics {
            match g {
                GenericParam::Type(n) => {
                    self.current_fn_generics.insert(n.clone(), Vec::new());
                }
                GenericParam::Bounded { name, bounds } => {
                    self.current_fn_generics.insert(name.clone(), bounds.clone());
                }
                GenericParam::Region(_) => {}
            }
        }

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
                .unwrap_or_else(|| {
                    if p.name == "self" {
                        self.resolve_impl_self_type()
                    } else {
                        Type::Unknown
                    }
                });
            let region_origins = ty
                .view_region()
                .map(|r| vec![r.to_string()])
                .unwrap_or_default();
            self.env.define_var(
                p.name.clone(),
                VarInfo {
                    ty,
                    is_mut: p.intent == Intent::Mut,
                    is_param: true,
                    moved: false,
                    moved_places: HashSet::new(),
                    region_origins,
                    borrow_source: None,
                    scope_depth: depth,
                },
            );
        }

        let pre_contracts = self.env.snapshot_moved();
        for c in &f.contracts {
            if !c.is_ensures {
                let ty = self.check_expr(&c.expr, c.span);
                if ty != Type::Bool && ty != Type::Never && ty != Type::Unknown {
                    self.error(
                        codes::TYPE_MISMATCH,
                        c.span,
                        format!("contract condition must be `bool`, found `{ty}`"),
                    );
                }
                self.env.restore_moved(&pre_contracts);
            }
        }

        if let Some(body) = &f.body {
            if f.is_const {
                self.check_const_block(body);
            }
            self.check_block(body);
            let needs_return = self.current_ret != Type::Unit
                && self.current_ret != Type::Unknown
                && !matches!(&self.current_ret, Type::ErrorUnion { ok, .. } if **ok == Type::Unit);
            if needs_return && !Self::block_always_terminates(body) {
                self.error(
                    codes::TYPE_MISMATCH,
                    f.span,
                    format!(
                        "missing `return` on all control-flow paths in function returning `{}`",
                        self.current_ret
                    ),
                );
            }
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
                        is_param: false,
                        moved: false,
                        moved_places: HashSet::new(),
                        region_origins: Vec::new(),
                        borrow_source: None,
                        scope_depth: depth,
                    },
                );
                let ty = self.check_expr(&c.expr, c.span);
                self.env.pop_scope();
                if ty != Type::Bool && ty != Type::Never && ty != Type::Unknown {
                    self.error(
                        codes::TYPE_MISMATCH,
                        c.span,
                        format!("contract condition must be `bool`, found `{ty}`"),
                    );
                }
            }
        }

        self.env.pop_scope();

        self.current_target = prev_target;
        self.current_ret = prev_ret;
        self.current_fn_generics = prev_gens;
    }

    fn check_const_block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Unsafe { span, .. } => {
                    self.error(
                        codes::UNSAFE_REQUIRED,
                        *span,
                        "`unsafe` blocks are not allowed inside `const fn`",
                    );
                }
                Stmt::Region { span, .. } => {
                    self.error(
                        codes::TARGET_ISOLATION,
                        *span,
                        "`region` arenas are not allowed inside `const fn`",
                    );
                }
                Stmt::If {
                    then_block,
                    else_branch,
                    ..
                } => {
                    self.check_const_block(then_block);
                    if let Some(eb) = else_branch
                        && let Stmt::If { .. } = eb.as_ref() {
                            let b = Block {
                                stmts: vec![eb.as_ref().clone()],
                                span: block.span,
                            };
                            self.check_const_block(&b);
                        }
                }
                Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Loop { body, .. } => {
                    self.check_const_block(body);
                }
                _ => {}
            }
        }
    }

    fn fn_target(attrs: &[Attr]) -> Target {
        for a in attrs {
            if a.name == "gpu" {
                return Target::Gpu;
            }
        }
        Target::Cpu
    }

    pub(super) fn resolve_impl_self_type(&self) -> Type {
        self.current_impl_type
            .as_ref()
            .map(|n| {
                self.resolve_type(&TypeExpr::Named {
                    name: n.clone(),
                    args: self.current_impl_args.clone(),
                })
            })
            .unwrap_or(Type::Unknown)
    }

    pub(super) fn resolve_type(&self, ty: &TypeExpr) -> Type {
        match ty {
            TypeExpr::Unit => Type::Unit,
            TypeExpr::Never => Type::Never,
            TypeExpr::SelfType => self.resolve_impl_self_type(),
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
            TypeExpr::RawPtr { is_mut, inner } => Type::RawPtr {
                is_mut: *is_mut,
                inner: Box::new(self.resolve_type(inner)),
            },
            TypeExpr::Fn { params, ret } => Type::Fn {
                params: params.iter().map(|p| self.resolve_type(p)).collect(),
                ret: Box::new(self.resolve_type(ret)),
                is_unsafe: false,
            },
            TypeExpr::Named { name, args } => match name.as_str() {
                "bool" => Type::Bool,
                "char" => Type::Char,
                "str" => Type::Str,
                "String" => {
                    if self.env.structs.contains_key("String") {
                        Type::named_struct("String")
                    } else {
                        Type::String
                    }
                }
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
                "Slice" => Type::Slice(Box::new(
                    args.first()
                        .and_then(|a| match a {
                            TypeArg::Type(t) => Some(self.resolve_type(t)),
                            _ => None,
                        })
                        .unwrap_or(Type::Unknown),
                )),
                "MutSlice" => Type::MutSlice(Box::new(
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
                "Channel" => Type::Channel(Box::new(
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
                    if let Some(aliased) = self.env.type_aliases.get(other) {
                        aliased.clone()
                    } else if self.current_fn_generics.contains_key(other) {
                        Type::GenericParam(other.to_string())
                    } else if let Some(sinfo) = self.env.structs.get(other) {
                        let region_bound = if sinfo.has_region_param {
                            args.first().and_then(|a| match a {
                                TypeArg::Type(TypeExpr::Named { name: r, .. }) => Some(r.clone()),
                                _ => None,
                            })
                        } else {
                            None
                        };
                        let type_args = if sinfo.has_region_param {
                            Vec::new()
                        } else {
                            args.iter()
                                .filter_map(|a| match a {
                                    TypeArg::Type(t) => Some(self.resolve_type(t)),
                                    _ => None,
                                })
                                .collect()
                        };
                        Type::Struct {
                            name: other.to_string(),
                            region_bound,
                            type_args,
                        }
                    } else if self.env.enums.contains_key(other) {
                        Type::Enum(other.to_string())
                    } else {
                        Type::Unknown
                    }
                }
            },
        }
    }

    pub(super) fn is_type_send(&self, ty: &Type) -> bool {
        let mut visited = HashSet::new();
        self.is_type_send_rec(ty, &mut visited)
    }

    fn is_type_send_rec(&self, ty: &Type, visited: &mut HashSet<String>) -> bool {
        match ty {
            Type::RawPtr { .. } | Type::View { .. } | Type::MutSlice(_) | Type::Fn { .. } => false,
            Type::GenericParam(g) => self
                .current_fn_generics
                .get(g)
                .is_some_and(|bounds| bounds.iter().any(|b| b == "Send")),
            Type::Struct {
                name,
                region_bound,
                type_args,
            } => {
                if region_bound.is_some() {
                    return false;
                }
                if self.impl_traits.contains(&(name.clone(), "Send".to_string())) {
                    return true;
                }
                if !visited.insert(name.clone()) {
                    return true;
                }
                let ok = if let Some(info) = self.env.structs.get(name) {
                    info.fields.values().all(|ft| {
                        let concrete = ft.subst_generics(&info.generics, type_args);
                        self.is_type_send_rec(&concrete, visited)
                    })
                } else {
                    true
                };
                visited.remove(name);
                ok
            }
            Type::Tuple(items) => items.iter().all(|t| self.is_type_send_rec(t, visited)),
            Type::Array(inner) | Type::Slice(inner) | Type::Option(inner) => {
                self.is_type_send_rec(inner, visited)
            }
            Type::ErrorUnion { ok, err } => {
                self.is_type_send_rec(ok, visited) && self.is_type_send_rec(err, visited)
            }
            _ => true,
        }
    }

    #[allow(dead_code)]
    pub(super) fn is_type_sync(&self, ty: &Type) -> bool {
        match ty {
            Type::RawPtr { .. } | Type::View { .. } | Type::MutSlice(_) | Type::Fn { .. } => false,
            Type::GenericParam(g) => self
                .current_fn_generics
                .get(g)
                .is_some_and(|bounds| bounds.iter().any(|b| b == "Sync")),
            Type::Struct { name, .. } if self.impl_traits.contains(&(name.clone(), "Sync".to_string())) => {
                true
            }
            _ => self.is_type_send(ty),
        }
    }

    pub(super) fn needs_drop(&self, ty: &Type) -> bool {
        let mut visited = HashSet::new();
        self.needs_drop_rec(ty, &mut visited)
    }

    fn needs_drop_rec(&self, ty: &Type, visited: &mut HashSet<String>) -> bool {
        match ty {
            Type::Struct { name, type_args, .. } => {
                if matches!(
                    name.as_str(),
                    "String" | "Vec" | "VecDeque" | "HashMap" | "HashSet" | "BinaryHeap"
                ) || self.impl_traits.contains(&(name.clone(), "Drop".to_string()))
                {
                    return true;
                }
                if !visited.insert(name.clone()) {
                    return false;
                }
                if let Some(sinfo) = self.env.structs.get(name) {
                    let subst: HashMap<String, Type> = sinfo
                        .generics
                        .iter()
                        .zip(type_args.iter())
                        .map(|(g, a)| (g.clone(), a.clone()))
                        .collect();
                    return sinfo.fields.values().any(|fty| {
                        let resolved = expr::calls::subst_type_map(fty, &subst);
                        self.needs_drop_rec(&resolved, visited)
                    });
                }
                false
            }
            Type::Enum(name) => {
                if self.impl_traits.contains(&(name.clone(), "Drop".to_string())) {
                    return true;
                }
                if !visited.insert(name.clone()) {
                    return false;
                }
                if let Some(einfo) = self.env.enums.get(name) {
                    return einfo
                        .variants
                        .values()
                        .flatten()
                        .any(|pty| self.needs_drop_rec(pty, visited));
                }
                false
            }
            Type::Channel(_) => true,
            Type::Array(inner) | Type::Option(inner) => self.needs_drop_rec(inner, visited),
            Type::Tuple(items) => items.iter().any(|t| self.needs_drop_rec(t, visited)),
            Type::ErrorUnion { ok, err } => {
                self.needs_drop_rec(ok, visited) || self.needs_drop_rec(err, visited)
            }
            _ => false,
        }
    }

    pub(super) fn is_type_copy(&self, ty: &Type) -> bool {
        if ty.is_copy() {
            return true;
        }
        match ty {
            Type::Struct { name, .. } | Type::Enum(name) => {
                self.impl_traits.contains(&(name.clone(), "Copy".to_string()))
            }
            _ => false,
        }
    }

    pub(super) fn diag(&self, dc: DiagCode, span: Span, message: impl Into<String>) -> Diagnostic {
        Diagnostic::from_code(dc, self.file, span, message)
    }

    pub(super) fn error(&mut self, dc: DiagCode, span: Span, message: impl Into<String>) {
        self.diagnostics.push(self.diag(dc, span, message));
    }
}
