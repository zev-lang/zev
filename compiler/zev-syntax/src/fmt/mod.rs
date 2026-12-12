mod stmt_expr;

use crate::ast::*;

pub fn format_program(prog: &Program) -> String {
    let mut f = Formatter {
        out: String::new(),
        indent: 0,
        comments: &prog.comments,
        comment_idx: 0,
    };
    f.write_program(prog);
    f.out
}

pub fn format_type_expr(ty: &TypeExpr) -> String {
    let mut f = Formatter {
        out: String::new(),
        indent: 0,
        comments: &[],
        comment_idx: 0,
    };
    f.write_type(ty);
    f.out
}

struct Formatter<'a> {
    out: String,
    indent: usize,
    comments: &'a [Comment],
    comment_idx: usize,
}

impl<'a> Formatter<'a> {
    pub(super) fn write_indent(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
    }

    fn emit_comment_line(&mut self, c: &Comment) {
        self.write_indent();
        if !c.is_doc && c.text.starts_with("/*") && c.text.ends_with("*/") {
            self.out.push_str(&c.text);
        } else {
            self.out.push_str(if c.is_doc { "///" } else { "//" });
            if !c.text.is_empty() {
                self.out.push(' ');
                self.out.push_str(&c.text);
            }
        }
        self.out.push('\n');
    }

    pub(super) fn emit_comments_before(&mut self, line: usize) {
        while let Some(c) = self.comments.get(self.comment_idx) {
            if c.line < line {
                self.emit_comment_line(c);
                self.comment_idx += 1;
            } else {
                break;
            }
        }
    }

    pub(super) fn emit_trailing_comment(&mut self, line: usize) {
        if let Some(c) = self.comments.get(self.comment_idx)
            && c.line == line {
                if !c.is_doc && c.text.starts_with("/*") && c.text.ends_with("*/") {
                    self.out.push(' ');
                    self.out.push_str(&c.text);
                } else {
                    self.out.push_str(if c.is_doc { " ///" } else { " //" });
                    if !c.text.is_empty() {
                        self.out.push(' ');
                        self.out.push_str(&c.text);
                    }
                }
                self.comment_idx += 1;
            }
    }

    fn flush_remaining_comments(&mut self) {
        while let Some(c) = self.comments.get(self.comment_idx) {
            self.emit_comment_line(c);
            self.comment_idx += 1;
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
            self.emit_comments_before(u.span.line);
            self.out.push_str("use ");
            self.out.push_str(&u.path.join("."));
            if let Some(group) = &u.group {
                self.out.push_str(".{");
                self.out.push_str(&group.join(", "));
                self.out.push('}');
            }
            self.emit_trailing_comment(u.span.line);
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
        self.flush_remaining_comments();
    }

    fn item_start_line(item: &Item) -> usize {
        match item {
            Item::Fn(f) => f.attrs.first().map(|a| a.span.line).unwrap_or(f.span.line),
            Item::Struct(s) => s.attrs.first().map(|a| a.span.line).unwrap_or(s.span.line),
            Item::Enum(e) => e.span.line,
            Item::Trait(t) => t.span.line,
            Item::Impl(im) => im.span.line,
            Item::ExternBlock { span, .. }
            | Item::TypeAlias { span, .. }
            | Item::Const { span, .. } => span.line,
        }
    }

    fn write_item(&mut self, item: &Item) {
        self.emit_comments_before(Self::item_start_line(item));
        match item {
            Item::Fn(f) => self.write_fn(f),
            Item::Struct(s) => self.write_struct(s),
            Item::Enum(e) => self.write_enum(e),
            Item::Trait(t) => self.write_trait(t),
            Item::Impl(im) => self.write_impl(im),
            Item::ExternBlock { abi, fns, .. } => {
                self.write_indent();
                self.out.push_str("extern \"");
                self.out.push_str(abi);
                self.out.push_str("\" {\n");
                self.indent += 1;
                for (i, f) in fns.iter().enumerate() {
                    if i > 0 {
                        self.out.push('\n');
                    }
                    self.write_fn(f);
                }
                self.indent -= 1;
                self.write_indent();
                self.out.push_str("}\n");
            }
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
                GenericParam::Bounded { name, bounds } => {
                    self.out.push_str(name);
                    self.out.push_str(": ");
                    self.out.push_str(&bounds.join(" + "));
                }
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
        if f.is_const {
            self.out.push_str("const ");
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
            self.emit_comments_before(field.span.line);
            self.write_indent();
            if field.is_pub {
                self.out.push_str("pub ");
            }
            self.out.push_str(&field.name);
            self.out.push_str(": ");
            self.write_type(&field.ty);
            self.emit_trailing_comment(field.span.line);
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
            self.emit_comments_before(v.span.line);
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
            self.emit_trailing_comment(v.span.line);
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
        if !t.generics.is_empty() {
            self.write_generic_params(&t.generics);
        }
        self.out.push_str(" {\n");
        self.indent += 1;
        for (i, m) in t.methods.iter().enumerate() {
            if i > 0 {
                self.out.push('\n');
            }
            self.emit_comments_before(m.span.line);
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
            if !im.trait_args.is_empty() {
                self.write_type_args(&im.trait_args);
            }
            self.out.push_str(" for ");
        }
        self.write_type(&im.target);
        self.out.push_str(" {\n");
        self.indent += 1;
        for (i, m) in im.methods.iter().enumerate() {
            if i > 0 {
                self.out.push('\n');
            }
            self.emit_comments_before(m.span.line);
            self.write_fn(m);
        }
        self.indent -= 1;
        self.write_indent();
        self.out.push_str("}\n");
    }

    pub(super) fn write_type(&mut self, ty: &TypeExpr) {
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
                if items.len() == 1 {
                    self.out.push(',');
                }
                self.out.push(')');
            }
            TypeExpr::Fn { params, ret } => {
                self.out.push_str("fn(");
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_type(p);
                }
                self.out.push(')');
                if !matches!(ret.as_ref(), TypeExpr::Unit) {
                    self.out.push_str(" -> ");
                    self.write_type(ret);
                }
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

}
