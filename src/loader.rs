use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use crate::ast::Program;
use crate::diag::{Diagnostic, Span};
use crate::{lexer, parser};

struct CachedParsedModule {
    len: u64,
    modified: Option<SystemTime>,
    sha256: String,
    prog: Program,
}

fn parsed_cache() -> &'static Mutex<HashMap<PathBuf, CachedParsedModule>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedParsedModule>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_disabled() -> bool {
    std::env::var("ZEV_NO_CACHE").ok().as_deref() == Some("1")
}

/// Load a single file's parsed AST (with `file` and `line` already populated),
/// reusing the process-wide content-validated cache when unchanged.
/// Returns `(prog, cache_hit)`.
fn load_parsed_single(
    canonical: &Path,
    display_path: &Path,
    import_span: Span,
) -> Result<(Program, bool), Vec<Diagnostic>> {
    let use_cache = !cache_disabled();
    let meta = fs::metadata(canonical).ok();
    let meta_len = meta.as_ref().map(|m| m.len());
    let meta_mod = meta.as_ref().and_then(|m| m.modified().ok());

    if use_cache
        && let Some(len) = meta_len
        && meta_mod.is_some()
        && let Ok(guard) = parsed_cache().lock()
        && let Some(entry) = guard.get(canonical)
        && entry.len == len
        && entry.modified == meta_mod
    {
        return Ok((entry.prog.clone(), true));
    }

    let source = fs::read_to_string(canonical).map_err(|e| {
        vec![Diagnostic::new(
            "Z1011",
            format!("failed to read module '{}': {}", canonical.display(), e),
            import_span,
        )]
    })?;
    let sha256 = crate::cache::hash_bytes(source.as_bytes());
    if use_cache
        && let Ok(mut guard) = parsed_cache().lock()
        && let Some(entry) = guard.get_mut(canonical)
        && entry.sha256 == sha256
    {
        if let Some(len) = meta_len {
            entry.len = len;
        }
        entry.modified = meta_mod;
        return Ok((entry.prog.clone(), true));
    }

    let file_label = display_path.display().to_string();
    let tokens = lexer::lex(&source).map_err(|ds| {
        ds.into_iter()
            .map(|d| d.with_file(file_label.clone()))
            .collect::<Vec<_>>()
    })?;
    let mut prog = parser::parse(tokens).map_err(|ds| {
        ds.into_iter()
            .map(|d| d.with_file(file_label.clone()))
            .collect::<Vec<_>>()
    })?;

    let has_include_str = source.contains("include_str");
    let base_dir = canonical.parent().unwrap_or_else(|| Path::new("."));
    expand_include_str_program(&mut prog, base_dir, &file_label)?;

    let canonical_label = canonical.display().to_string();
    for s in &mut prog.structs {
        if s.file.is_none() {
            s.file = Some(canonical_label.clone());
        }
    }
    for e in &mut prog.enums {
        if e.file.is_none() {
            e.file = Some(canonical_label.clone());
        }
    }
    for c in &mut prog.consts {
        if c.file.is_none() {
            c.file = Some(canonical_label.clone());
        }
    }
    for t in &mut prog.traits {
        if t.file.is_none() {
            t.file = Some(canonical_label.clone());
        }
    }
    for ef in &mut prog.externs {
        if ef.file.is_none() {
            ef.file = Some(canonical_label.clone());
        }
    }
    let mut line_starts = vec![0usize];
    for (idx, b) in source.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(idx + 1);
        }
    }
    for f in &mut prog.functions {
        if f.line == 0 {
            let off = (f.span.start as usize).min(source.len());
            f.line = line_starts.partition_point(|&s| s <= off).max(1) as u32;
        }
        if f.file.is_none() {
            f.file = Some(canonical_label.clone());
        }
    }

    if use_cache
        && !has_include_str
        && let Some(len) = meta_len
        && let Ok(mut guard) = parsed_cache().lock()
    {
        guard.insert(
            canonical.to_path_buf(),
            CachedParsedModule {
                len,
                modified: meta_mod,
                sha256,
                prog: prog.clone(),
            },
        );
    }

    Ok((prog, false))
}

