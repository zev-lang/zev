use std::collections::{HashMap, HashSet, VecDeque};

use zev_syntax::ast::*;

#[derive(Clone)]
enum WorkItem {
    Fn(String, Vec<TypeExpr>),
    Struct(String, Vec<TypeExpr>),
    Enum(String, Vec<TypeExpr>),
}

pub fn monomorphize(prog: &Program) -> Program {
    let mut m = Monomorphizer::new(prog);
    m.run(prog)
}

struct Monomorphizer {
    generic_fns: HashMap<String, FnDecl>,
    generic_structs: HashMap<String, StructDecl>,
    generic_enums: HashMap<String, EnumDecl>,
    generic_impls: HashMap<String, Vec<ImplDecl>>,

    instantiated_fns: HashSet<String>,
    instantiated_types: HashSet<String>,
    queue: VecDeque<WorkItem>,
    extra_items: Vec<Item>,
    fn_ret_types: HashMap<String, TypeExpr>,
    struct_fields: HashMap<(String, String), TypeExpr>,
    var_types: HashMap<String, TypeExpr>,
    current_impl_type: Option<String>,
}

impl Monomorphizer {
    fn new(prog: &Program) -> Self {
        let mut generic_fns = HashMap::new();
        let mut generic_structs = HashMap::new();
        let mut generic_enums = HashMap::new();
        let mut generic_impls: HashMap<String, Vec<ImplDecl>> = HashMap::new();

        let mut fn_ret_types = HashMap::new();
        let mut struct_fields = HashMap::new();

        for item in &prog.items {
            match item {
                Item::Fn(f) if has_type_generics(&f.generics) => {
                    generic_fns.insert(f.name.clone(), f.clone());
                }
                Item::Fn(f) => {
                    if let Some(ret) = &f.ret_type {
                        fn_ret_types.insert(f.name.clone(), ret.clone());
                    }
                }
                Item::ExternBlock { fns, .. } => {
                    for f in fns {
                        if let Some(ret) = &f.ret_type {
                            fn_ret_types.insert(f.name.clone(), ret.clone());
                        }
                    }
                }
                Item::Struct(s) if has_type_generics(&s.generics) => {
                    generic_structs.insert(s.name.clone(), s.clone());
                }
                Item::Struct(s) => {
                    for f in &s.fields {
                        struct_fields.insert((s.name.clone(), f.name.clone()), f.ty.clone());
                    }
                }
                Item::Enum(e) if has_type_generics(&e.generics) => {
                    generic_enums.insert(e.name.clone(), e.clone());
                }
                _ => {}
            }
        }

        for item in &prog.items {
            if let Item::Impl(im) = item {
                if let TypeExpr::Named { name, args } = &im.target {
                    if !args.is_empty()
                        && (generic_structs.contains_key(name) || generic_enums.contains_key(name))
                    {
                        generic_impls
                            .entry(name.clone())
                            .or_default()
                            .push(im.clone());
                    }
                }
            }
        }

        Self {
            generic_fns,
            generic_structs,
            generic_enums,
            generic_impls,
            instantiated_fns: HashSet::new(),
            instantiated_types: HashSet::new(),
            queue: VecDeque::new(),
            extra_items: Vec::new(),
            fn_ret_types,
            struct_fields,
            var_types: HashMap::new(),
            current_impl_type: None,
        }
    }

    fn run(&mut self, prog: &Program) -> Program {
        let mut base_items = Vec::new();
        for item in &prog.items {
            match item {
                Item::Fn(f) if has_type_generics(&f.generics) => continue,
                Item::Struct(s) if has_type_generics(&s.generics) => continue,
                Item::Enum(e) if has_type_generics(&e.generics) => continue,
                Item::Impl(im) if self.is_generic_impl(im) => continue,
                other => {
                    let mut cloned = other.clone();
                    self.rewrite_item(&mut cloned);
                    base_items.push(cloned);
                }
            }
        }

        while let Some(work) = self.queue.pop_front() {
            match work {
                WorkItem::Fn(name, concrete_args) => {
                    self.instantiate_fn(&name, &concrete_args);
                }
                WorkItem::Struct(name, concrete_args) => {
                    self.instantiate_struct(&name, &concrete_args);
                }
                WorkItem::Enum(name, concrete_args) => {
                    self.instantiate_enum(&name, &concrete_args);
                }
            }
        }

        base_items.extend(std::mem::take(&mut self.extra_items));
        Program {
            module: prog.module.clone(),
            uses: prog.uses.clone(),
            items: base_items,
            comments: prog.comments.clone(),
        }
    }

    fn is_generic_impl(&self, im: &ImplDecl) -> bool {
        if let TypeExpr::Named { name, args } = &im.target {
            !args.is_empty()
                && (self.generic_structs.contains_key(name)
                    || self.generic_enums.contains_key(name))
        } else {
            false
        }
    }

