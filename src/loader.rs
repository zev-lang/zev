use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::Program;
use crate::diag::{Diagnostic, Span};
use crate::{lexer, parser};

/// Load a root `.zev` file and recursively resolve all `import foo.bar` dependencies
/// in topological DAG order, rejecting circular imports with `Z1010`.
pub fn load_program(root_path: &Path) -> Result<Program, Vec<Diagnostic>> {
    let mut loader = Loader {
        visiting: HashSet::new(),
        visited: HashSet::new(),
        structs: Vec::new(),
        enums: Vec::new(),
        externs: Vec::new(),
        functions: Vec::new(),
    };
    loader.load_file(root_path, Span::new(0, 0))?;
    Ok(Program {
        imports: Vec::new(),
        structs: loader.structs,
        enums: loader.enums,
        externs: loader.externs,
        functions: loader.functions,
    })
}

struct Loader {
    visiting: HashSet<PathBuf>,
    visited: HashSet<PathBuf>,
    structs: Vec<crate::ast::StructDecl>,
    enums: Vec<crate::ast::EnumDecl>,
    externs: Vec<crate::ast::ExternFuncDecl>,
    functions: Vec<crate::ast::FuncDecl>,
}

impl Loader {
    fn load_file(&mut self, path: &Path, import_span: Span) -> Result<(), Vec<Diagnostic>> {
        let canonical = fs::canonicalize(path).map_err(|e| {
            vec![Diagnostic::new(
                "Z1011",
                format!("failed to resolve module '{}': {}", path.display(), e),
                import_span,
            )]
        })?;

        if self.visited.contains(&canonical) {
            return Ok(());
        }
        if self.visiting.contains(&canonical) {
            return Err(vec![Diagnostic::new(
                "Z1010",
                format!("circular import detected involving '{}'", path.display()),
                import_span,
            )
            .with_help("break the module cycle so imports form a DAG")]);
        }

        self.visiting.insert(canonical.clone());

        let source = fs::read_to_string(&canonical).map_err(|e| {
            vec![Diagnostic::new(
                "Z1011",
                format!("failed to read module '{}': {}", canonical.display(), e),
                import_span,
            )]
        })?;

        let file_label = path.display().to_string();
        let tokens = lexer::lex(&source).map_err(|ds| {
            ds.into_iter()
                .map(|d| d.with_file(file_label.clone()))
                .collect::<Vec<_>>()
        })?;
        let prog = parser::parse(tokens).map_err(|ds| {
            ds.into_iter()
                .map(|d| d.with_file(file_label.clone()))
                .collect::<Vec<_>>()
        })?;

        let base_dir = canonical.parent().unwrap_or_else(|| Path::new("."));
        for imp in &prog.imports {
            let dep = resolve_import_path(base_dir, &imp.path).unwrap_or_else(|| {
                let mut d = base_dir.to_path_buf();
                for seg in &imp.path {
                    d.push(seg);
                }
                d.set_extension("zev");
                d
            });
            self.load_file(&dep, imp.span)?;
        }

        self.structs.extend(prog.structs);
        self.enums.extend(prog.enums);
        self.externs.extend(prog.externs);
        for mut f in prog.functions {
            if f.file.is_none() {
                f.file = Some(file_label.clone());
            }
            self.functions.push(f);
        }

        self.visiting.remove(&canonical);
        self.visited.insert(canonical);
        Ok(())
    }
}

/// Resolve an `import seg.seg2` path relative to `base_dir`, with `std.*` fallbacks
/// (ancestor directories, current working directory, and repo root relative to the compiler binary).
pub fn resolve_import_path(base_dir: &Path, segs: &[String]) -> Option<PathBuf> {
    let mut dep = base_dir.to_path_buf();
    for seg in segs {
        dep.push(seg);
    }
    dep.set_extension("zev");
    if dep.exists() {
        return Some(dep);
    }
    if segs.first().map(|s| s.as_str()) == Some("std") {
        for anc in base_dir.ancestors() {
            let mut anc_dep = anc.to_path_buf();
            for seg in segs {
                anc_dep.push(seg);
            }
            anc_dep.set_extension("zev");
            if anc_dep.exists() {
                return Some(anc_dep);
            }
        }
        let mut cwd_dep = PathBuf::new();
        for seg in segs {
            cwd_dep.push(seg);
        }
        cwd_dep.set_extension("zev");
        if cwd_dep.exists() {
            return Some(cwd_dep);
        }
        if let Ok(exe) = std::env::current_exe() {
            let mut root = exe;
            for _ in 0..3 {
                root.pop();
            }
            let mut exe_dep = root;
            for seg in segs {
                exe_dep.push(seg);
            }
            exe_dep.set_extension("zev");
            if exe_dep.exists() {
                return Some(exe_dep);
            }
        }
    }
    None
}