/// Load a root `.zev` file and recursively resolve all `import foo.bar` dependencies
/// in topological DAG order, rejecting circular imports with `Z1010`.
pub fn load_program(root_path: &Path) -> Result<Program, Vec<Diagnostic>> {
    load_program_with_deps(root_path).map(|(p, _)| p)
}

pub fn load_program_with_deps(
    root_path: &Path,
) -> Result<(Program, Vec<PathBuf>), Vec<Diagnostic>> {
    let mut loader = Loader {
        visiting: HashSet::new(),
        visiting_stack: Vec::new(),
        visited: HashSet::new(),
        consts: Vec::new(),
        structs: Vec::new(),
        enums: Vec::new(),
        traits: Vec::new(),
        trait_impls: Vec::new(),
        externs: Vec::new(),
        functions: Vec::new(),
    };
    loader.load_file(root_path, Span::new(0, 0))?;
    let mut deps: Vec<PathBuf> = loader.visited.into_iter().collect();
    deps.sort();
    Ok((
        Program {
            imports: Vec::new(),
            consts: loader.consts,
            structs: loader.structs,
            enums: loader.enums,
            traits: loader.traits,
            trait_impls: loader.trait_impls,
            externs: loader.externs,
            functions: loader.functions,
        },
        deps,
    ))
}

struct Loader {
    visiting: HashSet<PathBuf>,
    visiting_stack: Vec<PathBuf>,
    visited: HashSet<PathBuf>,
    consts: Vec<crate::ast::ConstDecl>,
    structs: Vec<crate::ast::StructDecl>,
    enums: Vec<crate::ast::EnumDecl>,
    traits: Vec<crate::ast::TraitDecl>,
    trait_impls: Vec<crate::ast::TraitImpl>,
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
            let start_idx = self
                .visiting_stack
                .iter()
                .position(|p| p == &canonical)
                .unwrap_or(0);
            let mut chain: Vec<String> = self.visiting_stack[start_idx..]
                .iter()
                .map(|p| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| p.display().to_string())
                })
                .collect();
            let self_name = canonical
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            chain.push(self_name);
            return Err(vec![
                Diagnostic::new(
                    "Z1010",
                    format!("circular import detected: {}", chain.join(" -> ")),
                    import_span,
                )
                .with_help("break the module cycle so imports form a DAG"),
            ]);
        }

        self.visiting.insert(canonical.clone());
        self.visiting_stack.push(canonical.clone());

        let (prog, _hit) = load_parsed_single(&canonical, path, import_span).inspect_err(|_| {
            self.visiting_stack.pop();
            self.visiting.remove(&canonical);
        })?;
        let file_label = path.display().to_string();
        let base_dir = canonical.parent().unwrap_or_else(|| Path::new("."));
        for imp in &prog.imports {
            let dep = match resolve_import_path_ex(base_dir, &imp.path, imp.relative) {
                Some(p) => p,
                None => {
                    let mod_name = if imp.relative {
                        format!("./{}", imp.path.join("."))
                    } else {
                        imp.path.join(".")
                    };
                    let hint = if imp.relative {
                        "expected relative file next to the importing module (with '.zev')"
                    } else if imp.path.first().map(|s| s.as_str()) == Some("std") {
                        "expected stdlib module under 'std/<name>.zev'"
                    } else {
                        "add it to zev.toml [dependencies], use 'import std.<name>', or use 'import ./<name>'"
                    };
                    self.visiting_stack.pop();
                    self.visiting.remove(&canonical);
                    return Err(vec![
                        Diagnostic::new(
                            "Z1011",
                            format!("module '{}' not found", mod_name),
                            imp.span,
                        )
                        .with_file(file_label)
                        .with_help(hint),
                    ]);
                }
            };
            self.load_file(&dep, imp.span)?;
        }

        self.structs.extend(prog.structs);
        self.enums.extend(prog.enums);
        self.consts.extend(prog.consts);
        self.traits.extend(prog.traits);
        self.trait_impls.extend(prog.trait_impls);
        self.externs.extend(prog.externs);
        self.functions.extend(prog.functions);

        self.visiting_stack.pop();
        self.visiting.remove(&canonical);
        self.visited.insert(canonical);
        Ok(())
    }
}