    fn enqueue_type(&mut self, name: &str, args: &[TypeExpr]) -> Option<String> {
        if self.generic_structs.contains_key(name) {
            let mangled = mangle_type_name(name, args);
            if self.instantiated_types.insert(mangled.clone()) {
                self.queue
                    .push_back(WorkItem::Struct(name.to_string(), args.to_vec()));
            }
            Some(mangled)
        } else if self.generic_enums.contains_key(name) {
            let mangled = mangle_type_name(name, args);
            if self.instantiated_types.insert(mangled.clone()) {
                self.queue
                    .push_back(WorkItem::Enum(name.to_string(), args.to_vec()));
            }
            Some(mangled)
        } else {
            None
        }
    }

    fn enqueue_fn(&mut self, name: &str, args: &[TypeExpr]) -> Option<String> {
        if self.generic_fns.contains_key(name) {
            let mangled = mangle_type_name(name, args);
            if self.instantiated_fns.insert(mangled.clone()) {
                self.queue
                    .push_back(WorkItem::Fn(name.to_string(), args.to_vec()));
            }
            Some(mangled)
        } else {
            None
        }
    }

    fn instantiate_fn(&mut self, name: &str, concrete_args: &[TypeExpr]) {
        let Some(tpl) = self.generic_fns.get(name).cloned() else {
            return;
        };
        let subst = build_subst(&tpl.generics, concrete_args);
        let mangled = mangle_type_name(name, concrete_args);
        let mut specialized = subst_fn(&tpl, &subst);
        specialized.name = mangled;
        specialized.generics.clear();
        self.rewrite_fn(&mut specialized);
        self.extra_items.push(Item::Fn(specialized));
    }

    fn instantiate_struct(&mut self, name: &str, concrete_args: &[TypeExpr]) {
        let Some(tpl) = self.generic_structs.get(name).cloned() else {
            return;
        };
        let subst = build_subst(&tpl.generics, concrete_args);
        let mangled = mangle_type_name(name, concrete_args);
        let mut specialized = StructDecl {
            attrs: tpl.attrs,
            is_pub: tpl.is_pub,
            name: mangled.clone(),
            generics: Vec::new(),
            fields: tpl
                .fields
                .into_iter()
                .map(|mut f| {
                    f.ty = subst_type(&f.ty, &subst);
                    self.rewrite_type(&mut f.ty);
                    f
                })
                .collect(),
            tuple_fields: tpl
                .tuple_fields
                .into_iter()
                .map(|t| {
                    let mut t2 = subst_type(&t, &subst);
                    self.rewrite_type(&mut t2);
                    t2
                })
                .collect(),
            span: tpl.span,
        };
        for f in &mut specialized.fields {
            self.rewrite_type(&mut f.ty);
        }
        self.extra_items.push(Item::Struct(specialized));
        self.instantiate_impls(name, &mangled, concrete_args);
    }

    fn instantiate_enum(&mut self, name: &str, concrete_args: &[TypeExpr]) {
        let Some(tpl) = self.generic_enums.get(name).cloned() else {
            return;
        };
        let subst = build_subst(&tpl.generics, concrete_args);
        let mangled = mangle_type_name(name, concrete_args);
        let variants = tpl
            .variants
            .into_iter()
            .map(|mut v| {
                for (_, ty) in &mut v.payload {
                    *ty = subst_type(ty, &subst);
                    self.rewrite_type(ty);
                }
                v
            })
            .collect();
        self.extra_items.push(Item::Enum(EnumDecl {
            is_pub: tpl.is_pub,
            name: mangled.clone(),
            generics: Vec::new(),
            variants,
            span: tpl.span,
        }));
        self.instantiate_impls(name, &mangled, concrete_args);
    }

    fn instantiate_impls(&mut self, base_name: &str, mangled: &str, concrete_args: &[TypeExpr]) {
        let Some(impls) = self.generic_impls.get(base_name).cloned() else {
            return;
        };
        for im in impls {
            let mut subst = HashMap::new();
            if let TypeExpr::Named { args, .. } = &im.target {
                for (i, arg) in args.iter().enumerate() {
                    if let (TypeArg::Type(TypeExpr::Named { name: param_name, args: p_args }), Some(concrete)) =
                        (arg, concrete_args.get(i))
                    {
                        if p_args.is_empty() {
                            subst.insert(param_name.clone(), concrete.clone());
                        }
                    }
                }
            }
            let methods = im
                .methods
                .into_iter()
                .map(|m| {
                    let mut sm = subst_fn(&m, &subst);
                    self.rewrite_fn(&mut sm);
                    sm
                })
                .collect();
            self.extra_items.push(Item::Impl(ImplDecl {
                trait_name: im.trait_name,
                target: TypeExpr::Named {
                    name: mangled.to_string(),
                    args: Vec::new(),
                },
                methods,
                span: im.span,
            }));
        }
    }

