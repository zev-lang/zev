pub mod ast;
pub mod backend;
pub mod diag;
pub mod elf;
pub mod elf_obj;
pub mod fmt;
pub mod ir;
pub mod ir_lower;
pub mod ir_opt;
pub mod lexer;
pub mod loader;
pub mod lsp;
pub mod macho;
pub mod mono;
pub mod parser;
pub mod pe;
pub mod sema;
pub mod target;

use std::path::Path;

use ast::{Block, Expr, ExprKind, FuncDecl, Program, Stmt, Type};
use diag::{Diagnostic, Span};
use ir::IrModule;
pub use target::Target;

#[derive(Debug, Clone, Copy)]
pub struct CompileOptions {
    pub check_overflow: bool,
    pub optimize: bool,
    pub target: Target,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            check_overflow: true,
            optimize: true,
            target: Target::LinuxX86_64,
        }
    }
}

pub struct CompiledBinary {
    pub ir: IrModule,
    pub code: Vec<u8>,
    pub entry_offset: usize,
    pub elf_bytes: Vec<u8>,
    pub is_object: bool,
}

pub struct CompiledTest {
    pub name: String,
    pub elf_bytes: Vec<u8>,
}

pub fn check_source(source: &str) -> Result<IrModule, Vec<Diagnostic>> {
    let tokens = lexer::lex(source)?;
    let mut ast = parser::parse(tokens)?;
    mono::monomorphize(&mut ast)?;
    let sema_res = sema::check(&ast)?;
    let ir = ir_lower::lower(&ast, &sema_res, true);
    Ok(ir)
}

pub fn check_file(path: &Path) -> Result<IrModule, Vec<Diagnostic>> {
    let mut ast = loader::load_program(path)?;
    mono::monomorphize(&mut ast)?;
    let sema_res = sema::check(&ast)?;
    let ir = ir_lower::lower(&ast, &sema_res, true);
    Ok(ir)
}

pub fn compile_program(
    ast: &Program,
    opts: CompileOptions,
) -> Result<CompiledBinary, Vec<Diagnostic>> {
    let mut ast = ast.clone();
    mono::monomorphize(&mut ast)?;
    let sema_res = sema::check(&ast)?;
    let mut ir = ir_lower::lower(&ast, &sema_res, opts.check_overflow);
    if opts.optimize {
        ir_opt::optimize(&mut ir);
    }
    if !opts.target.supports_native_codegen() {
        return Err(vec![Diagnostic::new(
            "Z3002",
            format!(
                "native codegen for target '{}' is not implemented yet",
                opts.target
            ),
            Span::new(0, 0),
        )
        .with_help(
            "currently supported native backends: linux-x86_64, linux-aarch64, macos-x86_64, macos-aarch64, windows-x86_64",
        )]);
    }
    if !ir.externs.is_empty() {
        if opts.target != Target::LinuxX86_64 {
            return Err(vec![Diagnostic::new(
                "Z3002",
                format!(
                    "extern \"C\" object emission is currently supported on linux-x86_64 only (got '{}')",
                    opts.target
                ),
                Span::new(0, 0),
            )]);
        }
        let obj = backend::x86_64::compile_module_object(&ir)?;
        let elf_bytes = elf_obj::emit_elf64_object(&obj);
        return Ok(CompiledBinary {
            ir,
            code: obj.text,
            entry_offset: obj.main_offset as usize,
            elf_bytes,
            is_object: true,
        });
    }
    let (asm, elf_bytes) = match opts.target {
        Target::LinuxX86_64 => {
            let a = backend::x86_64::compile_module_for_target(&ir, opts.target)?;
            let b = elf::emit_elf64(&a.code, a.entry_offset);
            (a, b)
        }
        Target::MacosX86_64 => {
            let a = backend::x86_64::compile_module_for_target(&ir, opts.target)?;
            let b = macho::emit_macho64(&a.code, a.entry_offset);
            (a, b)
        }
        Target::WindowsX86_64 => {
            let a = backend::x86_64::compile_module_for_target(&ir, opts.target)?;
            let b = pe::emit_pe64(&a.code, a.entry_offset);
            (a, b)
        }
        Target::LinuxAarch64 => {
            let a = backend::aarch64::compile_module_for_target(&ir, opts.target)?;
            let b = elf::emit_elf64_aarch64(&a.code, a.entry_offset);
            (a, b)
        }
        Target::MacosAarch64 => {
            let a = backend::aarch64::compile_module_for_target(&ir, opts.target)?;
            let b = macho::emit_macho64_arm64(&a.code, a.entry_offset);
            (a, b)
        }
    };
    Ok(CompiledBinary {
        ir,
        code: asm.code,
        entry_offset: asm.entry_offset,
        elf_bytes,
        is_object: false,
    })
}

pub fn compile_source(
    source: &str,
    opts: CompileOptions,
) -> Result<CompiledBinary, Vec<Diagnostic>> {
    let tokens = lexer::lex(source)?;
    let ast = parser::parse(tokens)?;
    compile_program(&ast, opts)
}

pub fn compile_file(path: &Path, opts: CompileOptions) -> Result<CompiledBinary, Vec<Diagnostic>> {
    let ast = loader::load_program(path)?;
    compile_program(&ast, opts)
}

/// Compile every `@test` function in `path` (and its imports) into its own standalone ELF64 binary.
/// Each test passes when it exits with code 0.
pub fn compile_tests_file(
    path: &Path,
    opts: CompileOptions,
) -> Result<Vec<CompiledTest>, Vec<Diagnostic>> {
    let base_ast = loader::load_program(path)?;
    let test_fns: Vec<(String, Type)> = base_ast
        .functions
        .iter()
        .filter(|f| f.is_test)
        .map(|f| (f.name.clone(), f.ret_ty.clone()))
        .collect();

    let mut out = Vec::with_capacity(test_fns.len());
    for (name, ret_ty) in test_fns {
        let mut prog = base_ast.clone();
        // Drop any user-defined `main` so our synthetic test harness owns the entry point.
        prog.functions.retain(|f| f.name != "main");

        let call_expr = Expr {
            kind: ExprKind::Call {
                callee: name.clone(),
                type_args: Vec::new(),
                args: Vec::new(),
            },
            span: Span::new(0, 0),
        };
        let stmts = if ret_ty == Type::I64 {
            vec![Stmt::Return {
                value: Some(call_expr),
                span: Span::new(0, 0),
            }]
        } else {
            vec![
                Stmt::Expr {
                    expr: call_expr,
                    span: Span::new(0, 0),
                },
                Stmt::Return {
                    value: Some(Expr {
                        kind: ExprKind::Int(0),
                        span: Span::new(0, 0),
                    }),
                    span: Span::new(0, 0),
                },
            ]
        };

        prog.functions.push(FuncDecl {
            name: "main".to_string(),
            type_params: Vec::new(),
            params: Vec::new(),
            ret_ty: Type::I64,
            requires: Vec::new(),
            ensures: Vec::new(),
            is_test: false,
            body: Block {
                stmts,
                span: Span::new(0, 0),
            },
            span: Span::new(0, 0),
            file: None,
        });

        let bin = compile_program(&prog, opts)?;
        out.push(CompiledTest {
            name,
            elf_bytes: bin.elf_bytes,
        });
    }
    Ok(out)
}
