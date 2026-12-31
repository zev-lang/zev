pub(crate) mod ast;
pub(crate) mod backend;
pub(crate) mod builtins;
pub(crate) mod consts;
pub(crate) mod derive;
pub mod diag;
pub mod doc;
pub mod fmt;
pub mod format;
pub mod ir;
pub(crate) mod ir_lower;
pub(crate) mod ir_opt;
pub(crate) mod lexer;
pub(crate) mod loader;
pub mod lsp;
pub mod manifest;
pub(crate) mod mono;
pub(crate) mod parser;
pub(crate) mod sema;
pub mod target;

use std::path::Path;

use ast::{Block, Expr, ExprKind, FuncDecl, Program, Stmt, Type};
use diag::{Diagnostic, Span};
pub use format::elf;
pub use format::write_executable;
use format::{coff_obj, elf_obj, macho, macho_obj, pe};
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
    pub bytes: Vec<u8>,
    pub is_object: bool,
}

pub struct CompiledTest {
    pub name: String,
    pub bytes: Vec<u8>,
}

pub fn check_source(source: &str) -> Result<IrModule, Vec<Diagnostic>> {
    check_source_with(source, CompileOptions::default())
}

pub fn check_source_with(source: &str, opts: CompileOptions) -> Result<IrModule, Vec<Diagnostic>> {
    let tokens = lexer::lex(source)?;
    let mut ast = parser::parse(tokens)?;
    derive::expand_derives(&mut ast);
    consts::expand_consts(&mut ast)?;
    mono::monomorphize(&mut ast)?;
    let sema_res = sema::check(&ast)?;
    let ir = ir_lower::lower(&ast, &sema_res, opts.check_overflow);
    Ok(ir)
}

pub fn check_file(path: &Path) -> Result<IrModule, Vec<Diagnostic>> {
    check_file_with(path, CompileOptions::default())
}

pub fn collect_warnings_file(path: &Path) -> Vec<Diagnostic> {
    loader::load_program(path)
        .map(|ast| sema::collect_warnings(&ast))
        .unwrap_or_default()
}

pub fn is_library_path(path: &Path) -> bool {
    let s = path.to_string_lossy().replace('\\', "/");
    s.contains("/std/")
        || s.starts_with("std/")
        || s.contains("/packages/")
        || s.starts_with("packages/")
        || s.ends_with("/src/lib.zev")
        || s == "src/lib.zev"
        || s.ends_with("/lib.zev")
        || s == "lib.zev"
        || s.ends_with("lex_core.zev")
}

pub fn check_file_with(path: &Path, opts: CompileOptions) -> Result<IrModule, Vec<Diagnostic>> {
    let mut ast = loader::load_program(path)?;
    derive::expand_derives(&mut ast);
    consts::expand_consts(&mut ast)?;
    mono::monomorphize(&mut ast)?;
    let has_main = ast.functions.iter().any(|f| f.name == "main");
    let has_tests = ast.functions.iter().any(|f| f.is_test);
    let sema_res = if is_library_path(path) || (!has_main && has_tests) {
        sema::check_lib(&ast)?
    } else {
        sema::check(&ast)?
    };
    let ir = ir_lower::lower(&ast, &sema_res, opts.check_overflow);
    Ok(ir)
}

pub(crate) fn compile_program_owned(
    mut ast: Program,
    opts: CompileOptions,
) -> Result<CompiledBinary, Vec<Diagnostic>> {
    derive::expand_derives(&mut ast);
    consts::expand_consts(&mut ast)?;
    mono::monomorphize(&mut ast)?;
    let sema_res = sema::check(&ast)?;
    let mut ir = ir_lower::lower(&ast, &sema_res, opts.check_overflow);
    if opts.optimize {
        ir_opt::optimize(&mut ir);
    }
    if !ir.externs.is_empty() || ir.funcs.iter().any(|f| f.export_name.is_some()) {
        let (obj, bytes) = match opts.target {
            Target::LinuxX86_64 => {
                let o = backend::x86_64::compile_module_object(&ir)?;
                let b = elf_obj::emit_elf64_object(&o);
                (o, b)
            }
            Target::LinuxAarch64 => {
                let o = backend::aarch64::compile_module_object(&ir, opts.target)?;
                let b = elf_obj::emit_elf64_object_for_arch(&o, elf_obj::EM_AARCH64);
                (o, b)
            }
            Target::MacosX86_64 => {
                let o = backend::x86_64::compile_module_object_for_target(&ir, opts.target)?;
                let b = macho_obj::emit_macho64_object(&o, false);
                (o, b)
            }
            Target::MacosAarch64 => {
                let o = backend::aarch64::compile_module_object(&ir, opts.target)?;
                let b = macho_obj::emit_macho64_object(&o, true);
                (o, b)
            }
            Target::WindowsX86_64 => {
                let o = backend::x86_64::compile_module_object_for_target(&ir, opts.target)?;
                let b = coff_obj::emit_coff_x86_64_object(&o);
                (o, b)
            }
        };
        return Ok(CompiledBinary {
            ir,
            code: obj.text,
            entry_offset: obj.main_offset as usize,
            bytes,
            is_object: true,
        });
    }
    let (asm, bytes) = match opts.target {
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
        bytes,
        is_object: false,
    })
}

pub fn compile_source(
    source: &str,
    opts: CompileOptions,
) -> Result<CompiledBinary, Vec<Diagnostic>> {
    let tokens = lexer::lex(source)?;
    let ast = parser::parse(tokens)?;
    compile_program_owned(ast, opts)
}

pub fn compile_file(path: &Path, opts: CompileOptions) -> Result<CompiledBinary, Vec<Diagnostic>> {
    let ast = loader::load_program(path)?;
    compile_program_owned(ast, opts)
}

/// Compile every `@test` function in `path` (and its imports) into its own standalone ELF64 binary.
/// Each test passes when it exits with code 0.
pub fn compile_tests_file(
    path: &Path,
    opts: CompileOptions,
) -> Result<Vec<CompiledTest>, Vec<Diagnostic>> {
    let base_ast = loader::load_program(path)?;
    let test_fns: Vec<(String, Type, Option<String>)> = base_ast
        .functions
        .iter()
        .filter(|f| f.is_test)
        .map(|f| (f.name.clone(), f.ret_ty.clone(), f.file.clone()))
        .collect();

    let mut out = Vec::with_capacity(test_fns.len());
    for (name, ret_ty, test_file) in test_fns {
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
            is_pub: false,
            name: "main".to_string(),
            type_params: Vec::new(),
            type_bounds: Vec::new(),
            params: Vec::new(),
            ret_ty: Type::I64,
            requires: Vec::new(),
            ensures: Vec::new(),
            is_test: false,
            export_name: None,
            body: Block {
                stmts,
                span: Span::new(0, 0),
            },
            span: Span::new(0, 0),
            file: test_file,
        });

        let bin = compile_program_owned(prog, opts)?;
        out.push(CompiledTest {
            name,
            bytes: bin.bytes,
        });
    }
    Ok(out)
}
