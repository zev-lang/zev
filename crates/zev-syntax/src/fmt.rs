use crate::ast::*;

pub fn format_program(prog: &Program) -> String {
    let mut f = Formatter {
        out: String::new(),
        indent: 0,
    };
    f.write_program(prog);
    f.out
}

struct Formatter {
    out: String,
    indent: usize,
}

impl Formatter {
    fn write_indent(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
    }

    fn write_program(&mut self, prog: &Program) {
        if let Some(mod_path) = &prog.module {
            self.out.push_str("module ");
            self.out.push_str(&mod_path.join("."));
            self.out.push('\n');
            if !prog.uses.is_empty() || !prog.items.is_empty() {
                self.out.push('\n');
            }
        }

        for u in &prog.uses {
            self.out.push_str("use ");
            self.out.push_str(&u.path.join("."));
            if let Some(group) = &u.group {
                self.out.push_str(".{");
                self.out.push_str(&group.join(", "));
                self.out.push('}');
            }
            self.out.push('\n');
        }
        if !prog.uses.is_empty() && !prog.items.is_empty() {
            self.out.push('\n');
        }

        for (i, item) in prog.items.iter().enumerate() {
            if i > 0 {
                self.out.push('\n');
            }
            self.write_item(item);
        }
    }

    fn write_item(&mut self, item: &Item) {
        match item {
            Item::Fn(f) => self.write_fn(f),
            Item::Struct(s) => self.write_struct(s),
            Item::Enum(e) => self.write_enum(e),
            Item::Trait(t) => self.write_trait(t),
            Item::Impl(im) => self.write_impl(im),
            Item::TypeAlias {
                is_pub, name, ty, ..
            } => {
                self.write_indent();
                if *is_pub {
                    self.out.push_str("pub ");
                }
                self.out.push_str("type ");
                self.out.push_str(name);
                self.out.push_str(" = ");
                self.write_type(ty);
                self.out.push('\n');
            }
            Item::Const {
                is_pub,
                name,
                ty,
                value,
                ..
            } => {
                self.write_indent();
                if *is_pub {
                    self.out.push_str("pub ");
                }
                self.out.push_str("const ");
                self.out.push_str(name);
                if let Some(t) = ty {
                    self.out.push_str(": ");
                    self.write_type(t);
                }
                self.out.push_str(" = ");
                self.write_expr(value);
                self.out.push('\n');
            }
        }
    }

