use std::collections::HashSet;
use std::fmt::Write;

use zev_syntax::ast::*;

#[cfg(test)]
pub fn render_markdown_docs(file: &str, prog: &Program) -> String {
    let mut seen = HashSet::new();
    render_markdown_docs_dedup(file, prog, &mut seen)
}

pub fn render_markdown_docs_dedup(
    file: &str,
    prog: &Program,
    seen: &mut HashSet<String>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# `{file}`\n");

    for item in &prog.items {
        match item {
            Item::Struct(s) if s.is_pub => {
                if !seen.insert(format!("struct:{}", s.name)) {
                    continue;
                }
                let doc = collect_preceding_docs(&prog.comments, s.span.line);
                let _ = writeln!(out, "## `struct {}`", s.name);
                if !doc.is_empty() {
                    let _ = writeln!(out, "\n{doc}");
                }
                if !s.fields.is_empty() {
                    out.push_str("\n**Fields:**\n");
                    for f in &s.fields {
                        let _ = writeln!(out, "- `{}`: `{}`", f.name, zev_syntax::fmt::format_type_expr(&f.ty));
                    }
                }
                out.push('\n');
            }
            Item::Enum(e) if e.is_pub => {
                if !seen.insert(format!("enum:{}", e.name)) {
                    continue;
                }
                let doc = collect_preceding_docs(&prog.comments, e.span.line);
                let _ = writeln!(out, "## `enum {}`", e.name);
                if !doc.is_empty() {
                    let _ = writeln!(out, "\n{doc}");
                }
                out.push_str("\n**Variants:**\n");
                for v in &e.variants {
                    let _ = writeln!(out, "- `{}`", v.name);
                }
                out.push('\n');
            }
            Item::Trait(t) if t.is_pub => {
                if !seen.insert(format!("trait:{}", t.name)) {
                    continue;
                }
                let doc = collect_preceding_docs(&prog.comments, t.span.line);
                let _ = writeln!(out, "## `trait {}`", t.name);
                if !doc.is_empty() {
                    let _ = writeln!(out, "\n{doc}");
                }
                for m in &t.methods {
                    let _ = writeln!(out, "- `{}`", fmt_fn_sig(m));
                }
                out.push('\n');
            }
            Item::Impl(im) => {
                let pub_methods: Vec<&FnDecl> =
                    im.methods.iter().filter(|m| m.is_pub).collect();
                if pub_methods.is_empty() {
                    continue;
                }
                let target_str = zev_syntax::fmt::format_type_expr(&im.target);
                let heading = if let Some(tr) = &im.trait_name {
                    format!("impl {tr} for {target_str}")
                } else {
                    format!("impl {target_str}")
                };
                if !seen.insert(format!("impl:{heading}")) {
                    continue;
                }
                let _ = writeln!(out, "## `{heading}`\n");
                for m in pub_methods {
                    let doc = collect_preceding_docs(&prog.comments, m.span.line);
                    let _ = writeln!(out, "- `{}`", fmt_fn_sig(m));
                    if !doc.is_empty() {
                        let _ = writeln!(out, "  {doc}");
                    }
                }
                out.push('\n');
            }
            Item::Fn(f) if f.is_pub && f.module_name.is_none() => {
                let sig = fmt_fn_sig(f);
                if !seen.insert(format!("fn:{sig}")) {
                    continue;
                }
                let doc = collect_preceding_docs(&prog.comments, f.span.line);
                let _ = writeln!(out, "## `{sig}`");
                if !doc.is_empty() {
                    let _ = writeln!(out, "\n{doc}");
                }
                out.push('\n');
            }
            _ => {}
        }
    }

    out
}

fn collect_preceding_docs(comments: &[Comment], item_line: usize) -> String {
    let mut lines = Vec::new();
    let mut target = item_line.saturating_sub(1);
    while target >= 1 {
        if let Some(c) = comments
            .iter()
            .find(|c| c.line == target && c.is_doc)
        {
            lines.push(c.text.trim_start_matches("///").trim().to_string());
            target = target.saturating_sub(1);
        } else {
            break;
        }
    }
    lines.reverse();
    lines.join("\n")
}

fn fmt_fn_sig(f: &FnDecl) -> String {
    let params: Vec<String> = f
        .params
        .iter()
        .map(|p| {
            let mut s = String::new();
            match p.intent {
                Intent::Mut => s.push_str("mut "),
                Intent::Move => s.push_str("move "),
                Intent::Borrow => {}
            }
            s.push_str(&p.name);
            if let Some(t) = &p.ty {
                s.push_str(": ");
                s.push_str(&zev_syntax::fmt::format_type_expr(t));
            }
            s
        })
        .collect();
    let ret = f
        .ret_type
        .as_ref()
        .map(|t| format!(" -> {}", zev_syntax::fmt::format_type_expr(t)))
        .unwrap_or_default();
    format!("fn {}({}){}", f.name, params.join(", "), ret)
}