    fn rewrite_item(&mut self, item: &mut Item) {
        match item {
            Item::Fn(f) => self.rewrite_fn(f),
            Item::Struct(s) => {
                for f in &mut s.fields {
                    self.rewrite_type(&mut f.ty);
                }
                for t in &mut s.tuple_fields {
                    self.rewrite_type(t);
                }
            }
            Item::Enum(e) => {
                for v in &mut e.variants {
                    for (_, ty) in &mut v.payload {
                        self.rewrite_type(ty);
                    }
                }
            }
            Item::Impl(im) => {
                self.rewrite_type(&mut im.target);
                let prev_impl = self.current_impl_type.take();
                if let TypeExpr::Named { name, .. } = &im.target {
                    self.current_impl_type = Some(name.clone());
                }
                for m in &mut im.methods {
                    self.rewrite_fn(m);
                }
                self.current_impl_type = prev_impl;
            }
            Item::Const { ty, value, .. } => {
                if let Some(t) = ty {
                    self.rewrite_type(t);
                }
                self.rewrite_expr(value);
            }
            Item::TypeAlias { ty, .. } => self.rewrite_type(ty),
            _ => {}
        }
    }

    fn rewrite_fn(&mut self, f: &mut FnDecl) {
        self.var_types.clear();
        for p in &mut f.params {
            if let Some(ty) = &mut p.ty {
                self.rewrite_type(ty);
                self.var_types.insert(p.name.clone(), ty.clone());
            } else if p.name == "self" {
                if let Some(tname) = &self.current_impl_type {
                    self.var_types.insert(
                        "self".to_string(),
                        TypeExpr::Named {
                            name: tname.clone(),
                            args: Vec::new(),
                        },
                    );
                }
            }
        }
        if let Some(ret) = &mut f.ret_type {
            self.rewrite_type(ret);
        }
        for c in &mut f.contracts {
            self.rewrite_expr(&mut c.expr);
        }
        if let Some(body) = &mut f.body {
            self.rewrite_block(body);
        }
    }

    fn rewrite_type(&mut self, ty: &mut TypeExpr) {
        match ty {
            TypeExpr::Named { name, args } => {
                let mut concrete_args = Vec::new();
                for a in args.iter_mut() {
                    if let TypeArg::Type(t) = a {
                        self.rewrite_type(t);
                        concrete_args.push(t.clone());
                    }
                }
                if !concrete_args.is_empty() && concrete_args.len() == args.len() {
                    if let Some(mangled) = self.enqueue_type(name, &concrete_args) {
                        *name = mangled;
                        args.clear();
                    }
                }
            }
            TypeExpr::View { inner, .. } | TypeExpr::RawPtr { inner, .. } => {
                self.rewrite_type(inner);
            }
            TypeExpr::Array { elem, len } => {
                self.rewrite_type(elem);
                self.rewrite_expr(len);
            }
            TypeExpr::ErrorUnion { ok, err } => {
                self.rewrite_type(ok);
                self.rewrite_type(err);
            }
            TypeExpr::Tuple(items) => {
                for t in items {
                    self.rewrite_type(t);
                }
            }
            TypeExpr::Fn { params, ret } => {
                for p in params {
                    self.rewrite_type(p);
                }
                self.rewrite_type(ret);
            }
            TypeExpr::Unit | TypeExpr::Never => {}
            TypeExpr::SelfType => {
                if let Some(tname) = &self.current_impl_type {
                    *ty = TypeExpr::Named {
                        name: tname.clone(),
                        args: Vec::new(),
                    };
                }
            }
        }
    }

    fn rewrite_block(&mut self, block: &mut Block) {
        for s in &mut block.stmts {
            self.rewrite_stmt(s);
        }
    }

