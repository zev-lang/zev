pub mod ast;
pub mod backend;
pub mod diag;
pub mod elf;
pub mod ir;
pub mod ir_lower;
pub mod ir_opt;
pub mod lexer;
pub mod parser;
pub mod sema;

use diag::Diagnostic;
use ir::IrModule;

#[derive(Debug, Clone, Copy)]
pub struct CompileOptions {
    pub check_overflow: bool,
    pub optimize: bool,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            check_overflow: true,
            optimize: true,
        }
    }
}

pub struct CompiledBinary {
    pub ir: IrModule,
    pub elf_bytes: Vec<u8>,
}

pub fn check_source(source: &str) -> Result<IrModule, Vec<Diagnostic>> {
    let tokens = lexer::lex(source)?;
    let ast = parser::parse(tokens)?;
    let sema_res = sema::check(&ast)?;
    let ir = ir_lower::lower(&ast, &sema_res, true);
    Ok(ir)
}

pub fn compile_source(source: &str, opts: CompileOptions) -> Result<CompiledBinary, Vec<Diagnostic>> {
    let tokens = lexer::lex(source)?;
    let ast = parser::parse(tokens)?;
    let sema_res = sema::check(&ast)?;
    let mut ir = ir_lower::lower(&ast, &sema_res, opts.check_overflow);
    if opts.optimize {
        ir_opt::optimize(&mut ir);
    }
    let asm = backend::x86_64::compile_module(&ir)?;
    let elf_bytes = elf::emit_elf64(&asm.code, asm.entry_offset);
    Ok(CompiledBinary { ir, elf_bytes })
}
