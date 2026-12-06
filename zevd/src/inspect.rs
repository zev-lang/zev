use std::collections::HashMap;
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
    let (prog, mut diags) = match load_program_from_source(Path::new(file), src, &HashMap::new()) {
        Ok(res) => res,
        Err(_) => {
            let (tokens, mut d) = Lexer::new(file, src).tokenize();
            let (p, pd) = Parser::new(file, &tokens).parse_program();
            d.extend(pd);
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

pub fn inspect_at(file: &str, src: &str, line: usize, col: usize) -> InspectReport {
    let start = Instant::now();
    let (tokens, _) = Lexer::new(file, src).tokenize();
    let ident_at_cursor = tokens.iter().find_map(|t| {
        if t.span.line == line {
            let len = t.span.end.saturating_sub(t.span.start).max(1);
            if col >= t.span.col && col <= t.span.col + len {
                if let TokenKind::Ident(name) = &t.kind {
                    return Some(name.clone());
                }
            }
        }
        None
    });

    let (prog, diags, _) = check_source(file, src);

    let symbol = ident_at_cursor.and_then(|name| find_symbol_info(&prog, &name, line));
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
        Expr::String(_) => "str".to_string(),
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