    fn rewrite_stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Binding {
                pattern, ty, value, ..
            } => {
                if let Some(t) = ty {
                    self.rewrite_type(t);
                }
                self.rewrite_expr(value);
                if let Pattern::Ident(vname) = pattern {
                    if let Some(inferred) = ty.clone().or_else(|| self.infer_expr_type(value)) {
                        self.var_types.insert(vname.clone(), inferred);
                    }
                }
            }
            Stmt::Assign { target, value, .. } => {
                self.rewrite_expr(target);
                self.rewrite_expr(value);
            }
            Stmt::Return(Some(e), _) | Stmt::Defer(e, _) | Stmt::Expr(e, _) => {
                self.rewrite_expr(e);
            }
            Stmt::If {
                cond,
                then_block,
                else_branch,
                ..
            } => {
                self.rewrite_expr(cond);
                self.rewrite_block(then_block);
                if let Some(eb) = else_branch {
                    self.rewrite_stmt(eb);
                }
            }
            Stmt::For { iter, body, .. } => {
                self.rewrite_expr(iter);
                self.rewrite_block(body);
            }
            Stmt::While { cond, body, .. } => {
                self.rewrite_expr(cond);
                self.rewrite_block(body);
            }
            Stmt::Loop { body, .. } | Stmt::Unsafe { body, .. } => {
                self.rewrite_block(body);
            }
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                self.rewrite_expr(scrutinee);
                for arm in arms {
                    match &mut arm.body {
                        MatchBody::Expr(e) => self.rewrite_expr(e),
                        MatchBody::Block(b) => self.rewrite_block(b),
                    }
                }
            }
            Stmt::Region { init, body, .. } => {
                self.rewrite_expr(init);
                self.rewrite_block(body);
            }
            Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => {}
        }
    }

    fn rewrite_expr(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Tuple(items) | Expr::Array(items) => {
                for e in items {
                    self.rewrite_expr(e);
                }
            }
            Expr::StructLit { name, args, fields } => {
                let mut concrete_args = Vec::new();
                for a in args.iter_mut() {
                    if let TypeArg::Type(t) = a {
                        self.rewrite_type(t);
                        concrete_args.push(t.clone());
                    }
                }
                if !concrete_args.is_empty() && concrete_args.len() == args.len() {
                    if let Some(mangled) = self.enqueue_type(name, &concrete_args) {
                        *name = mangled;
                        args.clear();
                    }
                }
                for (_, val) in fields {
                    self.rewrite_expr(val);
                }
            }
            Expr::Closure {
                params, ret, body, ..
            } => {
                for p in params {
                    if let Some(t) = &mut p.ty {
                        self.rewrite_type(t);
                    }
                }
                if let Some(r) = ret {
                    self.rewrite_type(r);
                }
                self.rewrite_block(body);
            }
            Expr::Match { scrutinee, arms } => {
                self.rewrite_expr(scrutinee);
                for arm in arms {
                    match &mut arm.body {
                        MatchBody::Expr(e) => self.rewrite_expr(e),
                        MatchBody::Block(b) => self.rewrite_block(b),
                    }
                }
            }
            Expr::FString(parts) => {
                for p in parts {
                    if let FStringPart::Expr(e) = p {
                        self.rewrite_expr(e);
                    }
                }
            }
            Expr::If {
                cond,
                then_block,
                else_expr,
            } => {
                self.rewrite_expr(cond);
                self.rewrite_block(then_block);
                if let Some(el) = else_expr {
                    self.rewrite_expr(el);
                }
            }
            Expr::Block(b) => self.rewrite_block(b),
            Expr::Unary { expr: inner, .. } | Expr::Try(inner) => {
                self.rewrite_expr(inner);
            }
            Expr::Binary { left, right, .. } => {
                self.rewrite_expr(left);
                self.rewrite_expr(right);
            }
            Expr::Range { start, end, .. } => {
                self.rewrite_expr(start);
                self.rewrite_expr(end);
            }
            Expr::Cast { expr: inner, ty } => {
                self.rewrite_expr(inner);
                self.rewrite_type(ty);
            }
            Expr::Field { obj, .. } => {
                self.rewrite_expr(obj);
            }
            Expr::Index { obj, index } => {
                self.rewrite_expr(obj);
                self.rewrite_expr(index);
            }
            Expr::Call {
                callee,
                type_args,
                args,
            } => {
                for a in args.iter_mut() {
                    self.rewrite_expr(&mut a.value);
                }
                let mut concrete_args = Vec::new();
                for ta in type_args.iter_mut() {
                    if let TypeArg::Type(t) = ta {
                        self.rewrite_type(t);
                        concrete_args.push(t.clone());
                    }
                }
                if let Expr::Ident(fname) = callee.as_ref() {
                    if !concrete_args.is_empty() && concrete_args.len() == type_args.len() {
                        if let Some(mangled) = self.enqueue_fn(fname, &concrete_args) {
                            *callee = Box::new(Expr::Ident(mangled));
                            type_args.clear();
                            return;
                        }
                    } else if type_args.is_empty() && self.generic_fns.contains_key(fname) {
                        if let Some(inferred_args) = self.infer_call_type_args(fname, args) {
                            if let Some(mangled) = self.enqueue_fn(fname, &inferred_args) {
                                *callee = Box::new(Expr::Ident(mangled));
                                return;
                            }
                        }
                    }
                } else if let Expr::Field { obj, name: fname } = callee.as_ref() {
                    if let Expr::Ident(mod_name) = obj.as_ref() {
                        if !self.var_types.contains_key(mod_name)
                            && !self.generic_structs.contains_key(mod_name)
                            && !self.generic_enums.contains_key(mod_name)
                            && self.generic_fns.contains_key(fname)
                        {
                            if !concrete_args.is_empty() && concrete_args.len() == type_args.len() {
                                if let Some(mangled) = self.enqueue_fn(fname, &concrete_args) {
                                    *callee = Box::new(Expr::Ident(mangled));
                                    type_args.clear();
                                    return;
                                }
                            } else if type_args.is_empty() {
                                if let Some(inferred_args) = self.infer_call_type_args(fname, args) {
                                    if let Some(mangled) = self.enqueue_fn(fname, &inferred_args) {
                                        *callee = Box::new(Expr::Ident(mangled));
                                        return;
                                    }
                                }
                            }
                        }
                    }
                } else if let Expr::GenericRef { name: fname, args: ref_args } = callee.as_mut() {
                    let mut g_concrete = Vec::new();
                    for ta in ref_args.iter_mut() {
                        if let TypeArg::Type(t) = ta {
                            self.rewrite_type(t);
                            g_concrete.push(t.clone());
                        }
                    }
                    if !g_concrete.is_empty() && g_concrete.len() == ref_args.len() {
                        if let Some(mangled) = self.enqueue_fn(fname, &g_concrete) {
                            *callee = Box::new(Expr::Ident(mangled));
                            return;
                        }
                    }
                }
                self.rewrite_expr(callee);
            }
            Expr::GenericRef { name, args } => {
                let mut concrete_args = Vec::new();
                for a in args.iter_mut() {
                    if let TypeArg::Type(t) = a {
                        self.rewrite_type(t);
                        concrete_args.push(t.clone());
                    }
                }
                if !concrete_args.is_empty() && concrete_args.len() == args.len() {
                    if let Some(mangled) = self.enqueue_type(name, &concrete_args) {
                        *expr = Expr::Ident(mangled);
                    } else if let Some(mangled) = self.enqueue_fn(name, &concrete_args) {
                        *expr = Expr::Ident(mangled);
                    }
                }
            }
            _ => {}
        }
    }

    fn infer_call_type_args(&self, fname: &str, args: &[CallArg]) -> Option<Vec<TypeExpr>> {
        let tpl = self.generic_fns.get(fname)?;
        let type_param_names: Vec<String> = tpl
            .generics
            .iter()
            .filter_map(|g| g.type_name().map(str::to_string))
            .collect();
        if type_param_names.is_empty() {
            return None;
        }
        let param_set: HashSet<&str> = type_param_names.iter().map(|s| s.as_str()).collect();
        let mut resolved: HashMap<String, TypeExpr> = HashMap::new();

        for (p, a) in tpl.params.iter().zip(args.iter()) {
            if let Some(pty) = &p.ty {
                if let Some(aty) = self.infer_expr_type(&a.value) {
                    unify_type_param(pty, &aty, &param_set, &mut resolved);
                }
            }
        }

        let mut out = Vec::with_capacity(type_param_names.len());
        for name in &type_param_names {
            out.push(resolved.get(name)?.clone());
        }
        Some(out)
    }

    fn infer_expr_type(&self, expr: &Expr) -> Option<TypeExpr> {
        match expr {
            Expr::Int(_) => Some(TypeExpr::Named {
                name: "i32".to_string(),
                args: Vec::new(),
            }),
            Expr::Float(_) => Some(TypeExpr::Named {
                name: "f64".to_string(),
                args: Vec::new(),
            }),
            Expr::Bool(_) => Some(TypeExpr::Named {
                name: "bool".to_string(),
                args: Vec::new(),
            }),
            Expr::String(_) | Expr::FString(_) => Some(TypeExpr::Named {
                name: "str".to_string(),
                args: Vec::new(),
            }),
            Expr::Char(_) => Some(TypeExpr::Named {
                name: "char".to_string(),
                args: Vec::new(),
            }),
            Expr::Ident(n) => self.var_types.get(n).cloned(),
            Expr::SelfVal => self.var_types.get("self").cloned().or_else(|| {
                self.current_impl_type.as_ref().map(|t| TypeExpr::Named {
                    name: t.clone(),
                    args: Vec::new(),
                })
            }),
            Expr::StructLit { name, args, .. } => Some(TypeExpr::Named {
                name: name.clone(),
                args: args.clone(),
            }),
            Expr::Cast { ty, .. } => Some(ty.clone()),
            Expr::Field { obj, name } => {
                if let Some(TypeExpr::Named { name: sname, .. }) = self.infer_expr_type(obj) {
                    return self.struct_fields.get(&(sname, name.clone())).cloned();
                }
                None
            }
            Expr::Call { callee, .. } => {
                if let Expr::Ident(fname) = callee.as_ref() {
                    self.fn_ret_types.get(fname).cloned()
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
                    self.infer_expr_type(left)
                        .or_else(|| self.infer_expr_type(right))
                }
            }
            _ => None,
        }
    }
}

