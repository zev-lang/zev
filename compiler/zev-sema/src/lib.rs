#![allow(dead_code)]

mod checker;
pub mod env;
pub mod types;

use std::collections::HashMap;

use zev_diag::Diagnostic;
use zev_syntax::ast::Program;

use crate::checker::Checker;
use crate::env::StructInfo;
use crate::types::FnSig;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone)]
pub struct TypedProgram {
    pub program: Program,
    pub fn_sigs: HashMap<String, FnSig>,
    pub structs: HashMap<String, StructInfo>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn check_program_typed(file: &str, program: &Program) -> TypedProgram {
    let mut checker = Checker::new(file);
    checker.check_program(program);
    TypedProgram {
        program: program.clone(),
        fn_sigs: checker.env.functions,
        structs: checker.env.structs,
        diagnostics: checker.diagnostics,
    }
}

pub fn check_program(file: &str, program: &Program) -> Vec<Diagnostic> {
    let mut checker = Checker::new(file);
    checker.check_program(program);
    checker.diagnostics
}
