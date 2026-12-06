#![allow(dead_code)]

mod checker;
pub mod env;
pub mod types;

use zev_diag::Diagnostic;
use zev_syntax::ast::Program;

use crate::checker::Checker;

pub fn check_program(file: &str, program: &Program) -> Vec<Diagnostic> {
    let mut checker = Checker::new(file);
    checker.check_program(program);
    checker.diagnostics
}