fn unify_type_param(
    pattern: &TypeExpr,
    concrete: &TypeExpr,
    params: &HashSet<&str>,
    resolved: &mut HashMap<String, TypeExpr>,
) {
    match (pattern, concrete) {
        (TypeExpr::Named { name, args }, _) if args.is_empty() && params.contains(name.as_str()) => {
            resolved.entry(name.clone()).or_insert_with(|| concrete.clone());
        }
        (
            TypeExpr::Named { name: pn, args: pa },
            TypeExpr::Named { name: cn, args: ca },
        ) if pn == cn && pa.len() == ca.len() => {
            for (a, b) in pa.iter().zip(ca.iter()) {
                if let (TypeArg::Type(ta), TypeArg::Type(tb)) = (a, b) {
                    unify_type_param(ta, tb, params, resolved);
                }
            }
        }
        (TypeExpr::View { inner: pi, .. }, TypeExpr::View { inner: ci, .. })
        | (TypeExpr::RawPtr { inner: pi, .. }, TypeExpr::RawPtr { inner: ci, .. })
        | (TypeExpr::Array { elem: pi, .. }, TypeExpr::Array { elem: ci, .. }) => {
            unify_type_param(pi, ci, params, resolved);
        }
        (
            TypeExpr::ErrorUnion { ok: po, err: pe },
            TypeExpr::ErrorUnion { ok: co, err: ce },
        ) => {
            unify_type_param(po, co, params, resolved);
            unify_type_param(pe, ce, params, resolved);
        }
        (TypeExpr::Tuple(ps), TypeExpr::Tuple(cs)) if ps.len() == cs.len() => {
            for (p, c) in ps.iter().zip(cs.iter()) {
                unify_type_param(p, c, params, resolved);
            }
        }
        _ => {}
    }
}

