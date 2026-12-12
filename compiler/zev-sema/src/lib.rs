#![allow(dead_code)]

mod checker;
pub mod env;
pub mod types;

use std::collections::HashMap;

use zev_diag::Diagnostic;
use zev_syntax::ast::Program;

use crate::checker::Checker;
use crate::env::StructInfo;
use crate::types::{FnSig, Type};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone)]
pub struct TypedProgram {
    pub program: Program,
    pub fn_sigs: HashMap<String, FnSig>,
    pub structs: HashMap<String, StructInfo>,
    pub expr_types: HashMap<usize, Type>,
    pub try_conversions: HashMap<usize, String>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn check_program_typed(file: &str, program: &Program) -> TypedProgram {
    let owned = program.clone();
    let mut checker = Checker::new(file);
    checker.check_program(&owned);
    TypedProgram {
        program: owned,
        fn_sigs: checker.env.functions,
        structs: checker.env.structs,
        expr_types: checker.expr_types,
        try_conversions: checker.try_conversions,
        diagnostics: checker.diagnostics,
    }
}

pub fn check_program(file: &str, program: &Program) -> Vec<Diagnostic> {
    let mut checker = Checker::new(file);
    checker.check_program(program);
    checker.diagnostics
}
