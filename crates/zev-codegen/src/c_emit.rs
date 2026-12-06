use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use zev_syntax::ast::*;

pub fn emit_c(prog: &Program) -> Result<String, String> {
    let mut e = CEmitter {
        out: String::new(),
        indent: 0,
        mut_vars: HashSet::new(),
        active_regions: HashSet::new(),
        fn_mut_params: HashMap::new(),
        defer_stack: Vec::new(),
    };
    e.emit_program(prog)?;
    Ok(e.out)
}

struct CEmitter {
    out: String,
    indent: usize,
    mut_vars: HashSet<String>,
    active_regions: HashSet<String>,
    fn_mut_params: HashMap<String, Vec<bool>>,
    defer_stack: Vec<Vec<String>>,
}

impl CEmitter {
    fn write_indent(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
    }

    fn emit_program(&mut self, prog: &Program) -> Result<(), String> {
        self.out.push_str(
            "#include <stdint.h>\n#include <stdbool.h>\n#include <stddef.h>\n#include <stdio.h>\n#include <stdlib.h>\n\n",
        );
        self.out.push_str(concat!(
            "typedef struct { uint8_t* buf; size_t cap; size_t offset; } ZevArena;\n",
            "static inline ZevArena zev_arena_new(size_t cap) {\n",
            "    return (ZevArena){ .buf = (uint8_t*)malloc(cap), .cap = cap, .offset = 0 };\n",
            "}\n",
            "static inline void* zev_arena_alloc(ZevArena* a, size_t size, size_t align) {\n",
            "    size_t aligned = (a->offset + (align - 1)) & ~(align - 1);\n",
            "    if (aligned + size > a->cap) { fprintf(stderr, \"zev: region arena out of memory\\n\"); abort(); }\n",
            "    a->offset = aligned + size;\n",
            "    return a->buf + aligned;\n",
            "}\n",
            "static inline void zev_arena_free(ZevArena* a) {\n",
            "    free(a->buf); a->buf = NULL; a->cap = 0; a->offset = 0;\n",
            "}\n\n"
        ));

        // Collect function mut-param signatures
        for item in &prog.items {
            if let Item::Fn(f) = item {
                self.fn_mut_params.insert(
                    f.name.clone(),
                    f.params.iter().map(|p| p.intent == Intent::Mut).collect(),
                );
            }
        }

        // Forward-declare structs
        for item in &prog.items {
            if let Item::Struct(s) = item {
                let _ = writeln!(self.out, "typedef struct {} {};", s.name, s.name);
            }
        }
        if prog.items.iter().any(|i| matches!(i, Item::Struct(_))) {
            self.out.push('\n');
        }

        // Emit structs, enums, type aliases, consts
        for item in &prog.items {
            match item {
                Item::Struct(s) => self.emit_struct(s)?,
                Item::Enum(en) => self.emit_enum(en)?,
                Item::TypeAlias { name, ty, .. } => {
                    let c_ty = self.c_type(ty);
                    let _ = writeln!(self.out, "typedef {c_ty} {name};");
                }
                Item::Const {
                    name, ty, value, ..
                } => {
                    let c_ty = ty
                        .as_ref()
                        .map(|t| self.c_type(t))
                        .unwrap_or_else(|| "int64_t".to_string());
                    let val = self.emit_expr_str(value)?;
                    let _ = writeln!(self.out, "static const {c_ty} {name} = {val};");
                }
                _ => {}
            }
        }

        // Forward-declare functions
        for item in &prog.items {
            if let Item::Fn(f) = item {
                self.emit_fn_sig(f);
                self.out.push_str(";\n");
            }
        }
        self.out.push('\n');

        // Emit function bodies
        for item in &prog.items {
            if let Item::Fn(f) = item {
                self.emit_fn(f)?;
            }
        }

        Ok(())
    }