fn has_type_generics(generics: &[GenericParam]) -> bool {
    generics.iter().any(|g| g.type_name().is_some())
}

fn build_subst(generics: &[GenericParam], concrete: &[TypeExpr]) -> HashMap<String, TypeExpr> {
    let mut map = HashMap::new();
    let mut idx = 0;
    for g in generics {
        if let Some(name) = g.type_name() {
            if let Some(ty) = concrete.get(idx) {
                map.insert(name.to_string(), ty.clone());
            }
            idx += 1;
        }
    }
    map
}

pub(crate) fn mangle_type_name(base: &str, args: &[TypeExpr]) -> String {
    let mut out = base.to_string();
    for arg in args {
        out.push_str("__");
        out.push_str(&mangle_type(arg));
    }
    out
}

fn mangle_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Unit => "unit".to_string(),
        TypeExpr::Never => "never".to_string(),
        TypeExpr::SelfType => "Self".to_string(),
        TypeExpr::Named { name, args } => {
            if args.is_empty() {
                sanitize_ident(name)
            } else {
                let mut s = sanitize_ident(name);
                for a in args {
                    s.push('_');
                    match a {
                        TypeArg::Type(t) => s.push_str(&mangle_type(t)),
                        TypeArg::Int(n) => s.push_str(&sanitize_ident(n)),
                    }
                }
                s
            }
        }
        TypeExpr::View { inner, .. } => format!("view_{}", mangle_type(inner)),
        TypeExpr::RawPtr { is_mut, inner } => {
            if *is_mut {
                format!("ptr_mut_{}", mangle_type(inner))
            } else {
                format!("ptr_{}", mangle_type(inner))
            }
        }
        TypeExpr::Array { elem, len } => {
            let lstr = match len.as_ref() {
                Expr::Int(n) => sanitize_ident(n),
                _ => "dyn".to_string(),
            };
            format!("arr_{lstr}_{}", mangle_type(elem))
        }
        TypeExpr::ErrorUnion { ok, err } => {
            format!("res_{}_{}", mangle_type(ok), mangle_type(err))
        }
        TypeExpr::Tuple(items) => {
            let parts: Vec<String> = items.iter().map(mangle_type).collect();
            format!("tup_{}", parts.join("_"))
        }
        TypeExpr::Fn { params, ret } => {
            let parts: Vec<String> = params.iter().map(mangle_type).collect();
            format!("fn_{}_r_{}", parts.join("_"), mangle_type(ret))
        }
    }
}