    fn write_attrs(&mut self, attrs: &[Attr]) {
        for attr in attrs {
            self.write_indent();
            self.out.push('@');
            self.out.push_str(&attr.name);
            if !attr.args.is_empty() {
                self.out.push('(');
                for (i, arg) in attr.args.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_expr(arg);
                }
                self.out.push(')');
            }
            self.out.push('\n');
        }
    }

    fn write_generic_params(&mut self, params: &[GenericParam]) {
        if params.is_empty() {
            return;
        }
        self.out.push('<');
        for (i, p) in params.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            match p {
                GenericParam::Type(name) => self.out.push_str(name),
                GenericParam::Region(name) => {
                    self.out.push_str("region ");
                    self.out.push_str(name);
                }
            }
        }
        self.out.push('>');
    }

    fn write_fn(&mut self, f: &FnDecl) {
        self.write_attrs(&f.attrs);
        self.write_indent();
        if f.is_pub {
            self.out.push_str("pub ");
        }
        self.out.push_str("fn ");
        self.out.push_str(&f.name);
        self.write_generic_params(&f.generics);
        self.out.push('(');
        for (i, p) in f.params.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.write_param(p);
        }
        self.out.push(')');
        if let Some(ret) = &f.ret_type {
            self.out.push_str(" -> ");
            self.write_type(ret);
        }

        if !f.contracts.is_empty() {
            self.out.push('\n');
            self.indent += 1;
            for c in &f.contracts {
                self.write_indent();
                self.out.push_str(if c.is_ensures { "ensures " } else { "requires " });
                self.write_expr(&c.expr);
                self.out.push('\n');
            }
            self.indent -= 1;
            self.write_indent();
        } else if f.body.is_some() {
            self.out.push(' ');
        }

        if let Some(body) = &f.body {
            self.write_block(body);
        }
        self.out.push('\n');
    }

    fn write_param(&mut self, p: &Param) {
        match p.intent {
            Intent::Borrow => {}
            Intent::Mut => self.out.push_str("mut "),
            Intent::Move => self.out.push_str("move "),
        }
        self.out.push_str(&p.name);
        if let Some(ty) = &p.ty {
            self.out.push_str(": ");
            self.write_type(ty);
        }
    }

    fn write_struct(&mut self, s: &StructDecl) {
        self.write_attrs(&s.attrs);
        self.write_indent();
        if s.is_pub {
            self.out.push_str("pub ");
        }
        self.out.push_str("struct ");
        self.out.push_str(&s.name);
        self.write_generic_params(&s.generics);

        if !s.tuple_fields.is_empty() {
            self.out.push('(');
            for (i, ty) in s.tuple_fields.iter().enumerate() {
                if i > 0 {
                    self.out.push_str(", ");
                }
                self.write_type(ty);
            }
            self.out.push_str(")\n");
            return;
        }

        self.out.push_str(" {\n");
        self.indent += 1;
        for field in &s.fields {
            self.write_indent();
            if field.is_pub {
                self.out.push_str("pub ");
            }
            self.out.push_str(&field.name);
            self.out.push_str(": ");
            self.write_type(&field.ty);
            self.out.push('\n');
        }
        self.indent -= 1;
        self.write_indent();
        self.out.push_str("}\n");
    }

    fn write_enum(&mut self, e: &EnumDecl) {
        self.write_indent();
        if e.is_pub {
            self.out.push_str("pub ");
        }
        self.out.push_str("enum ");
        self.out.push_str(&e.name);
        self.write_generic_params(&e.generics);
        self.out.push_str(" {\n");
        self.indent += 1;
        for v in &e.variants {
            self.write_indent();
            self.out.push_str(&v.name);
            if !v.payload.is_empty() {
                self.out.push('(');
                for (i, (name, ty)) in v.payload.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    if let Some(n) = name {
                        self.out.push_str(n);
                        self.out.push_str(": ");
                    }
                    self.write_type(ty);
                }
                self.out.push(')');
            }
            self.out.push('\n');
        }
        self.indent -= 1;
        self.write_indent();
        self.out.push_str("}\n");
    }

    fn write_trait(&mut self, t: &TraitDecl) {
        self.write_indent();
        if t.is_pub {
            self.out.push_str("pub ");
        }
        self.out.push_str("trait ");
        self.out.push_str(&t.name);
        self.out.push_str(" {\n");
        self.indent += 1;
        for (i, m) in t.methods.iter().enumerate() {
            if i > 0 {
                self.out.push('\n');
            }
            self.write_fn(m);
        }
        self.indent -= 1;
        self.write_indent();
        self.out.push_str("}\n");
    }

    fn write_impl(&mut self, im: &ImplDecl) {
        self.write_indent();
        self.out.push_str("impl ");
        if let Some(tr) = &im.trait_name {
            self.out.push_str(tr);
            self.out.push_str(" for ");
        }
        self.write_type(&im.target);
        self.out.push_str(" {\n");
        self.indent += 1;
        for (i, m) in im.methods.iter().enumerate() {
            if i > 0 {
                self.out.push('\n');
            }
            self.write_fn(m);
        }
        self.indent -= 1;
        self.write_indent();
        self.out.push_str("}\n");
    }

    fn write_type(&mut self, ty: &TypeExpr) {
        match ty {
            TypeExpr::Unit => self.out.push_str("()"),
            TypeExpr::Never => self.out.push('!'),
            TypeExpr::SelfType => self.out.push_str("Self"),
            TypeExpr::Named { name, args } => {
                self.out.push_str(name);
                self.write_type_args(args);
            }
            TypeExpr::View { region, inner } => {
                self.out.push_str("view");
                if let Some(r) = region {
                    self.out.push('<');
                    self.out.push_str(r);
                    self.out.push('>');
                }
                self.out.push(' ');
                self.write_type(inner);
            }
            TypeExpr::RawPtr { is_mut, inner } => {
                self.out.push('*');
                if *is_mut {
                    self.out.push_str("mut ");
                }
                self.write_type(inner);
            }
            TypeExpr::Array { elem, len } => {
                self.out.push('[');
                self.write_type(elem);
                self.out.push_str("; ");
                self.write_expr(len);
                self.out.push(']');
            }
            TypeExpr::ErrorUnion { ok, err } => {
                self.write_type(ok);
                self.out.push_str(" ! ");
                self.write_type(err);
            }
            TypeExpr::Tuple(items) => {
                self.out.push('(');
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_type(it);
                }
                self.out.push(')');
            }
        }
    }

    fn write_type_args(&mut self, args: &[TypeArg]) {
        if args.is_empty() {
            return;
        }
        self.out.push('<');
        for (i, arg) in args.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            match arg {
                TypeArg::Type(t) => self.write_type(t),
                TypeArg::Int(n) => self.out.push_str(n),
            }
        }
        self.out.push('>');
    }

    fn write_block(&mut self, block: &Block) {
        self.out.push_str("{\n");
        self.indent += 1;
        for stmt in &block.stmts {
            self.write_stmt(stmt);
        }
        self.indent -= 1;
        self.write_indent();
        self.out.push('}');
    }

    fn write_stmt(&mut self, stmt: &Stmt) {
        self.write_indent();
        match stmt {
            Stmt::Binding {
                is_var,
                is_const,
                pattern,
                ty,
                value,
                ..
            } => {
                if *is_const {
                    self.out.push_str("const ");
                } else if *is_var {
                    self.out.push_str("var ");
                } else {
                    self.out.push_str("let ");
                }
                self.write_pattern(pattern);
                if let Some(t) = ty {
                    self.out.push_str(": ");
                    self.write_type(t);
                }
                self.out.push_str(" = ");
                self.write_expr(value);
                self.out.push('\n');
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                self.write_expr(target);
                self.out.push(' ');
                self.out.push_str(op);
                self.out.push(' ');
                self.write_expr(value);
                self.out.push('\n');
            }
            Stmt::Return(val, _) => {
                self.out.push_str("return");
                if let Some(v) = val {
                    self.out.push(' ');
                    self.write_expr(v);
                }
                self.out.push('\n');
            }
            Stmt::Defer(expr, _) => {
                self.out.push_str("defer ");
                self.write_expr(expr);
                self.out.push('\n');
            }
            Stmt::Break(_) => self.out.push_str("break\n"),
            Stmt::Continue(_) => self.out.push_str("continue\n"),
            Stmt::If {
                cond,
                then_block,
                else_branch,
                ..
            } => {
                self.write_if(cond, then_block, else_branch.as_deref());
                self.out.push('\n');
            }
            Stmt::For {
                var_name,
                iter,
                body,
                ..
            } => {
                self.out.push_str("for ");
                self.out.push_str(var_name);
                self.out.push_str(" in ");
                self.write_expr(iter);
                self.out.push(' ');
                self.write_block(body);
                self.out.push('\n');
            }
            Stmt::While { cond, body, .. } => {
                self.out.push_str("while ");
                self.write_expr(cond);
                self.out.push(' ');
                self.write_block(body);
                self.out.push('\n');
            }
            Stmt::Loop { body, .. } => {
                self.out.push_str("loop ");
                self.write_block(body);
                self.out.push('\n');
            }
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                self.write_match(scrutinee, arms);
                self.out.push('\n');
            }
            Stmt::Region {
                name, init, body, ..
            } => {
                self.out.push_str("region ");
                self.out.push_str(name);
                self.out.push_str(" = ");
                self.write_expr(init);
                self.out.push(' ');
                self.write_block(body);
                self.out.push('\n');
            }
            Stmt::Unsafe { body, .. } => {
                self.out.push_str("unsafe ");
                self.write_block(body);
                self.out.push('\n');
            }
            Stmt::Expr(expr, _) => {
                self.write_expr(expr);
                self.out.push('\n');
            }
        }
    }

    fn write_if(&mut self, cond: &Expr, then_block: &Block, else_branch: Option<&Stmt>) {
        self.out.push_str("if ");
        self.write_expr(cond);
        self.out.push(' ');
        self.write_block(then_block);
        if let Some(Stmt::If {
            cond: e_cond,
            then_block: e_then,
            else_branch: e_else,
            ..
        }) = else_branch
        {
            if matches!(e_cond, Expr::Bool(true)) && e_else.is_none() {
                self.out.push_str(" else ");
                self.write_block(e_then);
            } else {
                self.out.push_str(" else ");
                self.write_if(e_cond, e_then, e_else.as_deref());
            }
        }
    }

    fn write_match(&mut self, scrutinee: &Expr, arms: &[MatchArm]) {
        self.out.push_str("match ");
        self.write_expr(scrutinee);
        self.out.push_str(" {\n");
        self.indent += 1;
        for arm in arms {
            self.write_indent();
            self.write_pattern(&arm.pattern);
            self.out.push_str(" => ");
            match &arm.body {
                MatchBody::Expr(e) => self.write_expr(e),
                MatchBody::Block(b) => {
                    if b.stmts.len() == 1 {
                        match &b.stmts[0] {
                            Stmt::Return(None, _) => self.out.push_str("return"),
                            Stmt::Return(Some(v), _) => {
                                self.out.push_str("return ");
                                self.write_expr(v);
                            }
                            Stmt::Break(_) => self.out.push_str("break"),
                            Stmt::Continue(_) => self.out.push_str("continue"),
                            _ => self.write_block(b),
                        }
                    } else {
                        self.write_block(b);
                    }
                }
            }
            self.out.push('\n');
        }
        self.indent -= 1;
        self.write_indent();
        self.out.push('}');
    }

    fn write_pattern(&mut self, pat: &Pattern) {
        match pat {
            Pattern::Wildcard => self.out.push('_'),
            Pattern::Ident(s) => self.out.push_str(s),
            Pattern::Tuple(pats) => {
                self.out.push('(');
                for (i, p) in pats.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_pattern(p);
                }
                self.out.push(')');
            }
            Pattern::Variant { path, args } => {
                self.out.push_str(&path.join("."));
                if !args.is_empty() {
                    self.out.push('(');
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        self.write_pattern(a);
                    }
                    self.out.push(')');
                }
            }
        }
    }

    fn write_expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Int(n) | Expr::Float(n) => self.out.push_str(n),
            Expr::String(s) => {
                self.out.push('"');
                for ch in s.chars() {
                    match ch {
                        '"' => self.out.push_str("\\\""),
                        '\\' => self.out.push_str("\\\\"),
                        '\n' => self.out.push_str("\\n"),
                        '\r' => self.out.push_str("\\r"),
                        '\t' => self.out.push_str("\\t"),
                        '\0' => self.out.push_str("\\0"),
                        c => self.out.push(c),
                    }
                }
                self.out.push('"');
            }
            Expr::Char(c) => {
                self.out.push('\'');
                match c {
                    '\n' => self.out.push_str("\\n"),
                    '\r' => self.out.push_str("\\r"),
                    '\t' => self.out.push_str("\\t"),
                    '\\' => self.out.push_str("\\\\"),
                    '\'' => self.out.push_str("\\'"),
                    '\0' => self.out.push_str("\\0"),
                    other => self.out.push(*other),
                }
                self.out.push('\'');
            }
            Expr::Bool(b) => self.out.push_str(if *b { "true" } else { "false" }),
            Expr::Ident(name) => self.out.push_str(name),
            Expr::SelfVal => self.out.push_str("self"),
            Expr::SelfType => self.out.push_str("Self"),
            Expr::Tuple(items) => {
                self.out.push('(');
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_expr(it);
                }
                self.out.push(')');
            }
            Expr::Array(items) => {
                self.out.push('[');
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_expr(it);
                }
                self.out.push(']');
            }
            Expr::StructLit { name, args, fields } => {
                self.out.push_str(name);
                self.write_type_args(args);
                self.out.push_str(" {\n");
                self.indent += 1;
                for (fname, fval) in fields {
                    self.write_indent();
                    self.out.push_str(fname);
                    self.out.push_str(": ");
                    self.write_expr(fval);
                    self.out.push('\n');
                }
                self.indent -= 1;
                self.write_indent();
                self.out.push('}');
            }
            Expr::Closure { params, ret, body } => {
                self.out.push('|');
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_param(p);
                }
                self.out.push('|');
                if let Some(r) = ret {
                    self.out.push_str(" -> ");
                    self.write_type(r);
                }
                self.out.push(' ');
                self.write_block(body);
            }
            Expr::Match { scrutinee, arms } => self.write_match(scrutinee, arms),
            Expr::Unary { op, expr } => {
                self.out.push_str(op);
                if op == "not" || op == "mut" || op == "move" {
                    self.out.push(' ');
                }
                self.write_expr(expr);
            }
            Expr::Binary { left, op, right } => {
                let need_left_parens = matches!(left.as_ref(), Expr::Binary { .. });
                let need_right_parens = matches!(right.as_ref(), Expr::Binary { .. });
                if need_left_parens {
                    self.out.push('(');
                }
                self.write_expr(left);
                if need_left_parens {
                    self.out.push(')');
                }
                self.out.push(' ');
                self.out.push_str(op);
                self.out.push(' ');
                if need_right_parens {
                    self.out.push('(');
                }
                self.write_expr(right);
                if need_right_parens {
                    self.out.push(')');
                }
            }
            Expr::Range {
                start,
                end,
                inclusive,
            } => {
                self.write_expr(start);
                self.out.push_str(if *inclusive { "..=" } else { ".." });
                self.write_expr(end);
            }
            Expr::Cast { expr, ty } => {
                self.write_expr(expr);
                self.out.push_str(" as ");
                self.write_type(ty);
            }
            Expr::Try(inner) => {
                self.write_expr(inner);
                self.out.push('?');
            }
            Expr::Field { obj, name } => {
                self.write_expr(obj);
                self.out.push('.');
                self.out.push_str(name);
            }
            Expr::Index { obj, index } => {
                self.write_expr(obj);
                self.out.push('[');
                self.write_expr(index);
                self.out.push(']');
            }
            Expr::Call {
                callee,
                type_args,
                args,
            } => {
                self.write_expr(callee);
                self.write_type_args(type_args);
                self.out.push('(');
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    if let Some(lbl) = &arg.label {
                        self.out.push_str(lbl);
                        self.out.push_str(": ");
                    }
                    match arg.intent {
                        Intent::Borrow => {}
                        Intent::Mut => self.out.push_str("mut "),
                        Intent::Move => self.out.push_str("move "),
                    }
                    self.write_expr(&arg.value);
                }
                self.out.push(')');
            }
            Expr::GenericRef { name, args } => {
                self.out.push_str(name);
                self.write_type_args(args);
            }
        }
    }
}
