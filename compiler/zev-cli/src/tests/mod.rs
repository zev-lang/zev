use std::fs;
use std::process::Command;

use super::*;
use zev_codegen::{
    compile_benches_to_native, compile_lib_with_options, compile_to_native, compile_with_options,
    BuildOptions,
};
use zev_sema::check_program;
use zev_syntax::{
    ast, format_program, load_program_with_deps, load_program_with_imports, Lexer, Parser,
};

pub(super) fn parse_ok(src: &str) -> ast::Program {
    let (tokens, lex_diags) = Lexer::new("test.zev", src).tokenize();
    assert!(lex_diags.is_empty(), "lex errors: {lex_diags:?}");
    let (prog, parse_diags) = Parser::new("test.zev", &tokens).parse_program();
    assert!(parse_diags.is_empty(), "parse errors: {parse_diags:?}");
    prog
}

pub(super) fn check_diags(src: &str) -> Vec<zev_diag::Diagnostic> {
    let prog = parse_ok(src);
    check_program("test.zev", &prog)
}

pub(super) fn norm_stdout(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .replace("\r\n", "\n")
        .trim()
        .to_string()
}

mod cli_pkg_std;
mod codegen_control_flow;
mod codegen_core;
mod codegen_gpu_concurrency;
mod sema_e2e;
mod syntax_fmt_docs;