fn sanitize_ident(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '_' {
            out.push_str("_u");
        } else if c.is_ascii_alphanumeric() {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    out
}

fn subst_type(ty: &TypeExpr, subst: &HashMap<String, TypeExpr>) -> TypeExpr {
    match ty {
        TypeExpr::Named { name, args } => {
            if args.is_empty() {
                if let Some(rep) = subst.get(name) {
                    return rep.clone();
                }
            }
            TypeExpr::Named {
                name: name.clone(),
                args: args
                    .iter()
                    .map(|a| match a {
                        TypeArg::Type(t) => TypeArg::Type(subst_type(t, subst)),
                        TypeArg::Int(n) => TypeArg::Int(n.clone()),
                    })
                    .collect(),
            }
        }
        TypeExpr::View { region, inner } => TypeExpr::View {
            region: region.clone(),
            inner: Box::new(subst_type(inner, subst)),
        },
        TypeExpr::RawPtr { is_mut, inner } => TypeExpr::RawPtr {
            is_mut: *is_mut,
            inner: Box::new(subst_type(inner, subst)),
        },
        TypeExpr::Array { elem, len } => TypeExpr::Array {
            elem: Box::new(subst_type(elem, subst)),
            len: Box::new(subst_expr(len, subst)),
        },
        TypeExpr::ErrorUnion { ok, err } => TypeExpr::ErrorUnion {
            ok: Box::new(subst_type(ok, subst)),
            err: Box::new(subst_type(err, subst)),
        },
        TypeExpr::Tuple(items) => {
            TypeExpr::Tuple(items.iter().map(|t| subst_type(t, subst)).collect())
        }
        TypeExpr::Fn { params, ret } => TypeExpr::Fn {
            params: params.iter().map(|p| subst_type(p, subst)).collect(),
            ret: Box::new(subst_type(ret, subst)),
        },
        other => other.clone(),
    }
}

fn subst_fn(f: &FnDecl, subst: &HashMap<String, TypeExpr>) -> FnDecl {
    FnDecl {
        attrs: f.attrs.clone(),
        is_pub: f.is_pub,
        is_const: f.is_const,
        module_name: f.module_name.clone(),
        name: f.name.clone(),
        generics: f.generics.clone(),
        params: f
            .params
            .iter()
            .map(|p| Param {
                intent: p.intent,
                name: p.name.clone(),
                ty: p.ty.as_ref().map(|t| subst_type(t, subst)),
                span: p.span,
            })
            .collect(),
        ret_type: f.ret_type.as_ref().map(|t| subst_type(t, subst)),
        contracts: f
            .contracts
            .iter()
            .map(|c| Contract {
                is_ensures: c.is_ensures,
                expr: subst_expr(&c.expr, subst),
                span: c.span,
            })
            .collect(),
        body: f.body.as_ref().map(|b| subst_block(b, subst)),
        span: f.span,
    }
}

fn subst_block(b: &Block, subst: &HashMap<String, TypeExpr>) -> Block {
    Block {
        stmts: b.stmts.iter().map(|s| subst_stmt(s, subst)).collect(),
        span: b.span,
    }
}

fn subst_stmt(s: &Stmt, subst: &HashMap<String, TypeExpr>) -> Stmt {
    match s {
        Stmt::Binding {
            is_var,
            is_const,
            pattern,
            ty,
            value,
            span,
        } => Stmt::Binding {
            is_var: *is_var,
            is_const: *is_const,
            pattern: pattern.clone(),
            ty: ty.as_ref().map(|t| subst_type(t, subst)),
            value: subst_expr(value, subst),
            span: *span,
        },
        Stmt::Assign {
            target,
            op,
            value,
            span,
        } => Stmt::Assign {
            target: subst_expr(target, subst),
            op: op.clone(),
            value: subst_expr(value, subst),
            span: *span,
        },
        Stmt::Return(e, span) => Stmt::Return(e.as_ref().map(|x| subst_expr(x, subst)), *span),
        Stmt::Defer(e, span) => Stmt::Defer(subst_expr(e, subst), *span),
        Stmt::If {
            cond,
            then_block,
            else_branch,
            span,
        } => Stmt::If {
            cond: subst_expr(cond, subst),
            then_block: subst_block(then_block, subst),
            else_branch: else_branch
                .as_ref()
                .map(|eb| Box::new(subst_stmt(eb, subst))),
            span: *span,
        },
        Stmt::For {
            var_name,
            iter,
            body,
            span,
        } => Stmt::For {
            var_name: var_name.clone(),
            iter: subst_expr(iter, subst),
            body: subst_block(body, subst),
            span: *span,
        },
        Stmt::While { cond, body, span } => Stmt::While {
            cond: subst_expr(cond, subst),
            body: subst_block(body, subst),
            span: *span,
        },
        Stmt::Loop { body, span } => Stmt::Loop {
            body: subst_block(body, subst),
            span: *span,
        },
        Stmt::Match {
            scrutinee,
            arms,
            span,
        } => Stmt::Match {
            scrutinee: subst_expr(scrutinee, subst),
            arms: arms
                .iter()
                .map(|a| MatchArm {
                    pattern: a.pattern.clone(),
                    body: match &a.body {
                        MatchBody::Expr(e) => MatchBody::Expr(subst_expr(e, subst)),
                        MatchBody::Block(b) => MatchBody::Block(subst_block(b, subst)),
                    },
                    span: a.span,
                })
                .collect(),
            span: *span,
        },
        Stmt::Region {
            name,
            init,
            body,
            span,
        } => Stmt::Region {
            name: name.clone(),
            init: subst_expr(init, subst),
            body: subst_block(body, subst),
            span: *span,
        },
        Stmt::Unsafe { body, span } => Stmt::Unsafe {
            body: subst_block(body, subst),
            span: *span,
        },
        Stmt::Expr(e, span) => Stmt::Expr(subst_expr(e, subst), *span),
        Stmt::Break(_) | Stmt::Continue(_) => s.clone(),
    }
}

fn subst_expr(e: &Expr, subst: &HashMap<String, TypeExpr>) -> Expr {
    match e {
        Expr::Tuple(items) => Expr::Tuple(items.iter().map(|x| subst_expr(x, subst)).collect()),
        Expr::Array(items) => Expr::Array(items.iter().map(|x| subst_expr(x, subst)).collect()),
        Expr::StructLit { name, args, fields } => Expr::StructLit {
            name: name.clone(),
            args: args
                .iter()
                .map(|a| match a {
                    TypeArg::Type(t) => TypeArg::Type(subst_type(t, subst)),
                    TypeArg::Int(n) => TypeArg::Int(n.clone()),
                })
                .collect(),
            fields: fields
                .iter()
                .map(|(k, v)| (k.clone(), subst_expr(v, subst)))
                .collect(),
        },
        Expr::Closure { params, ret, body } => Expr::Closure {
            params: params
                .iter()
                .map(|p| Param {
                    intent: p.intent,
                    name: p.name.clone(),
                    ty: p.ty.as_ref().map(|t| subst_type(t, subst)),
                    span: p.span,
                })
                .collect(),
            ret: ret.as_ref().map(|r| subst_type(r, subst)),
            body: subst_block(body, subst),
        },
        Expr::Match { scrutinee, arms } => Expr::Match {
            scrutinee: Box::new(subst_expr(scrutinee, subst)),
            arms: arms
                .iter()
                .map(|a| MatchArm {
                    pattern: a.pattern.clone(),
                    body: match &a.body {
                        MatchBody::Expr(ex) => MatchBody::Expr(subst_expr(ex, subst)),
                        MatchBody::Block(b) => MatchBody::Block(subst_block(b, subst)),
                    },
                    span: a.span,
                })
                .collect(),
        },
        Expr::FString(parts) => Expr::FString(
            parts
                .iter()
                .map(|p| match p {
                    FStringPart::Literal(s) => FStringPart::Literal(s.clone()),
                    FStringPart::Expr(e) => FStringPart::Expr(subst_expr(e, subst)),
                })
                .collect(),
        ),
        Expr::If {
            cond,
            then_block,
            else_expr,
        } => Expr::If {
            cond: Box::new(subst_expr(cond, subst)),
            then_block: subst_block(then_block, subst),
            else_expr: else_expr.as_ref().map(|el| Box::new(subst_expr(el, subst))),
        },
        Expr::Block(b) => Expr::Block(subst_block(b, subst)),
        Expr::Unary { op, expr } => Expr::Unary {
            op: op.clone(),
            expr: Box::new(subst_expr(expr, subst)),
        },
        Expr::Binary { left, op, right } => Expr::Binary {
            left: Box::new(subst_expr(left, subst)),
            op: op.clone(),
            right: Box::new(subst_expr(right, subst)),
        },
        Expr::Range {
            start,
            end,
            inclusive,
        } => Expr::Range {
            start: Box::new(subst_expr(start, subst)),
            end: Box::new(subst_expr(end, subst)),
            inclusive: *inclusive,
        },
        Expr::Cast { expr, ty } => Expr::Cast {
            expr: Box::new(subst_expr(expr, subst)),
            ty: subst_type(ty, subst),
        },
        Expr::Try(inner) => Expr::Try(Box::new(subst_expr(inner, subst))),
        Expr::Field { obj, name } => Expr::Field {
            obj: Box::new(subst_expr(obj, subst)),
            name: name.clone(),
        },
        Expr::Index { obj, index } => Expr::Index {
            obj: Box::new(subst_expr(obj, subst)),
            index: Box::new(subst_expr(index, subst)),
        },
        Expr::Call {
            callee,
            type_args,
            args,
        } => Expr::Call {
            callee: Box::new(subst_expr(callee, subst)),
            type_args: type_args
                .iter()
                .map(|a| match a {
                    TypeArg::Type(t) => TypeArg::Type(subst_type(t, subst)),
                    TypeArg::Int(n) => TypeArg::Int(n.clone()),
                })
                .collect(),
            args: args
                .iter()
                .map(|a| CallArg {
                    label: a.label.clone(),
                    intent: a.intent,
                    value: subst_expr(&a.value, subst),
                })
                .collect(),
        },
        Expr::GenericRef { name, args } => Expr::GenericRef {
            name: name.clone(),
            args: args
                .iter()
                .map(|a| match a {
                    TypeArg::Type(t) => TypeArg::Type(subst_type(t, subst)),
                    TypeArg::Int(n) => TypeArg::Int(n.clone()),
                })
                .collect(),
        },
        other => other.clone(),
    }
}
