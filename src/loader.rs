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
        functions: Vec::new(),
    };
    loader.load_file(root_path, Span::new(0, 0))?;
    Ok(Program {
        imports: Vec::new(),
        structs: loader.structs,
        enums: loader.enums,
        functions: loader.functions,
    })
}

struct Loader {
    visiting: HashSet<PathBuf>,
    visited: HashSet<PathBuf>,
    structs: Vec<crate::ast::StructDecl>,
    enums: Vec<crate::ast::EnumDecl>,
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

        let tokens = lexer::lex(&source)?;
        let prog = parser::parse(tokens)?;

        let base_dir = canonical.parent().unwrap_or_else(|| Path::new("."));
        for imp in &prog.imports {
            let mut dep = base_dir.to_path_buf();
            for seg in &imp.path {
                dep.push(seg);
            }
            dep.set_extension("zev");
            if !dep.exists() && imp.path.first().map(|s| s.as_str()) == Some("std") {
                // Fallback 1: walk ancestor directories of the importing file
                let mut found = None;
                for anc in base_dir.ancestors() {
                    let mut anc_dep = anc.to_path_buf();
                    for seg in &imp.path {
                        anc_dep.push(seg);
                    }
                    anc_dep.set_extension("zev");
                    if anc_dep.exists() {
                        found = Some(anc_dep);
                        break;
                    }
                }
                if let Some(anc_dep) = found {
                    dep = anc_dep;
                } else {
                    // Fallback 2: CWD/std/...
                    let mut cwd_dep = PathBuf::new();
                    for seg in &imp.path {
                        cwd_dep.push(seg);
                    }
                    cwd_dep.set_extension("zev");
                    if cwd_dep.exists() {
                        dep = cwd_dep;
                    } else if let Ok(exe) = std::env::current_exe() {
                        // Fallback 3: repo root relative to target/{debug,release}/zev
                        let mut root = exe;
                        for _ in 0..3 {
                            root.pop();
                        }
                        let mut exe_dep = root;
                        for seg in &imp.path {
                            exe_dep.push(seg);
                        }
                        exe_dep.set_extension("zev");
                        if exe_dep.exists() {
                            dep = exe_dep;
                        }
                    }
                }
            }
            self.load_file(&dep, imp.span)?;
        }

        self.structs.extend(prog.structs);
        self.enums.extend(prog.enums);
        self.functions.extend(prog.functions);

        self.visiting.remove(&canonical);
        self.visited.insert(canonical);
        Ok(())
    }
}
