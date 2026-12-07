use std::path::Path;
use std::time::Instant;

use zev_diag::{Diagnostic, escape_json, format_diagnostics_json};
use zev_sema::check_program;
use zev_syntax::ast::*;
use zev_syntax::{load_program_from_source, Lexer, Parser, TokenKind};

#[derive(Debug, Clone)]
pub struct SymbolInfo {
    pub name: String,
    pub kind: &'static str,
    pub ty: String,
    pub is_mut: bool,
    pub region: Option<String>,
    pub target: &'static str,
}

#[derive(Debug, Clone)]
pub struct InspectReport {
    pub file: String,
    pub line: usize,
    pub col: usize,
    pub elapsed_ms: f64,
    pub symbol: Option<SymbolInfo>,
    pub diagnostics: Vec<Diagnostic>,
}

impl InspectReport {
    pub fn to_json(&self) -> String {
        let sym_json = match &self.symbol {
            Some(s) => {
                let reg_json = match &s.region {
                    Some(r) => format!("\"{}\"", escape_json(r)),
                    None => "null".to_string(),
                };
                format!(
                    "{{\"name\":\"{}\",\"kind\":\"{}\",\"type\":\"{}\",\"is_mut\":{},\"region\":{},\"target\":\"{}\"}}",
                    escape_json(&s.name),
                    s.kind,
                    escape_json(&s.ty),
                    s.is_mut,
                    reg_json,
                    s.target
                )
            }
            None => "null".to_string(),
        };
        let diags_json: Vec<String> = self.diagnostics.iter().map(Diagnostic::to_json).collect();
        let status = if self.diagnostics.is_empty() {
            "ok"
        } else {
            "failed"
        };
        format!(
            "{{\"status\":\"{}\",\"file\":\"{}\",\"cursor\":{{\"line\":{},\"col\":{}}},\"compile_time_ms\":{:.3},\"symbol\":{},\"diagnostics\":[{}]}}",
            status,
            escape_json(&self.file),
            self.line,
            self.col,
            self.elapsed_ms,
            sym_json,
            diags_json.join(",")
        )
    }
}

pub fn check_source(file: &str, src: &str) -> (Program, Vec<Diagnostic>, f64) {
    let start = Instant::now();
    let deps = Path::new(file)
        .parent()
        .and_then(|p| crate::manifest::discover_manifest(p).ok().flatten())
        .and_then(|(root, m)| crate::manifest::resolve_dependencies(&root, &m).ok())
        .unwrap_or_default();
    let (prog, mut diags) = match load_program_from_source(Path::new(file), src, &deps) {
        Ok(res) => res,
        Err(e) => {
            let (tokens, mut d) = Lexer::new(file, src).tokenize();
            let (p, pd) = Parser::new(file, &tokens).parse_program();
            d.extend(pd);
            d.push(Diagnostic::from_code(
                zev_diag::codes::SYNTAX_ERROR,
                file,
                zev_diag::Span::new(1, 1, 0, 0),
                e,
            ));
            (p, d)
        }
    };
    if diags.is_empty() {
        diags.extend(check_program(file, &prog));
    }
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    (prog, diags, elapsed_ms)
}

pub fn check_json(file: &str, src: &str) -> String {
    let (prog, diags, elapsed_ms) = check_source(file, src);
    format_diagnostics_json(file, &diags, elapsed_ms, prog.items.len())
}

pub fn ident_at_cursor(file: &str, src: &str, line: usize, col: usize) -> Option<String> {
    let (tokens, _) = Lexer::new(file, src).tokenize();
    tokens.iter().find_map(|t| {
        if t.span.line == line {
            let len = src
                .get(t.span.start..t.span.end)
                .map(|s| s.chars().count())
                .unwrap_or(1)
                .max(1);
            if col >= t.span.col && col <= t.span.col + len {
                if let TokenKind::Ident(name) = &t.kind {
                    return Some(name.clone());
                }
            }
        }
        None
    })
}

pub fn inspect_at(file: &str, src: &str, line: usize, col: usize) -> InspectReport {
    let start = Instant::now();
    let ident = ident_at_cursor(file, src, line, col);
    let (prog, diags, _) = check_source(file, src);

    let symbol = ident.and_then(|name| find_symbol_info(&prog, &name, line));
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

    InspectReport {
        file: file.to_string(),
        line,
        col,
        elapsed_ms,
        symbol,
        diagnostics: diags,
    }
}

