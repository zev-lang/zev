use crate::ast::*;

use super::Formatter;

impl<'a> Formatter<'a> {
    pub(super) fn write_block(&mut self, block: &Block) {
        self.out.push_str("{\n");
        self.indent += 1;
        for stmt in &block.stmts {
            self.write_stmt(stmt);
        }
        self.indent -= 1;
        self.write_indent();
        self.out.push('}');
    }

    fn stmt_line(stmt: &Stmt) -> usize {
        match stmt {
            Stmt::Binding { span, .. }
            | Stmt::Assign { span, .. }
            | Stmt::Return(_, span)
            | Stmt::Defer(_, span)
            | Stmt::Break(span)
            | Stmt::Continue(span)
            | Stmt::If { span, .. }
            | Stmt::For { span, .. }
            | Stmt::While { span, .. }
            | Stmt::Loop { span, .. }
            | Stmt::Match { span, .. }
            | Stmt::Region { span, .. }
            | Stmt::Unsafe { span, .. }
            | Stmt::Expr(_, span) => span.line,
        }
    }

    fn write_stmt(&mut self, stmt: &Stmt) {
        let line = Self::stmt_line(stmt);
        self.emit_comments_before(line);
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
        if self.out.ends_with('\n') {
            self.out.pop();
            self.emit_trailing_comment(line);
            self.out.push('\n');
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
            span: e_span,
        }) = else_branch
        {
            if matches!(e_cond, Expr::Bool(true)) && e_else.is_none() && e_span.col == 0 {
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
                if pats.len() == 1 {
                    self.out.push(',');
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

    pub(super) fn write_expr(&mut self, expr: &Expr) {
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
            Expr::FString(parts) => {
                self.out.push_str("f\"");
                for p in parts {
                    match p {
                        FStringPart::Literal(s) => {
                            for ch in s.chars() {
                                match ch {
                                    '"' => self.out.push_str("\\\""),
                                    '\\' => self.out.push_str("\\\\"),
                                    '\n' => self.out.push_str("\\n"),
                                    '\r' => self.out.push_str("\\r"),
                                    '\t' => self.out.push_str("\\t"),
                                    '\0' => self.out.push_str("\\0"),
                                    '{' => self.out.push_str("{{"),
                                    '}' => self.out.push_str("}}"),
                                    c => self.out.push(c),
                                }
                            }
                        }
                        FStringPart::Expr(e) => {
                            self.out.push('{');
                            self.write_expr(e);
                            self.out.push('}');
                        }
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
                if items.len() == 1 {
                    self.out.push(',');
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
                if body.stmts.len() == 1 {
                    if let Stmt::Return(Some(e), _) = &body.stmts[0] {
                        self.write_expr(e);
                    } else {
                        self.write_block(body);
                    }
                } else {
                    self.write_block(body);
                }
            }
            Expr::Match { scrutinee, arms } => self.write_match(scrutinee, arms),
            Expr::If {
                cond,
                then_block,
                else_expr,
            } => {
                self.out.push_str("if ");
                self.write_expr(cond);
                self.out.push(' ');
                self.write_block(then_block);
                if let Some(el) = else_expr {
                    self.out.push_str(" else ");
                    match el.as_ref() {
                        Expr::If { .. } => self.write_expr(el),
                        Expr::Block(b) => self.write_block(b),
                        other => self.write_expr(other),
                    }
                }
            }
            Expr::Block(b) => self.write_block(b),
            Expr::Unary { op, expr } => {
                self.out.push_str(op);
                if op == "not" || op == "mut" || op == "move" {
                    self.out.push(' ');
                }
                let needs_parens = matches!(
                    expr.as_ref(),
                    Expr::Binary { .. } | Expr::Range { .. } | Expr::Cast { .. } | Expr::Closure { .. } | Expr::Match { .. }
                );
                self.write_sub_expr(expr, needs_parens);
            }
            Expr::Binary { left, op, right } => {
                self.write_sub_expr(left, matches!(left.as_ref(), Expr::Binary { .. }));
                self.out.push(' ');
                self.out.push_str(op);
                self.out.push(' ');
                self.write_sub_expr(right, matches!(right.as_ref(), Expr::Binary { .. }));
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
                let needs_parens = matches!(
                    expr.as_ref(),
                    Expr::Binary { .. } | Expr::Range { .. } | Expr::Cast { .. } | Expr::Closure { .. } | Expr::Match { .. }
                );
                self.write_sub_expr(expr, needs_parens);
                self.out.push_str(" as ");
                self.write_type(ty);
            }
            Expr::Try(inner) => {
                let needs_parens = matches!(
                    inner.as_ref(),
                    Expr::Binary { .. }
                        | Expr::Unary { .. }
                        | Expr::Cast { .. }
                        | Expr::Range { .. }
                        | Expr::Closure { .. }
                        | Expr::Match { .. }
                );
                self.write_sub_expr(inner, needs_parens);
                self.out.push('?');
            }
            Expr::Field { obj, name } => {
                let needs_parens = matches!(
                    obj.as_ref(),
                    Expr::Binary { .. }
                        | Expr::Unary { .. }
                        | Expr::Cast { .. }
                        | Expr::Range { .. }
                        | Expr::Closure { .. }
                        | Expr::Match { .. }
                );
                self.write_sub_expr(obj, needs_parens);
                self.out.push('.');
                self.out.push_str(name);
            }
            Expr::Index { obj, index } => {
                let needs_parens = matches!(
                    obj.as_ref(),
                    Expr::Binary { .. }
                        | Expr::Unary { .. }
                        | Expr::Cast { .. }
                        | Expr::Range { .. }
                        | Expr::Closure { .. }
                        | Expr::Match { .. }
                );
                self.write_sub_expr(obj, needs_parens);
                self.out.push('[');
                self.write_expr(index);
                self.out.push(']');
            }
            Expr::Call {
                callee,
                type_args,
                args,
            } => {
                let needs_parens = matches!(
                    callee.as_ref(),
                    Expr::Binary { .. }
                        | Expr::Unary { .. }
                        | Expr::Cast { .. }
                        | Expr::Range { .. }
                        | Expr::Closure { .. }
                        | Expr::Match { .. }
                );
                self.write_sub_expr(callee, needs_parens);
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
            Expr::GenericRef { obj, name, args } => {
                if let Some(o) = obj {
                    let needs_parens = matches!(
                        o.as_ref(),
                        Expr::Binary { .. }
                            | Expr::Unary { .. }
                            | Expr::Cast { .. }
                            | Expr::Closure { .. }
                            | Expr::If { .. }
                    );
                    self.write_sub_expr(o, needs_parens);
                    self.out.push('.');
                }
                self.out.push_str(name);
                self.write_type_args(args);
            }
        }
    }

    fn write_sub_expr(&mut self, expr: &Expr, needs_parens: bool) {
        if needs_parens {
            self.out.push('(');
        }
        self.write_expr(expr);
        if needs_parens {
            self.out.push(')');
        }
    }
}
