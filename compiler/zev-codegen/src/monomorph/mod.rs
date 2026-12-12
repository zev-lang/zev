mod subst;

pub(crate) use subst::mangle_type_name;
use subst::{build_subst, has_type_generics, subst_fn, subst_type, unify_type_param};

use std::collections::{HashMap, HashSet, VecDeque};

use zev_syntax::ast::*;

#[derive(Clone)]
enum WorkItem {
    Fn(String, Vec<TypeExpr>),
    Struct(String, Vec<TypeExpr>),
    Enum(String, Vec<TypeExpr>),
    Method(String, String, Vec<TypeExpr>),
}

pub fn has_generics(prog: &Program) -> bool {
    prog.items.iter().any(|item| match item {
        Item::Fn(f) => has_type_generics(&f.generics),
        Item::Struct(s) => has_type_generics(&s.generics),
        Item::Enum(e) => has_type_generics(&e.generics),
        Item::Impl(im) => {
            matches!(&im.target, TypeExpr::Named { args, .. } if !args.is_empty())
                || im.methods.iter().any(|m| has_type_generics(&m.generics))
        }
        _ => false,
    })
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
    generic_methods: HashMap<(String, String), FnDecl>,

    instantiated_fns: HashSet<String>,
    instantiated_types: HashSet<String>,
    instantiated_methods: HashSet<(String, String)>,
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
        let mut generic_methods: HashMap<(String, String), FnDecl> = HashMap::new();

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
            if let Item::Impl(im) = item
                && let TypeExpr::Named { name, args } = &im.target
            {
                if !args.is_empty()
                    && (generic_structs.contains_key(name) || generic_enums.contains_key(name))
                {
                    generic_impls
                        .entry(name.clone())
                        .or_default()
                        .push(im.clone());
                } else {
                    for m in &im.methods {
                        if has_type_generics(&m.generics) {
                            generic_methods.insert((name.clone(), m.name.clone()), m.clone());
                        }
                    }
                }
            }
        }

        Self {
            generic_fns,
            generic_structs,
            generic_enums,
            generic_impls,
            generic_methods,
            instantiated_fns: HashSet::new(),
            instantiated_types: HashSet::new(),
            instantiated_methods: HashSet::new(),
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
                Item::Impl(im) => {
                    let mut cloned = im.clone();
                    cloned.methods.retain(|m| !has_type_generics(&m.generics));
                    let mut item_cloned = Item::Impl(cloned);
                    self.rewrite_item(&mut item_cloned);
                    base_items.push(item_cloned);
                }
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
                WorkItem::Method(owner, method, concrete_args) => {
                    self.instantiate_method(&owner, &method, &concrete_args);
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
                    if let (
                        TypeArg::Type(TypeExpr::Named {
                            name: param_name,
                            args: p_args,
                        }),
                        Some(concrete),
                    ) = (arg, concrete_args.get(i))
                        && p_args.is_empty()
                    {
                        subst.insert(param_name.clone(), concrete.clone());
                    }
                }
            }
            let prev_impl = self.current_impl_type.replace(mangled.to_string());
            let mut methods = Vec::new();
            for m in im.methods {
                let mut sm = subst_fn(&m, &subst);
                if has_type_generics(&sm.generics) {
                    self.generic_methods
                        .insert((mangled.to_string(), sm.name.clone()), sm);
                } else {
                    self.rewrite_fn(&mut sm);
                    methods.push(sm);
                }
            }
            self.current_impl_type = prev_impl;
            self.extra_items.push(Item::Impl(ImplDecl {
                trait_name: im.trait_name,
                trait_args: im
                    .trait_args
                    .into_iter()
                    .map(|a| match a {
                        TypeArg::Type(t) => TypeArg::Type(subst_type(&t, &subst)),
                        other => other,
                    })
                    .collect(),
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

    fn has_generic_impl_method(&self, owner: &str, method: &str) -> bool {
        if self
            .generic_methods
            .contains_key(&(owner.to_string(), method.to_string()))
        {
            return true;
        }
        if let Some((base, _)) = owner.split_once("__")
            && let Some(impls) = self.generic_impls.get(base)
        {
            return impls.iter().any(|im| {
                im.methods
                    .iter()
                    .any(|m| m.name == method && has_type_generics(&m.generics))
            });
        }
        false
    }

    fn enqueue_method(
        &mut self,
        owner: &str,
        method: &str,
        concrete_args: &[TypeExpr],
    ) -> Option<String> {
        if !self.has_generic_impl_method(owner, method) {
            return None;
        }
        let mangled = mangle_type_name(method, concrete_args);
        if self
            .instantiated_methods
            .insert((owner.to_string(), mangled.clone()))
        {
            self.queue.push_back(WorkItem::Method(
                owner.to_string(),
                method.to_string(),
                concrete_args.to_vec(),
            ));
        }
        Some(mangled)
    }

    fn instantiate_method(&mut self, owner: &str, method: &str, concrete_args: &[TypeExpr]) {
        let Some(tpl) = self
            .generic_methods
            .get(&(owner.to_string(), method.to_string()))
            .cloned()
        else {
            return;
        };
        let subst = build_subst(&tpl.generics, concrete_args);
        let mut specialized = subst_fn(&tpl, &subst);
        specialized.name = mangle_type_name(method, concrete_args);
        specialized.generics.clear();
        let prev_impl = self.current_impl_type.replace(owner.to_string());
        self.rewrite_fn(&mut specialized);
        self.current_impl_type = prev_impl;
        self.extra_items.push(Item::Impl(ImplDecl {
            trait_name: None,
            trait_args: Vec::new(),
            target: TypeExpr::Named {
                name: owner.to_string(),
                args: Vec::new(),
            },
            methods: vec![specialized],
            span: tpl.span,
        }));
    }

    fn collect_concrete_type_args(&mut self, args: &mut [TypeArg]) -> Vec<TypeExpr> {
        let mut concrete = Vec::with_capacity(args.len());
        for a in args.iter_mut() {
            match a {
                TypeArg::Type(t) => {
                    self.rewrite_type(t);
                    concrete.push(t.clone());
                }
                TypeArg::Int(n) => {
                    concrete.push(TypeExpr::Named {
                        name: n.clone(),
                        args: Vec::new(),
                    });
                }
            }
        }
        concrete
    }

    fn rewrite_fn(&mut self, f: &mut FnDecl) {
        let prev_vars = std::mem::take(&mut self.var_types);
        for p in &mut f.params {
            if let Some(ty) = &mut p.ty {
                self.rewrite_type(ty);
                self.var_types.insert(p.name.clone(), ty.clone());
            } else if p.name == "self"
                && let Some(tname) = &self.current_impl_type
            {
                self.var_types.insert(
                    "self".to_string(),
                    TypeExpr::Named {
                        name: tname.clone(),
                        args: Vec::new(),
                    },
                );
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
        self.var_types = prev_vars;
    }

    fn rewrite_type(&mut self, ty: &mut TypeExpr) {
        match ty {
            TypeExpr::Named { name, args } => {
                let concrete_args = self.collect_concrete_type_args(args);
                if !concrete_args.is_empty()
                    && concrete_args.len() == args.len()
                    && let Some(mangled) = self.enqueue_type(name, &concrete_args)
                {
                    *name = mangled;
                    args.clear();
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
        let saved_vars = self.var_types.clone();
        for s in &mut block.stmts {
            self.rewrite_stmt(s);
        }
        self.var_types = saved_vars;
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
                if let Pattern::Ident(vname) = pattern
                    && let Some(inferred) = ty.clone().or_else(|| self.infer_expr_type(value))
                {
                    self.var_types.insert(vname.clone(), inferred);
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
                if let Expr::Ident(vn) = iter
                    && let Some(TypeExpr::Named { name, args }) = self.var_types.get(vn).cloned()
                {
                    let concrete: Vec<TypeExpr> = args
                        .into_iter()
                        .filter_map(|a| match a {
                            TypeArg::Type(t) => Some(t),
                            _ => None,
                        })
                        .collect();
                    self.instantiate_struct(&name, &concrete);
                }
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
                if !concrete_args.is_empty()
                    && concrete_args.len() == args.len()
                    && let Some(mangled) = self.enqueue_type(name, &concrete_args)
                {
                    *name = mangled;
                    args.clear();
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
                let concrete_args = self.collect_concrete_type_args(type_args);
                if let Expr::Ident(fname) = callee.as_ref() {
                    if !concrete_args.is_empty() && concrete_args.len() == type_args.len() {
                        if let Some(mangled) = self.enqueue_fn(fname, &concrete_args) {
                            **callee = Expr::Ident(mangled);
                            type_args.clear();
                            return;
                        }
                    } else if type_args.is_empty()
                        && self.generic_fns.contains_key(fname)
                        && let Some(inferred_args) = self.infer_call_type_args(fname, args)
                        && let Some(mangled) = self.enqueue_fn(fname, &inferred_args)
                    {
                        **callee = Expr::Ident(mangled);
                        return;
                    }
                } else if let Expr::Field { obj, name: fname } = callee.as_mut() {
                    self.rewrite_expr(obj);
                    if !concrete_args.is_empty() && concrete_args.len() == type_args.len() {
                        let owner_name = self
                            .infer_expr_type(obj)
                            .and_then(|t| match t {
                                TypeExpr::Named { name, .. } => Some(name),
                                _ => None,
                            })
                            .or_else(|| match obj.as_ref() {
                                Expr::Ident(n) if self.generic_methods.contains_key(&(n.clone(), fname.clone())) => Some(n.clone()),
                                Expr::SelfVal => self.current_impl_type.clone(),
                                _ => None,
                            });
                        if let Some(owner) = owner_name
                            && let Some(mangled) =
                                self.enqueue_method(&owner, fname, &concrete_args)
                        {
                            *fname = mangled;
                            type_args.clear();
                            return;
                        }
                    }
                    if let Expr::Ident(vname) = obj.as_ref()
                        && vname == "Vec"
                        && fname == "filled"
                        && args.len() == 2
                        && let Some(elem_ty) = self.infer_expr_type(&args[1].value)
                        && let Some(mangled) = self.enqueue_type("Vec", &[elem_ty])
                    {
                        *obj = Box::new(Expr::Ident(mangled));
                        return;
                    }
                    if let Expr::Ident(vname) = obj.as_ref()
                        && vname == "Vec"
                        && fname == "from"
                        && let Some(first_arg) = args.first()
                        && let Expr::Array(items) = &first_arg.value
                        && let Some(first_elem) = items.first()
                        && let Some(elem_ty) = self.infer_expr_type(first_elem)
                        && let Some(mangled) = self.enqueue_type("Vec", &[elem_ty])
                    {
                        *obj = Box::new(Expr::Ident(mangled));
                        return;
                    }
                    if let Expr::Ident(mod_name) = obj.as_ref()
                        && !self.var_types.contains_key(mod_name)
                        && !self.generic_structs.contains_key(mod_name)
                        && !self.generic_enums.contains_key(mod_name)
                        && self.generic_fns.contains_key(fname)
                    {
                        if !concrete_args.is_empty() && concrete_args.len() == type_args.len() {
                            if let Some(mangled) = self.enqueue_fn(fname, &concrete_args) {
                                **callee = Expr::Ident(mangled);
                                type_args.clear();
                                return;
                            }
                        } else if type_args.is_empty()
                            && let Some(inferred_args) = self.infer_call_type_args(fname, args)
                            && let Some(mangled) = self.enqueue_fn(fname, &inferred_args)
                        {
                            **callee = Expr::Ident(mangled);
                            return;
                        }
                    }
                } else if let Expr::GenericRef {
                    obj: ref_obj,
                    name: fname,
                    args: ref_args,
                } = callee.as_mut()
                {
                    if let Some(o) = ref_obj.as_deref_mut() {
                        self.rewrite_expr(o);
                    }
                    let g_concrete = self.collect_concrete_type_args(ref_args);
                    if !g_concrete.is_empty() && g_concrete.len() == ref_args.len() {
                        if let Some(o) = ref_obj.take() {
                            let owner_name = self
                                .infer_expr_type(&o)
                                .and_then(|t| match t {
                                    TypeExpr::Named { name, .. } => Some(name),
                                    _ => None,
                                })
                                .or_else(|| match o.as_ref() {
                                    Expr::Ident(n) => Some(n.clone()),
                                    Expr::SelfVal => self.current_impl_type.clone(),
                                    _ => None,
                                });
                            if let Some(owner) = owner_name
                                && let Some(mangled) =
                                    self.enqueue_method(&owner, fname, &g_concrete)
                            {
                                **callee = Expr::Field {
                                    obj: o,
                                    name: mangled,
                                };
                                return;
                            }
                            *ref_obj = Some(o);
                        } else if let Some(mangled) = self.enqueue_fn(fname, &g_concrete) {
                            **callee = Expr::Ident(mangled);
                            return;
                        }
                    }
                }
                self.rewrite_expr(callee);
            }
            Expr::GenericRef { obj, name, args } => {
                if let Some(o) = obj {
                    self.rewrite_expr(o);
                }
                let concrete_args = self.collect_concrete_type_args(args);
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
            if let Some(pty) = &p.ty
                && let Some(aty) = self.infer_expr_type(&a.value)
            {
                unify_type_param(pty, &aty, &param_set, &mut resolved);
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
            Expr::Int(raw) => {
                let name = [
                    ("_i128", "i128"),
                    ("_u128", "u128"),
                    ("_isize", "isize"),
                    ("_usize", "usize"),
                    ("_i64", "i64"),
                    ("_u64", "u64"),
                    ("_i32", "i32"),
                    ("_u32", "u32"),
                    ("_i16", "i16"),
                    ("_u16", "u16"),
                    ("_i8", "i8"),
                    ("_u8", "u8"),
                ]
                .iter()
                .find(|(suf, _)| raw.ends_with(suf))
                .map(|(_, ty)| *ty)
                .unwrap_or("i32");
                Some(TypeExpr::Named {
                    name: name.to_string(),
                    args: Vec::new(),
                })
            }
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
            Expr::Call { callee, .. } => match callee.as_ref() {
                Expr::Ident(fname) => self.fn_ret_types.get(fname).cloned(),
                Expr::Field { obj, name } => {
                    let owner_ty = self.infer_expr_type(obj)?;
                    if let TypeExpr::Named { name: owner, .. } = &owner_ty {
                        let base = owner.split_once("__").map(|(b, _)| b).unwrap_or(owner);
                        if let Some(impls) = self.generic_impls.get(base) {
                            for im in impls {
                                if let Some(m) = im.methods.iter().find(|m| m.name == *name)
                                    && let Some(ret) = &m.ret_type
                                {
                                    if matches!(ret, TypeExpr::SelfType) {
                                        return Some(owner_ty);
                                    }
                                    return Some(ret.clone());
                                }
                            }
                        }
                    }
                    None
                }
                _ => None,
            },
            Expr::Binary { left, op, right } => {
                if matches!(
                    op.as_str(),
                    "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or"
                ) {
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