pub fn definition_json(file: &str, src: &str, line: usize, col: usize) -> String {
    let Some(name) = ident_at_cursor(file, src, line, col) else {
        return "{\"location\":null}".to_string();
    };
    let (tokens, _) = Lexer::new(file, src).tokenize();
    let (local_prog, _) = Parser::new(file, &tokens).parse_program();

    if let Some(span) = find_definition_span(&local_prog, &name, line) {
        return format!(
            "{{\"location\":{{\"file\":\"{}\",\"line\":{},\"col\":{}}}}}",
            escape_json(file),
            span.line,
            span.col
        );
    }
    "{\"location\":null}".to_string()
}

fn find_definition_span(prog: &Program, name: &str, cursor_line: usize) -> Option<zev_diag::Span> {
    // Check local bindings/params in the enclosing function first
    let mut best_fn: Option<&FnDecl> = None;
    for item in &prog.items {
        if let Item::Fn(f) = item {
            if f.span.line <= cursor_line
                && best_fn.is_none_or(|b| f.span.line >= b.span.line)
            {
                best_fn = Some(f);
            }
        }
    }
    if let Some(f) = best_fn {
        for p in &f.params {
            if p.name == name {
                return Some(p.span);
            }
        }
        if let Some(body) = &f.body {
            if let Some(sp) = find_binding_span_in_block(body, name, cursor_line) {
                return Some(sp);
            }
        }
    }

    // Check top-level items & impl methods
    for item in &prog.items {
        match item {
            Item::Fn(f) if f.name == name => return Some(f.span),
            Item::Struct(s) if s.name == name => return Some(s.span),
            Item::Enum(e) if e.name == name => return Some(e.span),
            Item::Trait(t) if t.name == name => return Some(t.span),
            Item::Const { name: cname, span, .. } if cname == name => return Some(*span),
            Item::Impl(im) => {
                for m in &im.methods {
                    if m.name == name {
                        return Some(m.span);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn find_binding_span_in_block(
    block: &Block,
    name: &str,
    cursor_line: usize,
) -> Option<zev_diag::Span> {
    let mut found = None;
    for stmt in &block.stmts {
        match stmt {
            Stmt::Binding {
                pattern: Pattern::Ident(vname),
                span,
                ..
            } if span.line <= cursor_line && vname == name => {
                found = Some(*span);
            }
            Stmt::Region {
                name: rname,
                body,
                span,
                ..
            } if span.line <= cursor_line => {
                if rname == name {
                    found = Some(*span);
                }
                if let Some(inner) = find_binding_span_in_block(body, name, cursor_line) {
                    found = Some(inner);
                }
            }
            Stmt::If {
                then_block,
                else_branch,
                span,
                ..
            } if span.line <= cursor_line => {
                if let Some(inner) = find_binding_span_in_block(then_block, name, cursor_line) {
                    found = Some(inner);
                }
                if let Some(eb) = else_branch {
                    match eb.as_ref() {
                        Stmt::Unsafe { body: b, .. } => {
                            if let Some(inner) = find_binding_span_in_block(b, name, cursor_line) {
                                found = Some(inner);
                            }
                        }
                        other => {
                            let tmp_block = Block {
                                stmts: vec![other.clone()],
                                span: *span,
                            };
                            if let Some(inner) =
                                find_binding_span_in_block(&tmp_block, name, cursor_line)
                            {
                                found = Some(inner);
                            }
                        }
                    }
                }
            }
            Stmt::While { body, span, .. } | Stmt::Unsafe { body, span, .. }
                if span.line <= cursor_line =>
            {
                if let Some(inner) = find_binding_span_in_block(body, name, cursor_line) {
                    found = Some(inner);
                }
            }
            Stmt::For {
                var_name,
                body,
                span,
                ..
            } if span.line <= cursor_line => {
                if var_name == name {
                    found = Some(*span);
                }
                if let Some(inner) = find_binding_span_in_block(body, name, cursor_line) {
                    found = Some(inner);
                }
            }
            _ => {}
        }
    }
    found
}

pub fn symbols_json(file: &str, src: &str) -> String {
    let (tokens, _) = Lexer::new(file, src).tokenize();
    let (prog, _) = Parser::new(file, &tokens).parse_program();
    let mut entries = Vec::new();
    for item in &prog.items {
        match item {
            Item::Fn(f) => {
                let ret = f
                    .ret_type
                    .as_ref()
                    .map(format_type)
                    .unwrap_or_else(|| "()".to_string());
                let end_line = f.body.as_ref().map(|b| b.span.line.max(f.span.line)).unwrap_or(f.span.line);
                entries.push(format!(
                    "{{\"name\":\"{}\",\"kind\":\"function\",\"detail\":\"fn(...) -> {}\",\"line\":{},\"col\":{},\"end_line\":{},\"children\":[]}}",
                    escape_json(&f.name),
                    escape_json(&ret),
                    f.span.line,
                    f.span.col,
                    end_line
                ));
            }
            Item::Struct(s) => {
                let children: Vec<String> = s
                    .fields
                    .iter()
                    .map(|fld| {
                        format!(
                            "{{\"name\":\"{}\",\"kind\":\"field\",\"detail\":\"{}\",\"line\":{},\"col\":{},\"end_line\":{},\"children\":[]}}",
                            escape_json(&fld.name),
                            escape_json(&format_type(&fld.ty)),
                            fld.span.line,
                            fld.span.col,
                            fld.span.line
                        )
                    })
                    .collect();
                entries.push(format!(
                    "{{\"name\":\"{}\",\"kind\":\"struct\",\"detail\":\"struct\",\"line\":{},\"col\":{},\"end_line\":{},\"children\":[{}]}}",
                    escape_json(&s.name),
                    s.span.line,
                    s.span.col,
                    s.span.line,
                    children.join(",")
                ));
            }
            Item::Enum(e) => {
                let children: Vec<String> = e
                    .variants
                    .iter()
                    .map(|v| {
                        format!(
                            "{{\"name\":\"{}\",\"kind\":\"enum_member\",\"detail\":\"variant\",\"line\":{},\"col\":{},\"end_line\":{},\"children\":[]}}",
                            escape_json(&v.name),
                            v.span.line,
                            v.span.col,
                            v.span.line
                        )
                    })
                    .collect();
                entries.push(format!(
                    "{{\"name\":\"{}\",\"kind\":\"enum\",\"detail\":\"enum\",\"line\":{},\"col\":{},\"end_line\":{},\"children\":[{}]}}",
                    escape_json(&e.name),
                    e.span.line,
                    e.span.col,
                    e.span.line,
                    children.join(",")
                ));
            }
            Item::Trait(t) => {
                entries.push(format!(
                    "{{\"name\":\"{}\",\"kind\":\"interface\",\"detail\":\"trait\",\"line\":{},\"col\":{},\"end_line\":{},\"children\":[]}}",
                    escape_json(&t.name),
                    t.span.line,
                    t.span.col,
                    t.span.line
                ));
            }
            Item::Const { name, span, .. } => {
                entries.push(format!(
                    "{{\"name\":\"{}\",\"kind\":\"constant\",\"detail\":\"const\",\"line\":{},\"col\":{},\"end_line\":{},\"children\":[]}}",
                    escape_json(name),
                    span.line,
                    span.col,
                    span.line
                ));
            }
            Item::Impl(im) => {
                let target_name = format_type(&im.target);
                let children: Vec<String> = im
                    .methods
                    .iter()
                    .map(|m| {
                        let ret = m
                            .ret_type
                            .as_ref()
                            .map(format_type)
                            .unwrap_or_else(|| "()".to_string());
                        format!(
                            "{{\"name\":\"{}\",\"kind\":\"method\",\"detail\":\"fn(...) -> {}\",\"line\":{},\"col\":{},\"end_line\":{},\"children\":[]}}",
                            escape_json(&m.name),
                            escape_json(&ret),
                            m.span.line,
                            m.span.col,
                            m.span.line
                        )
                    })
                    .collect();
                entries.push(format!(
                    "{{\"name\":\"impl {}\",\"kind\":\"class\",\"detail\":\"impl\",\"line\":{},\"col\":{},\"end_line\":{},\"children\":[{}]}}",
                    escape_json(&target_name),
                    im.span.line,
                    im.span.col,
                    im.span.line,
                    children.join(",")
                ));
            }
            _ => {}
        }
    }
    format!("{{\"symbols\":[{}]}}", entries.join(","))
}

pub fn complete_json(file: &str, src: &str, line: usize, col: usize) -> String {
    let (tokens, _) = Lexer::new(file, src).tokenize();
    let (prog, _, _) = check_source(file, src);

    // Check if cursor is right after `<ident>.`
    let dot_receiver = tokens
        .windows(2)
        .filter(|w| w[1].span.line == line && w[1].span.col <= col && col <= w[1].span.col + 2)
        .last()
        .and_then(|w| {
            if matches!(w[1].kind, TokenKind::Dot) {
                if let TokenKind::Ident(recv) = &w[0].kind {
                    return Some(recv.clone());
                }
            }
            None
        });

    let mut items: Vec<(String, &'static str, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push_item = |label: String, kind: &'static str, detail: String| {
        if seen.insert(label.clone()) {
            items.push((label, kind, detail));
        }
    };

    if let Some(recv) = dot_receiver {
        let recv_ty = find_symbol_info(&prog, &recv, line).map(|s| s.ty).unwrap_or(recv);
        let base_ty = recv_ty.split('<').next().unwrap_or(&recv_ty).trim();
        for item in &prog.items {
            match item {
                Item::Struct(s) if s.name == base_ty => {
                    for fld in &s.fields {
                        push_item(fld.name.clone(), "field", format_type(&fld.ty));
                    }
                }
                Item::Impl(im) if format_type(&im.target).split('<').next().unwrap_or("") == base_ty => {
                    for m in &im.methods {
                        let ret = m.ret_type.as_ref().map(format_type).unwrap_or_else(|| "()".to_string());
                        push_item(m.name.clone(), "method", format!("fn(...) -> {ret}"));
                    }
                }
                Item::Enum(e) if e.name == base_ty => {
                    for v in &e.variants {
                        push_item(v.name.clone(), "enum_member", e.name.clone());
                    }
                }
                _ => {}
            }
        }
    } else {
        for item in &prog.items {
            match item {
                Item::Fn(f) => {
                    let ret = f.ret_type.as_ref().map(format_type).unwrap_or_else(|| "()".to_string());
                    push_item(f.name.clone(), "function", format!("fn(...) -> {ret}"));
                }
                Item::Struct(s) => push_item(s.name.clone(), "struct", "struct".to_string()),
                Item::Enum(e) => push_item(e.name.clone(), "enum", "enum".to_string()),
                Item::Trait(t) => push_item(t.name.clone(), "interface", "trait".to_string()),
                Item::Const { name, ty, .. } => push_item(
                    name.clone(),
                    "constant",
                    ty.as_ref().map(format_type).unwrap_or_else(|| "const".to_string()),
                ),
                _ => {}
            }
        }
        for kw in [
            "fn", "let", "var", "const", "struct", "enum", "trait", "impl", "region",
            "match", "if", "else", "while", "for", "return", "defer", "unsafe", "use",
            "pub", "mut", "move", "and", "or", "not", "true", "false", "ok", "err",
        ] {
            push_item(kw.to_string(), "keyword", "keyword".to_string());
        }
    }

    let json_items: Vec<String> = items
        .into_iter()
        .map(|(l, k, d)| {
            format!(
                "{{\"label\":\"{}\",\"kind\":\"{}\",\"detail\":\"{}\"}}",
                escape_json(&l),
                k,
                escape_json(&d)
            )
        })
        .collect();
    format!("{{\"items\":[{}]}}", json_items.join(","))
}

fn find_symbol_info(prog: &Program, name: &str, line: usize) -> Option<SymbolInfo> {
    // Check top-level items first
    for item in &prog.items {
        match item {
            Item::Fn(f) => {
                if f.name == name {
                    let target = fn_target_str(&f.attrs);
                    let ret = f
                        .ret_type
                        .as_ref()
                        .map(format_type)
                        .unwrap_or_else(|| "()".to_string());
                    return Some(SymbolInfo {
                        name: name.to_string(),
                        kind: "function",
                        ty: format!("fn(...) -> {ret}"),
                        is_mut: false,
                        region: None,
                        target,
                    });
                }
                if let Some(body) = &f.body {
                    let target = fn_target_str(&f.attrs);
                    // Check params if cursor is inside or after function header
                    if line >= f.span.line {
                        for p in &f.params {
                            if p.name == name {
                                return Some(SymbolInfo {
                                    name: name.to_string(),
                                    kind: "parameter",
                                    ty: p
                                        .ty
                                        .as_ref()
                                        .map(format_type)
                                        .unwrap_or_else(|| "Self".to_string()),
                                    is_mut: p.intent == Intent::Mut,
                                    region: None,
                                    target,
                                });
                            }
                        }
                        if let Some(sym) = search_block(body, name, line, target, None) {
                            return Some(sym);
                        }
                    }
                }
            }
            Item::Struct(s) if s.name == name => {
                return Some(SymbolInfo {
                    name: name.to_string(),
                    kind: "struct",
                    ty: s.name.clone(),
                    is_mut: false,
                    region: None,
                    target: "cpu",
                });
            }
            Item::Enum(e) if e.name == name => {
                return Some(SymbolInfo {
                    name: name.to_string(),
                    kind: "enum",
                    ty: e.name.clone(),
                    is_mut: false,
                    region: None,
                    target: "cpu",
                });
            }
            _ => {}
        }
    }
    None
}

fn search_block(
    block: &Block,
    name: &str,
    line: usize,
    target: &'static str,
    active_region: Option<&str>,
) -> Option<SymbolInfo> {
    let mut found: Option<SymbolInfo> = None;
    for stmt in &block.stmts {
        match stmt {
            Stmt::Binding {
                is_var,
                pattern: Pattern::Ident(var_name),
                ty,
                value,
                span,
                ..
            } if span.line <= line => {
                if var_name == name {
                    let ty_str = ty
                        .as_ref()
                        .map(format_type)
                        .unwrap_or_else(|| infer_expr_type_name(value));
                    found = Some(SymbolInfo {
                        name: name.to_string(),
                        kind: "variable",
                        ty: ty_str,
                        is_mut: *is_var,
                        region: active_region.map(str::to_string),
                        target,
                    });
                }
            }
            Stmt::Region {
                name: reg_name,
                body,
                span,
                ..
            } if span.line <= line => {
                if reg_name == name {
                    found = Some(SymbolInfo {
                        name: name.to_string(),
                        kind: "region",
                        ty: "Arena".to_string(),
                        is_mut: false,
                        region: Some(reg_name.clone()),
                        target,
                    });
                }
                if let Some(inner) = search_block(body, name, line, target, Some(reg_name)) {
                    found = Some(inner);
                }
            }
            Stmt::If {
                then_block,
                else_branch,
                ..
            } => {
                if let Some(inner) = search_block(then_block, name, line, target, active_region) {
                    found = Some(inner);
                }
                if let Some(eb) = else_branch {
                    if let Stmt::If { then_block: eb_blk, .. } = eb.as_ref() {
                        if let Some(inner) =
                            search_block(eb_blk, name, line, target, active_region)
                        {
                            found = Some(inner);
                        }
                    }
                }
            }
            Stmt::For {
                var_name,
                body,
                span,
                ..
            } if span.line <= line => {
                if var_name == name {
                    found = Some(SymbolInfo {
                        name: name.to_string(),
                        kind: "loop_var",
                        ty: "i64".to_string(),
                        is_mut: false,
                        region: active_region.map(str::to_string),
                        target,
                    });
                }
                if let Some(inner) = search_block(body, name, line, target, active_region) {
                    found = Some(inner);
                }
            }
            Stmt::While { body, .. } | Stmt::Loop { body, .. } | Stmt::Unsafe { body, .. } => {
                if let Some(inner) = search_block(body, name, line, target, active_region) {
                    found = Some(inner);
                }
            }
            _ => {}
        }
    }
    found
}

fn fn_target_str(attrs: &[Attr]) -> &'static str {
    for a in attrs {
        match a.name.as_str() {
            "gpu" => return "gpu",
            "npu" => return "npu",
            _ => {}
        }
    }
    "cpu"
}

fn infer_expr_type_name(expr: &Expr) -> String {
    match expr {
        Expr::Int(_) => "i32".to_string(),
        Expr::Float(_) => "f64".to_string(),
        Expr::String(_) | Expr::FString(_) => "str".to_string(),
        Expr::Bool(_) => "bool".to_string(),
        Expr::Char(_) => "char".to_string(),
        Expr::StructLit { name, .. } => name.clone(),
        _ => "<inferred>".to_string(),
    }
}

fn format_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Unit => "()".to_string(),
        TypeExpr::Never => "!".to_string(),
        TypeExpr::SelfType => "Self".to_string(),
        TypeExpr::Named { name, args } => {
            if args.is_empty() {
                name.clone()
            } else {
                let parts: Vec<String> = args
                    .iter()
                    .map(|a| match a {
                        TypeArg::Type(t) => format_type(t),
                        TypeArg::Int(n) => n.clone(),
                    })
                    .collect();
                format!("{name}<{}>", parts.join(", "))
            }
        }
        TypeExpr::View { region, inner } => match region {
            Some(r) => format!("view<{r}> {}", format_type(inner)),
            None => format!("view {}", format_type(inner)),
        },
        TypeExpr::ErrorUnion { ok, err } => format!("{} ! {}", format_type(ok), format_type(err)),
        _ => "<type>".to_string(),
    }
}