fn expand_include_str_program(
    prog: &mut Program,
    base_dir: &Path,
    file_label: &str,
) -> Result<(), Vec<Diagnostic>> {
    for f in &mut prog.functions {
        expand_include_str_block(&mut f.body, base_dir, file_label)?;
    }
    Ok(())
}

fn expand_include_str_block(
    block: &mut crate::ast::Block,
    base_dir: &Path,
    file_label: &str,
) -> Result<(), Vec<Diagnostic>> {
    for stmt in &mut block.stmts {
        expand_include_str_stmt(stmt, base_dir, file_label)?;
    }
    Ok(())
}

fn expand_include_str_stmt(
    stmt: &mut crate::ast::Stmt,
    base_dir: &Path,
    file_label: &str,
) -> Result<(), Vec<Diagnostic>> {
    use crate::ast::Stmt;
    match stmt {
        Stmt::Let { init, .. } | Stmt::Assign { value: init, .. } => {
            expand_include_str_expr(init, base_dir, file_label)?;
        }
        Stmt::Expr { expr, .. } => expand_include_str_expr(expr, base_dir, file_label)?,
        Stmt::Return { value: Some(v), .. } => expand_include_str_expr(v, base_dir, file_label)?,
        Stmt::If {
            cond,
            then_bb,
            else_bb,
            ..
        } => {
            expand_include_str_expr(cond, base_dir, file_label)?;
            expand_include_str_block(then_bb, base_dir, file_label)?;
            if let Some(eb) = else_bb {
                expand_include_str_block(eb, base_dir, file_label)?;
            }
        }
        Stmt::While { cond, body, .. } => {
            expand_include_str_expr(cond, base_dir, file_label)?;
            expand_include_str_block(body, base_dir, file_label)?;
        }
        Stmt::ForRange {
            start, end, body, ..
        } => {
            expand_include_str_expr(start, base_dir, file_label)?;
            expand_include_str_expr(end, base_dir, file_label)?;
            expand_include_str_block(body, base_dir, file_label)?;
        }
        Stmt::Match { expr, arms, .. } => {
            expand_include_str_expr(expr, base_dir, file_label)?;
            for arm in arms {
                expand_include_str_block(&mut arm.body, base_dir, file_label)?;
            }
        }
        Stmt::Region { body, .. } | Stmt::Unsafe { body, .. } | Stmt::Defer { body, .. } => {
            expand_include_str_block(body, base_dir, file_label)?
        }
        Stmt::Return { value: None, .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {}
    }
    Ok(())
}

fn expand_include_str_expr(
    expr: &mut crate::ast::Expr,
    base_dir: &Path,
    file_label: &str,
) -> Result<(), Vec<Diagnostic>> {
    use crate::ast::ExprKind;
    let mut replacement: Option<String> = None;
    match &mut expr.kind {
        ExprKind::Call { callee, args, .. } if callee == "include_str" => {
            if args.len() != 1 {
                return Err(vec![
                    Diagnostic::new(
                        "Z1012",
                        "include_str() expects exactly 1 string literal path argument",
                        expr.span,
                    )
                    .with_file(file_label.to_string()),
                ]);
            }
            let rel = match &args[0].kind {
                ExprKind::Str(s) => s.clone(),
                _ => {
                    return Err(vec![
                        Diagnostic::new(
                            "Z1012",
                            "include_str() argument must be a string literal",
                            args[0].span,
                        )
                        .with_file(file_label.to_string()),
                    ]);
                }
            };
            let full = base_dir.join(&rel);
            let content = fs::read_to_string(&full).map_err(|e| {
                vec![
                    Diagnostic::new(
                        "Z1012",
                        format!("include_str failed to read '{}': {}", full.display(), e),
                        expr.span,
                    )
                    .with_file(file_label.to_string()),
                ]
            })?;
            replacement = Some(content);
        }
        ExprKind::Call { args, .. } => {
            for a in args {
                expand_include_str_expr(a, base_dir, file_label)?;
            }
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            expand_include_str_expr(lhs, base_dir, file_label)?;
            expand_include_str_expr(rhs, base_dir, file_label)?;
        }
        ExprKind::Unary { expr: operand, .. }
        | ExprKind::Try(operand)
        | ExprKind::Cast { expr: operand, .. }
        | ExprKind::Field { base: operand, .. }
        | ExprKind::VariantInit {
            payload: Some(operand),
            ..
        } => {
            expand_include_str_expr(operand, base_dir, file_label)?;
        }
        ExprKind::StructInit { fields, .. } => {
            for (_, v) in fields {
                expand_include_str_expr(v, base_dir, file_label)?;
            }
        }
        ExprKind::If {
            cond,
            then_expr,
            else_expr,
        } => {
            expand_include_str_expr(cond, base_dir, file_label)?;
            expand_include_str_expr(then_expr, base_dir, file_label)?;
            expand_include_str_expr(else_expr, base_dir, file_label)?;
        }
        ExprKind::Closure { body, .. } => {
            expand_include_str_block(body, base_dir, file_label)?;
        }
        ExprKind::Int(_)
        | ExprKind::FloatBits(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Ident(_)
        | ExprKind::Borrow { .. }
        | ExprKind::VariantInit { payload: None, .. } => {}
        ExprKind::StrInterp(parts) => {
            for p in parts {
                if let crate::ast::StrPart::Expr(e) = p {
                    expand_include_str_expr(e, base_dir, file_label)?;
                }
            }
        }
    }
    if let Some(s) = replacement {
        expr.kind = ExprKind::Str(s);
    }
    Ok(())
}

/// Resolve an `import` path relative to `base_dir`:
///   - `relative == true` (`import ./utils`): strictly `<base_dir>/<segs>.zev`.
///   - `std.<name>`: strictly SDK `std/<name>.zev`.
///   - Otherwise: `zev.toml [dependencies]` -> local sibling `<base_dir>/<segs>.zev`
///     -> first-party `packages/<name>/src/main.zev` -> bare `std/<name>.zev` fallback.
pub fn resolve_import_path(base_dir: &Path, segs: &[String]) -> Option<PathBuf> {
    resolve_import_path_ex(base_dir, segs, false)
}

pub fn resolve_import_path_ex(base_dir: &Path, segs: &[String], relative: bool) -> Option<PathBuf> {
    let mut local = base_dir.to_path_buf();
    for seg in segs {
        local.push(seg);
    }
    local.set_extension("zev");
    if relative {
        return local.exists().then_some(local);
    }

    let try_roots = |rel: &Path| -> Option<PathBuf> {
        for anc in base_dir.ancestors() {
            let cand = anc.join(rel);
            if cand.exists() {
                return Some(cand);
            }
        }
        if rel.exists() {
            return Some(rel.to_path_buf());
        }
        if let Ok(custom) = std::env::var("ZEV_STD_PATH") {
            let cand = PathBuf::from(custom).join(rel);
            if cand.exists() {
                return Some(cand);
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            let mut root = exe;
            for _ in 0..3 {
                root.pop();
            }
            let cand = root.join(rel);
            if cand.exists() {
                return Some(cand);
            }
        }
        let manifest_cand = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
        if manifest_cand.exists() {
            return Some(manifest_cand);
        }
        None
    };

    if segs.first().map(|s| s.as_str()) == Some("std") {
        let mut rel = PathBuf::new();
        for seg in segs {
            rel.push(seg);
        }
        rel.set_extension("zev");
        return try_roots(&rel);
    }

    if let Some(found) = resolve_manifest_dependency(base_dir, segs) {
        return Some(found);
    }

    if local.exists() {
        return Some(local);
    }

    if segs.len() == 1 {
        let name = &segs[0];
        let pkg_rel = PathBuf::from("packages")
            .join(name)
            .join("src")
            .join("main.zev");
        if let Some(found) = try_roots(&pkg_rel) {
            return Some(found);
        }
        let std_rel = PathBuf::from("std").join(format!("{}.zev", name));
        if let Some(found) = try_roots(&std_rel) {
            return Some(found);
        }
    }
    None
}

fn resolve_manifest_dependency(base_dir: &Path, segs: &[String]) -> Option<PathBuf> {
    let dep_name = segs.first()?.as_str();
    for anc in base_dir.ancestors() {
        let toml_path = anc.join("zev.toml");
        if !toml_path.is_file() {
            continue;
        }
        let Ok(text) = fs::read_to_string(&toml_path) else {
            continue;
        };
        let Some(raw_path) = parse_dependency_path(&text, dep_name) else {
            continue;
        };
        let target = anc.join(raw_path);
        if target.is_file() && segs.len() == 1 {
            return Some(target);
        }
        if target.is_dir() {
            if segs.len() > 1 {
                let mut sub = target.join("src");
                for seg in &segs[1..] {
                    sub.push(seg);
                }
                sub.set_extension("zev");
                if sub.is_file() {
                    return Some(sub);
                }
                let mut sub_root = target.clone();
                for seg in &segs[1..] {
                    sub_root.push(seg);
                }
                sub_root.set_extension("zev");
                if sub_root.is_file() {
                    return Some(sub_root);
                }
            } else {
                let candidates = [
                    target.join("src").join(format!("{}.zev", dep_name)),
                    target.join("src").join("lib.zev"),
                    target.join("src").join("main.zev"),
                    target.join(format!("{}.zev", dep_name)),
                ];
                for cand in candidates {
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
            }
        }
        // Stop at the nearest zev.toml even if the dependency was missing.
        break;
    }
    None
}

fn parse_dependency_path(manifest: &str, dep_name: &str) -> Option<String> {
    let mut in_deps = false;
    for line in manifest.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let section = trimmed[1..trimmed.len() - 1].trim();
            in_deps = section == "dependencies";
            continue;
        }
        if !in_deps {
            continue;
        }
        let (key, val) = trimmed.split_once('=')?;
        if key.trim() != dep_name {
            continue;
        }
        let val = val.trim();
        if let Some(inner) = val.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            for part in inner.split(',') {
                if let Some((pk, pv)) = part.split_once('=')
                    && pk.trim() == "path"
                {
                    let p = pv.trim().trim_matches('"').trim_matches('\'');
                    if !p.is_empty() {
                        return Some(p.to_string());
                    }
                }
            }
        } else {
            let p = val.trim_matches('"').trim_matches('\'');
            if !p.is_empty() {
                return Some(p.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsed_module_cache_hits_and_invalidates_on_edit() {
        let base = std::env::temp_dir().join(format!("zev_ast_cache_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let dep = base.join("dep.zev");
        fs::write(&dep, "pub fn answer() -> i64 { return 42 }\n").unwrap();
        let canon = fs::canonicalize(&dep).unwrap();

        let (p1, hit1) = load_parsed_single(&canon, &dep, Span::new(0, 0)).unwrap();
        assert!(!hit1);
        assert_eq!(p1.functions[0].name, "answer");
        assert_eq!(p1.functions[0].line, 1);

        let (_p2, hit2) = load_parsed_single(&canon, &dep, Span::new(0, 0)).unwrap();
        assert!(hit2);

        fs::write(&dep, "\npub fn answer2() -> i64 { return 99 }\n").unwrap();
        let (p3, hit3) = load_parsed_single(&canon, &dep, Span::new(0, 0)).unwrap();
        assert!(!hit3);
        assert_eq!(p3.functions[0].name, "answer2");
        assert_eq!(p3.functions[0].line, 2);

        if let Ok(mut guard) = parsed_cache().lock() {
            guard.remove(&canon);
        }
        let _ = fs::remove_dir_all(&base);
    }
}