    fn emit_struct(&mut self, s: &StructDecl) -> Result<(), String> {
        let mut align_attr = String::new();
        for a in &s.attrs {
            if a.name == "align" {
                if let Some(Expr::Int(n)) = a.args.first() {
                    align_attr = format!("_Alignas({n}) ");
                }
            }
        }
        let _ = writeln!(self.out, "struct {} {{", s.name);
        for (idx, field) in s.fields.iter().enumerate() {
            let c_ty = self.c_type(&field.ty);
            let prefix = if idx == 0 { align_attr.as_str() } else { "" };
            let _ = writeln!(self.out, "    {prefix}{c_ty} {};", field.name);
        }
        self.out.push_str("};\n\n");
        Ok(())
    }

    fn emit_enum(&mut self, e: &EnumDecl) -> Result<(), String> {
        let _ = writeln!(self.out, "typedef enum {{");
        for (idx, v) in e.variants.iter().enumerate() {
            let _ = writeln!(self.out, "    {}_{} = {},", e.name, v.name, idx);
        }
        let _ = writeln!(self.out, "}} {};\n", e.name);
        Ok(())
    }

    fn emit_fn_sig(&mut self, f: &FnDecl) {
        let ret = if f.name == "main" && f.ret_type.is_none() {
            "int".to_string()
        } else {
            f.ret_type
                .as_ref()
                .map(|t| self.c_type(t))
                .unwrap_or_else(|| "void".to_string())
        };
        let _ = write!(self.out, "{ret} {}(", f.name);
        if f.params.is_empty() {
            self.out.push_str("void");
        } else {
            for (i, p) in f.params.iter().enumerate() {
                if i > 0 {
                    self.out.push_str(", ");
                }
                let mut c_ty = p
                    .ty
                    .as_ref()
                    .map(|t| self.c_type(t))
                    .unwrap_or_else(|| "int64_t".to_string());
                if p.intent == Intent::Mut {
                    c_ty.push('*');
                }
                let _ = write!(self.out, "{c_ty} {}", p.name);
            }
        }
        self.out.push(')');
    }

    fn emit_fn(&mut self, f: &FnDecl) -> Result<(), String> {
        let Some(body) = &f.body else { return Ok(()) };
        self.mut_vars.clear();
        for p in &f.params {
            if p.intent == Intent::Mut {
                self.mut_vars.insert(p.name.clone());
            }
        }

        self.emit_fn_sig(f);
        self.out.push_str(" {\n");
        self.indent += 1;
        self.defer_stack.push(Vec::new());
        for stmt in &body.stmts {
            self.emit_stmt(stmt)?;
        }
        self.emit_defers_for_current_scope()?;
        self.defer_stack.pop();
        if f.name == "main" && f.ret_type.is_none() {
            self.write_indent();
            self.out.push_str("return 0;\n");
        }
        self.indent -= 1;
        self.out.push_str("}\n\n");
        Ok(())
    }

    fn emit_block(&mut self, block: &Block) -> Result<(), String> {
        self.out.push_str("{\n");
        self.indent += 1;
        self.defer_stack.push(Vec::new());
        for stmt in &block.stmts {
            self.emit_stmt(stmt)?;
        }
        self.emit_defers_for_current_scope()?;
        self.defer_stack.pop();
        self.indent -= 1;
        self.write_indent();
        self.out.push('}');
        Ok(())
    }

    fn emit_defers_for_current_scope(&mut self) -> Result<(), String> {
        if let Some(defers) = self.defer_stack.last().cloned() {
            for stmt_str in defers.iter().rev() {
                self.write_indent();
                let _ = writeln!(self.out, "{stmt_str};");
            }
        }
        Ok(())
    }

    fn emit_all_defers_on_return(&mut self) -> Result<(), String> {
        let all: Vec<Vec<String>> = self.defer_stack.clone();
        for scope in all.iter().rev() {
            for stmt_str in scope.iter().rev() {
                self.write_indent();
                let _ = writeln!(self.out, "{stmt_str};");
            }
        }
        Ok(())
    }

