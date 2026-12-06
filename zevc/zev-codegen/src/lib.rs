#![allow(dead_code)]

mod c_emit;

use std::fs;
use std::path::Path;
use std::process::Command;

use zev_syntax::ast::{Block, Item, Program};

pub use c_emit::emit_c;

pub fn collect_test_names(program: &Program) -> Vec<String> {
    program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(f) if f.attrs.iter().any(|a| a.name == "test") => Some(f.name.clone()),
            _ => None,
        })
        .collect()
}

pub fn compile_tests_to_native(
    program: &Program,
    output_bin: &Path,
) -> Result<Vec<String>, String> {
    let tests = collect_test_names(program);
    let mut test_prog = program.clone();
    test_prog
        .items
        .retain(|item| !matches!(item, Item::Fn(f) if f.name == "main"));

    let mut stmts = Vec::new();
    let span = zev_diag::Span::new(1, 1, 0, 0);
    for t in &tests {
        stmts.push(zev_syntax::ast::Stmt::Expr(
            zev_syntax::ast::Expr::Call {
                callee: Box::new(zev_syntax::ast::Expr::Ident(t.clone())),
                type_args: Vec::new(),
                args: Vec::new(),
            },
            span,
        ));
    }
    test_prog.items.push(Item::Fn(zev_syntax::ast::FnDecl {
        attrs: Vec::new(),
        is_pub: true,
        name: "main".to_string(),
        generics: Vec::new(),
        params: Vec::new(),
        ret_type: None,
        contracts: Vec::new(),
        body: Some(Block { stmts, span }),
        span,
    }));

    compile_to_native(&test_prog, output_bin, false)?;
    Ok(tests)
}

pub fn compile_to_native(
    program: &Program,
    output_bin: &Path,
    emit_c_only: bool,
) -> Result<(), String> {
    let c_source = emit_c(program)?;
    if emit_c_only {
        fs::write(output_bin, &c_source)
            .map_err(|e| format!("failed to write C output `{}`: {e}", output_bin.display()))?;
        return Ok(());
    }

    let tmp_c = std::env::temp_dir().join(format!(
        "zev_stage1_{}_{}.c",
        std::process::id(),
        output_bin
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("out")
    ));
    fs::write(&tmp_c, &c_source)
        .map_err(|e| format!("failed to write temp C file `{}`: {e}", tmp_c.display()))?;

    let cc = if Command::new("clang").arg("--version").output().is_ok() {
        "clang"
    } else {
        "cc"
    };

    let status = Command::new(cc)
        .arg("-std=c11")
        .arg("-O2")
        .arg("-pthread")
        .arg("-Wno-parentheses-equality")
        .arg("-Wno-unused-value")
        .arg(&tmp_c)
        .arg("-o")
        .arg(output_bin)
        .status()
        .map_err(|e| format!("failed to invoke `{cc}`: {e}"))?;

    let _ = fs::remove_file(&tmp_c);

    if !status.success() {
        return Err(format!("`{cc}` exited with status {status}"));
    }
    Ok(())
}