    fn emit_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match stmt {
            Stmt::Binding {
                is_const,
                pattern,
                ty,
                value,
                ..
            } => {
                let name = match pattern {
                    Pattern::Ident(n) => n.clone(),
                    _ => return Err("Stage 1 codegen supports identifier bindings only".into()),
                };
                let c_ty = ty
                    .as_ref()
                    .map(|t| self.c_type(t))
                    .unwrap_or_else(|| self.infer_c_type(value));
                let val = self.emit_expr_str(value)?;
                self.write_indent();
                let qual = if *is_const { "const " } else { "" };
                let _ = writeln!(self.out, "{qual}{c_ty} {name} = {val};");
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                let lhs = self.emit_expr_str(target)?;
                let rhs = self.emit_expr_str(value)?;
                self.write_indent();
                let _ = writeln!(self.out, "{lhs} {op} {rhs};");
            }
            Stmt::Return(val, _) => {
                let val_str = match val {
                    Some(e) => Some(self.emit_expr_str(e)?),
                    None => None,
                };
                self.emit_all_defers_on_return()?;
                self.write_indent();
                match val_str {
                    Some(v) => {
                        let _ = writeln!(self.out, "return {v};");
                    }
                    None => self.out.push_str("return;\n"),
                }
            }
            Stmt::Defer(expr, _) => {
                let s = self.emit_expr_str(expr)?;
                if let Some(top) = self.defer_stack.last_mut() {
                    top.push(s);
                }
            }
            Stmt::Break(_) => {
                self.emit_defers_for_current_scope()?;
                self.write_indent();
                self.out.push_str("break;\n");
            }
            Stmt::Continue(_) => {
                self.emit_defers_for_current_scope()?;
                self.write_indent();
                self.out.push_str("continue;\n");
            }
            Stmt::If {
                cond,
                then_block,
                else_branch,
                ..
            } => {
                self.write_indent();
                self.emit_if(cond, then_block, else_branch.as_deref())?;
                self.out.push('\n');
            }
            Stmt::For {
                var_name,
                iter,
                body,
                ..
            } => {
                if let Expr::Range {
                    start,
                    end,
                    inclusive,
                } = iter
                {
                    let s = self.emit_expr_str(start)?;
                    let e = self.emit_expr_str(end)?;
                    let cmp = if *inclusive { "<=" } else { "<" };
                    self.write_indent();
                    let _ = write!(
                        self.out,
                        "for (int64_t {var_name} = {s}; {var_name} {cmp} {e}; {var_name}++) "
                    );
                    self.emit_block(body)?;
                    self.out.push('\n');
                } else {
                    return Err("Stage 1 `for` codegen supports integer ranges `a..b` / `a..=b`".into());
                }
            }
            Stmt::While { cond, body, .. } => {
                let c = self.emit_expr_str(cond)?;
                self.write_indent();
                let _ = write!(self.out, "while ({c}) ");
                self.emit_block(body)?;
                self.out.push('\n');
            }
            Stmt::Loop { body, .. } => {
                self.write_indent();
                self.out.push_str("while (1) ");
                self.emit_block(body)?;
                self.out.push('\n');
            }
            Stmt::Unsafe { body, .. } => {
                self.write_indent();
                self.emit_block(body)?;
                self.out.push('\n');
            }
            Stmt::Expr(expr, _) => {
                let s = self.emit_expr_str(expr)?;
                self.write_indent();
                let _ = writeln!(self.out, "{s};");
            }
            Stmt::Region {
                name, init, body, ..
            } => {
                let cap_expr = Self::extract_arena_cap(init);
                let cap_str = self.emit_expr_str(cap_expr)?;
                self.write_indent();
                self.out.push_str("{\n");
                self.indent += 1;
                self.write_indent();
                let _ = writeln!(self.out, "ZevArena {name} = zev_arena_new((size_t)({cap_str}));");
                self.active_regions.insert(name.clone());
                self.defer_stack.push(vec![format!("zev_arena_free(&{name})")]);
                for stmt in &body.stmts {
                    self.emit_stmt(stmt)?;
                }
                self.emit_defers_for_current_scope()?;
                self.defer_stack.pop();
                self.active_regions.remove(name);
                self.indent -= 1;
                self.write_indent();
                self.out.push_str("}\n");
            }
            Stmt::Match { .. } => {
                return Err("`match` codegen is planned for the next Stage 2 step".into());
            }
        }
        Ok(())
    }

    fn emit_if(
        &mut self,
        cond: &Expr,
        then_block: &Block,
        else_branch: Option<&Stmt>,
    ) -> Result<(), String> {
        let c = self.emit_expr_str(cond)?;
        let _ = write!(self.out, "if ({c}) ");
        self.emit_block(then_block)?;
        if let Some(Stmt::If {
            cond: e_cond,
            then_block: e_then,
            else_branch: e_else,
            ..
        }) = else_branch
        {
            if matches!(e_cond, Expr::Bool(true)) && e_else.is_none() {
                self.out.push_str(" else ");
                self.emit_block(e_then)?;
            } else {
                self.out.push_str(" else ");
                self.emit_if(e_cond, e_then, e_else.as_deref())?;
            }
        }
        Ok(())
    }

    fn emit_expr_str(&self, expr: &Expr) -> Result<String, String> {
        Ok(match expr {
            Expr::Int(n) => n
                .split('_')
                .filter(|p| {
                    !matches!(
                        *p,
                        "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "usize" | "isize"
                    )
                })
                .collect::<Vec<_>>()
                .join(""),
            Expr::Float(f) => f
                .split('_')
                .filter(|p| !matches!(*p, "f16" | "bf16" | "f32" | "f64"))
                .collect::<Vec<_>>()
                .join(""),
            Expr::String(s) => {
                let mut out = String::from("\"");
                for ch in s.chars() {
                    match ch {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\t' => out.push_str("\\t"),
                        '\0' => out.push_str("\\0"),
                        c => out.push(c),
                    }
                }
                out.push('"');
                out
            }
            Expr::Char(c) => format!("'{}'", c.escape_default()),
            Expr::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Expr::Ident(name) => {
                if self.mut_vars.contains(name) {
                    format!("(*{name})")
                } else {
                    name.clone()
                }
            }
            Expr::Unary { op, expr } => {
                let inner = self.emit_expr_str(expr)?;
                match op.as_str() {
                    "not" => format!("(!({inner}))"),
                    "mut" => {
                        if let Expr::Ident(n) = expr.as_ref() {
                            if self.mut_vars.contains(n) {
                                n.clone()
                            } else {
                                format!("(&{n})")
                            }
                        } else {
                            format!("(&({inner}))")
                        }
                    }
                    "move" => inner,
                    other => format!("({other}{inner})"),
                }
            }
            Expr::Binary { left, op, right } => {
                let l = self.emit_expr_str(left)?;
                let r = self.emit_expr_str(right)?;
                let c_op = match op.as_str() {
                    "and" => "&&",
                    "or" => "||",
                    other => other,
                };
                format!("({l} {c_op} {r})")
            }
            Expr::Cast { expr, ty } => {
                let inner = self.emit_expr_str(expr)?;
                let c_ty = self.c_type(ty);
                format!("(({c_ty})({inner}))")
            }
            Expr::StructLit { name, fields, .. } => {
                let mut parts = Vec::new();
                for (fname, fval) in fields {
                    let v = self.emit_expr_str(fval)?;
                    parts.push(format!(".{fname} = {v}"));
                }
                format!("({name}){{ {} }}", parts.join(", "))
            }
            Expr::Field { obj, name } => {
                if let Expr::Ident(base) = obj.as_ref() {
                    if self.mut_vars.contains(base) {
                        return Ok(format!("{base}->{name}"));
                    }
                }
                let o = self.emit_expr_str(obj)?;
                format!("{o}.{name}")
            }
            Expr::Index { obj, index } => {
                let o = self.emit_expr_str(obj)?;
                let i = self.emit_expr_str(index)?;
                format!("{o}[{i}]")
            }
            Expr::Call {
                callee,
                type_args,
                args,
            } => {
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Expr::Ident(mod_name) = obj.as_ref() {
                        if mod_name == "io" && (name == "println" || name == "print") {
                            return self.emit_io_print(name == "println", args);
                        }
                        if name == "alloc" && self.active_regions.contains(mod_name) {
                            let elem_c = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.c_type(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "uint8_t".to_string());
                            let count_s = args
                                .first()
                                .map(|a| self.emit_expr_str(&a.value))
                                .transpose()?
                                .unwrap_or_else(|| "1".to_string());
                            return Ok(format!(
                                "(({elem_c}*)zev_arena_alloc(&{mod_name}, sizeof({elem_c}) * (size_t)({count_s}), _Alignof({elem_c})))"
                            ));
                        }
                    }
                }
                let c = self.emit_expr_str(callee)?;
                let mut rendered_args = Vec::new();
                for a in args {
                    if a.intent == Intent::Mut {
                        if let Expr::Ident(n) = &a.value {
                            if self.mut_vars.contains(n) {
                                rendered_args.push(n.clone());
                            } else {
                                rendered_args.push(format!("&{n}"));
                            }
                            continue;
                        }
                    }
                    rendered_args.push(self.emit_expr_str(&a.value)?);
                }
                format!("{c}({})", rendered_args.join(", "))
            }
            _ => return Err("unsupported expression in Stage 1 codegen".into()),
        })
    }

    fn emit_io_print(&self, newline: bool, args: &[CallArg]) -> Result<String, String> {
        if args.is_empty() {
            return Ok(if newline {
                "printf(\"\\n\")".to_string()
            } else {
                "0".to_string()
            });
        }
        let arg = &args[0].value;
        let rendered = self.emit_expr_str(arg)?;
        let nl = if newline { "\\n" } else { "" };
        let fmt = match arg {
            Expr::String(_) => format!("\"%s{nl}\""),
            Expr::Float(_) => format!("\"%f{nl}\""),
            Expr::Bool(_) => format!("\"%d{nl}\""),
            _ => format!("\"%lld{nl}\""),
        };
        let cast = match arg {
            Expr::String(_) => rendered,
            Expr::Float(_) => format!("(double)({rendered})"),
            _ => format!("(long long)({rendered})"),
        };
        Ok(format!("printf({fmt}, {cast})"))
    }

    fn extract_arena_cap(expr: &Expr) -> &Expr {
        let inner = match expr {
            Expr::Try(e) => e.as_ref(),
            other => other,
        };
        if let Expr::Call { args, .. } = inner {
            if let Some(first) = args.first() {
                return &first.value;
            }
        }
        inner
    }

    fn infer_c_type(&self, expr: &Expr) -> String {
        match expr {
            Expr::Int(_) => "int32_t".to_string(),
            Expr::Float(_) => "double".to_string(),
            Expr::String(_) => "const char*".to_string(),
            Expr::Char(_) => "char".to_string(),
            Expr::Bool(_) => "bool".to_string(),
            Expr::StructLit { name, .. } => name.clone(),
            Expr::Call {
                callee, type_args, ..
            } => {
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if let Expr::Ident(rname) = obj.as_ref() {
                        if name == "alloc" && self.active_regions.contains(rname) {
                            let elem_c = type_args
                                .first()
                                .and_then(|a| match a {
                                    TypeArg::Type(t) => Some(self.c_type(t)),
                                    _ => None,
                                })
                                .unwrap_or_else(|| "uint8_t".to_string());
                            return format!("{elem_c}*");
                        }
                    }
                }
                "int64_t".to_string()
            }
            _ => "int64_t".to_string(),
        }
    }

    fn c_type(&self, ty: &TypeExpr) -> String {
        match ty {
            TypeExpr::Unit => "void".to_string(),
            TypeExpr::Named { name, .. } => match name.as_str() {
                "i8" => "int8_t".to_string(),
                "i16" => "int16_t".to_string(),
                "i32" => "int32_t".to_string(),
                "i64" => "int64_t".to_string(),
                "isize" => "intptr_t".to_string(),
                "u8" => "uint8_t".to_string(),
                "u16" => "uint16_t".to_string(),
                "u32" => "uint32_t".to_string(),
                "u64" => "uint64_t".to_string(),
                "usize" => "size_t".to_string(),
                "f32" => "float".to_string(),
                "f64" => "double".to_string(),
                "bool" => "bool".to_string(),
                "char" => "char".to_string(),
                "str" => "const char*".to_string(),
                other => other.to_string(),
            },
            TypeExpr::RawPtr { is_mut, inner } => {
                let c = self.c_type(inner);
                if *is_mut {
                    format!("{c}*")
                } else {
                    format!("const {c}*")
                }
            }
            _ => "int64_t".to_string(),
        }
    }
}
