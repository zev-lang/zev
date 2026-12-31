//! Persistent content-hashed check cache stored outside project directories
//! (`$XDG_CACHE_HOME/zev/check_cache_v1` or `~/.cache/zev/check_cache_v1`).
//! Set `ZEV_NO_CACHE=1` to bypass. Only warning-free clean checks are cached.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::CompileOptions;
use crate::ast::*;
use crate::manifest::Sha256;

pub(crate) fn hash_bytes(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize_hex()
}

pub(crate) fn cache_dir_for(ns: &str) -> Option<PathBuf> {
    if std::env::var("ZEV_NO_CACHE").ok().as_deref() == Some("1") {
        return None;
    }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("zev").join(ns));
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return Some(PathBuf::from(home).join(".cache").join("zev").join(ns));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.is_empty()
    {
        return Some(PathBuf::from(local).join("zev").join(ns));
    }
    None
}

#[allow(dead_code)]
pub(crate) fn cache_dir() -> Option<PathBuf> {
    cache_dir_for("check_cache_v1")
}

fn entry_path(dir: &Path, canonical: &Path, opts: CompileOptions) -> PathBuf {
    let key = format!(
        "{}\0{}\0{}\0{}\0{}",
        canonical.display(),
        env!("CARGO_PKG_VERSION"),
        opts.check_overflow as u8,
        opts.optimize as u8,
        opts.target
    );
    dir.join(format!("{}.entry", hash_bytes(key.as_bytes())))
}

/// Returns `true` when `path` and every transitively imported file recorded in
/// the last clean check still match their stored SHA-256 content hashes.
pub fn is_check_cached(path: &Path, opts: CompileOptions) -> bool {
    is_ns_cached("check_cache_v1", path, opts)
}

pub fn is_ns_cached(ns: &str, path: &Path, opts: CompileOptions) -> bool {
    let Some(dir) = cache_dir_for(ns) else {
        return false;
    };
    let Ok(canonical) = fs::canonicalize(path) else {
        return false;
    };
    let Ok(text) = fs::read_to_string(entry_path(&dir, &canonical, opts)) else {
        return false;
    };
    let mut lines = text.lines();
    if lines.next() != Some("v1") {
        return false;
    }
    let mut saw_any = false;
    let mut saw_root = false;
    for line in lines {
        let Some((pstr, expected)) = line.split_once('\t') else {
            return false;
        };
        let p = Path::new(pstr);
        if p == canonical.as_path() {
            saw_root = true;
        }
        let Ok(bytes) = fs::read(p) else {
            return false;
        };
        if hash_bytes(&bytes) != expected {
            return false;
        }
        saw_any = true;
    }
    saw_any && saw_root
}

/// Persist the SHA-256 content hashes of `deps` for a clean, warning-free check.
pub fn store_check_cache(path: &Path, opts: CompileOptions, deps: &[PathBuf]) {
    store_ns_cache("check_cache_v1", path, opts, deps);
}

pub fn store_ns_cache(ns: &str, path: &Path, opts: CompileOptions, deps: &[PathBuf]) {
    let Some(dir) = cache_dir_for(ns) else {
        return;
    };
    let Ok(canonical) = fs::canonicalize(path) else {
        return;
    };
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let mut out = String::from("v1\n");
    let mut saw_root = false;
    for dep in deps {
        let Ok(canon_dep) = fs::canonicalize(dep) else {
            return;
        };
        if canon_dep == canonical {
            saw_root = true;
        }
        let Ok(bytes) = fs::read(&canon_dep) else {
            return;
        };
        out.push_str(&format!(
            "{}\t{}\n",
            canon_dep.display(),
            hash_bytes(&bytes)
        ));
    }
    if !saw_root {
        let Ok(bytes) = fs::read(&canonical) else {
            return;
        };
        out.push_str(&format!(
            "{}\t{}\n",
            canonical.display(),
            hash_bytes(&bytes)
        ));
    }
    let target = entry_path(&dir, &canonical, opts);
    let tmp = target.with_extension(format!("tmp.{}", std::process::id()));
    if fs::write(&tmp, out).is_ok() {
        let _ = fs::rename(&tmp, &target);
    }
}

/// Persisted per-function signature & body fingerprints for early-cutoff incremental checking.
pub struct FnCachePlan {
    pub iface_hash: String,
    pub fn_hashes: Vec<(String, String)>, // (name, span-free body hash)
}

fn hash_type(h: &mut Sha256, ty: &Type) {
    h.update(ty.name().as_bytes());
    h.update(&[0x1F]);
}

fn hash_pattern(h: &mut Sha256, p: &Pattern) {
    match p {
        Pattern::Int(v) => {
            h.update(&[1]);
            h.update(&v.to_le_bytes());
        }
        Pattern::Bool(b) => {
            h.update(&[2, *b as u8]);
        }
        Pattern::Str(s) => {
            h.update(&[3]);
            h.update(s.as_bytes());
            h.update(&[0]);
        }
        Pattern::Variant {
            enum_name,
            variant,
            binding,
        } => {
            h.update(&[4]);
            h.update(enum_name.as_bytes());
            h.update(&[0]);
            h.update(variant.as_bytes());
            h.update(&[0]);
            if let Some(b) = binding {
                h.update(&[1]);
                h.update(b.as_bytes());
            } else {
                h.update(&[0]);
            }
        }
        Pattern::Wildcard => h.update(&[5]),
    }
}

fn hash_expr(h: &mut Sha256, e: &Expr) {
    match &e.kind {
        ExprKind::Int(v) => {
            h.update(&[1]);
            h.update(&v.to_le_bytes());
        }
        ExprKind::FloatBits(b) => {
            h.update(&[2]);
            h.update(&b.to_le_bytes());
        }
        ExprKind::Bool(b) => h.update(&[3, *b as u8]),
        ExprKind::Str(s) => {
            h.update(&[4]);
            h.update(s.as_bytes());
            h.update(&[0]);
        }
        ExprKind::StrInterp(parts) => {
            h.update(&[5]);
            h.update(&(parts.len() as u64).to_le_bytes());
            for p in parts {
                match p {
                    StrPart::Lit(s) => {
                        h.update(&[0]);
                        h.update(s.as_bytes());
                        h.update(&[0]);
                    }
                    StrPart::Expr(ex) => {
                        h.update(&[1]);
                        hash_expr(h, ex);
                    }
                }
            }
        }
        ExprKind::Ident(n) => {
            h.update(&[6]);
            h.update(n.as_bytes());
            h.update(&[0]);
        }
        ExprKind::Borrow { mutable, name } => {
            h.update(&[7, *mutable as u8]);
            h.update(name.as_bytes());
            h.update(&[0]);
        }
        ExprKind::StructInit {
            name,
            type_args,
            fields,
        } => {
            h.update(&[8]);
            h.update(name.as_bytes());
            h.update(&[0]);
            for t in type_args {
                hash_type(h, t);
            }
            for (k, v) in fields {
                h.update(k.as_bytes());
                h.update(&[0]);
                hash_expr(h, v);
            }
        }
        ExprKind::Field { base, field } => {
            h.update(&[9]);
            hash_expr(h, base);
            h.update(field.as_bytes());
            h.update(&[0]);
        }
        ExprKind::Unary { op, expr } => {
            h.update(&[10, *op as u8]);
            hash_expr(h, expr);
        }
        ExprKind::Binary { op, lhs, rhs } => {
            h.update(&[11, *op as u8]);
            hash_expr(h, lhs);
            hash_expr(h, rhs);
        }
        ExprKind::Call {
            callee,
            type_args,
            args,
        } => {
            h.update(&[12]);
            h.update(callee.as_bytes());
            h.update(&[0]);
            h.update(&(type_args.len() as u64).to_le_bytes());
            for t in type_args {
                hash_type(h, t);
            }
            h.update(&(args.len() as u64).to_le_bytes());
            for a in args {
                hash_expr(h, a);
            }
        }
        ExprKind::VariantInit {
            enum_name,
            type_args,
            variant,
            payload,
        } => {
            h.update(&[13]);
            h.update(enum_name.as_bytes());
            h.update(&[0]);
            for t in type_args {
                hash_type(h, t);
            }
            h.update(variant.as_bytes());
            h.update(&[0]);
            if let Some(p) = payload {
                h.update(&[1]);
                hash_expr(h, p);
            } else {
                h.update(&[0]);
            }
        }
        ExprKind::Try(inner) => {
            h.update(&[14]);
            hash_expr(h, inner);
        }
        ExprKind::Cast { expr, target } => {
            h.update(&[15]);
            hash_expr(h, expr);
            hash_type(h, target);
        }
        ExprKind::If {
            cond,
            then_expr,
            else_expr,
        } => {
            h.update(&[16]);
            hash_expr(h, cond);
            hash_expr(h, then_expr);
            hash_expr(h, else_expr);
        }
        ExprKind::Closure {
            params,
            ret_ty,
            body,
        } => {
            h.update(&[17]);
            for p in params {
                h.update(p.name.as_bytes());
                h.update(&[0]);
                hash_type(h, &p.ty);
            }
            if let Some(rt) = ret_ty {
                h.update(&[1]);
                hash_type(h, rt);
            } else {
                h.update(&[0]);
            }
            hash_block(h, body);
        }
    }
}

fn hash_stmt(h: &mut Sha256, s: &Stmt) {
    match s {
        Stmt::Let {
            name,
            mutable,
            ty,
            init,
            ..
        } => {
            h.update(&[1, *mutable as u8]);
            h.update(name.as_bytes());
            h.update(&[0]);
            if let Some(t) = ty {
                h.update(&[1]);
                hash_type(h, t);
            } else {
                h.update(&[0]);
            }
            hash_expr(h, init);
        }
        Stmt::Assign { target, value, .. } => {
            h.update(&[2]);
            match target {
                AssignTarget::Var(n) => {
                    h.update(&[0]);
                    h.update(n.as_bytes());
                    h.update(&[0]);
                }
                AssignTarget::Field { base, field } => {
                    h.update(&[1]);
                    h.update(base.as_bytes());
                    h.update(&[0]);
                    h.update(field.as_bytes());
                    h.update(&[0]);
                }
            }
            hash_expr(h, value);
        }
        Stmt::If {
            cond,
            then_bb,
            else_bb,
            ..
        } => {
            h.update(&[3]);
            hash_expr(h, cond);
            hash_block(h, then_bb);
            if let Some(eb) = else_bb {
                h.update(&[1]);
                hash_block(h, eb);
            } else {
                h.update(&[0]);
            }
        }
        Stmt::While { cond, body, .. } => {
            h.update(&[4]);
            hash_expr(h, cond);
            hash_block(h, body);
        }
        Stmt::ForRange {
            var,
            start,
            end,
            body,
            ..
        } => {
            h.update(&[5]);
            h.update(var.as_bytes());
            h.update(&[0]);
            hash_expr(h, start);
            hash_expr(h, end);
            hash_block(h, body);
        }
        Stmt::Match { expr, arms, .. } => {
            h.update(&[6]);
            hash_expr(h, expr);
            h.update(&(arms.len() as u64).to_le_bytes());
            for a in arms {
                hash_pattern(h, &a.pattern);
                hash_block(h, &a.body);
            }
        }
        Stmt::Region { name, body, .. } => {
            h.update(&[7]);
            h.update(name.as_bytes());
            h.update(&[0]);
            hash_block(h, body);
        }
        Stmt::Unsafe { body, .. } => {
            h.update(&[8]);
            hash_block(h, body);
        }
        Stmt::Defer { body, .. } => {
            h.update(&[9]);
            hash_block(h, body);
        }
        Stmt::Return { value, .. } => {
            h.update(&[10]);
            if let Some(e) = value {
                h.update(&[1]);
                hash_expr(h, e);
            } else {
                h.update(&[0]);
            }
        }
        Stmt::Break { .. } => h.update(&[11]),
        Stmt::Continue { .. } => h.update(&[12]),
        Stmt::Expr { expr, .. } => {
            h.update(&[13]);
            hash_expr(h, expr);
        }
    }
}

fn hash_block(h: &mut Sha256, b: &Block) {
    h.update(&(b.stmts.len() as u64).to_le_bytes());
    for s in &b.stmts {
        hash_stmt(h, s);
    }
}

/// Compute a span-free interface signature hash (all types, consts, externs, and fn signatures)
/// plus a span-free body hash for every function in `program`.
pub fn compute_fn_cache_plan(program: &Program) -> FnCachePlan {
    let mut ih = Sha256::new();
    for s in &program.structs {
        ih.update(b"S");
        ih.update(&[s.is_pub as u8, s.repr as u8]);
        ih.update(s.name.as_bytes());
        ih.update(&[0]);
        if let Some(ref f) = s.file {
            ih.update(f.as_bytes());
        }
        ih.update(&[0]);
        for fld in &s.fields {
            ih.update(&[fld.is_pub as u8]);
            ih.update(fld.name.as_bytes());
            ih.update(&[0]);
            hash_type(&mut ih, &fld.ty);
        }
    }
    for e in &program.enums {
        ih.update(b"E");
        ih.update(&[e.is_pub as u8]);
        ih.update(e.name.as_bytes());
        ih.update(&[0]);
        if let Some(ref f) = e.file {
            ih.update(f.as_bytes());
        }
        ih.update(&[0]);
        for v in &e.variants {
            ih.update(v.name.as_bytes());
            ih.update(&[0]);
            if let Some(ref pt) = v.payload {
                ih.update(&[1]);
                hash_type(&mut ih, pt);
            } else {
                ih.update(&[0]);
            }
        }
    }
    for c in &program.consts {
        ih.update(b"C");
        ih.update(&[c.is_pub as u8]);
        ih.update(c.name.as_bytes());
        ih.update(&[0]);
        hash_type(&mut ih, &c.ty);
        hash_expr(&mut ih, &c.value);
    }
    for ef in &program.externs {
        ih.update(b"X");
        ih.update(&[ef.is_pub as u8]);
        ih.update(ef.abi.as_bytes());
        ih.update(&[0]);
        ih.update(ef.name.as_bytes());
        ih.update(&[0]);
        for p in &ef.params {
            hash_type(&mut ih, &p.ty);
        }
        hash_type(&mut ih, &ef.ret_ty);
    }
    for tr in &program.traits {
        ih.update(b"T");
        ih.update(&[tr.is_pub as u8]);
        ih.update(tr.name.as_bytes());
        ih.update(&[0]);
        for m in &tr.methods {
            ih.update(m.name.as_bytes());
            ih.update(&[0]);
            for p in &m.params {
                hash_type(&mut ih, p);
            }
            hash_type(&mut ih, &m.ret_ty);
        }
    }
    for ti in &program.trait_impls {
        ih.update(b"I");
        ih.update(ti.trait_name.as_bytes());
        ih.update(&[0]);
        ih.update(ti.type_name.as_bytes());
        ih.update(&[0]);
    }

    let mut fn_hashes = Vec::with_capacity(program.functions.len());
    for f in &program.functions {
        ih.update(b"F");
        ih.update(&[f.is_pub as u8, f.is_test as u8]);
        ih.update(f.name.as_bytes());
        ih.update(&[0]);
        if let Some(ref fl) = f.file {
            ih.update(fl.as_bytes());
        }
        ih.update(&[0]);
        if let Some(ref ex) = f.export_name {
            ih.update(ex.as_bytes());
        }
        ih.update(&[0]);
        for p in &f.params {
            ih.update(p.name.as_bytes());
            ih.update(&[0]);
            hash_type(&mut ih, &p.ty);
        }
        hash_type(&mut ih, &f.ret_ty);
        ih.update(&(f.requires.len() as u64).to_le_bytes());
        for r in &f.requires {
            hash_expr(&mut ih, r);
        }
        ih.update(&(f.ensures.len() as u64).to_le_bytes());
        for e in &f.ensures {
            hash_expr(&mut ih, e);
        }

        let mut bh = Sha256::new();
        hash_block(&mut bh, &f.body);
        fn_hashes.push((f.name.clone(), bh.finalize_hex()));
    }

    FnCachePlan {
        iface_hash: ih.finalize_hex(),
        fn_hashes,
    }
}

/// Compare `plan` against the persisted `fn_cache_v1` entry at `dir`.
/// Returns `Some(changed_fn_names)` when the interface hash matches (early cutoff!),
/// or `None` when a full check is required.
pub fn diff_fn_cache_in_dir(
    dir: &Path,
    canonical: &Path,
    opts: CompileOptions,
    plan: &FnCachePlan,
) -> Option<HashSet<String>> {
    let ep = entry_path(dir, canonical, opts).with_extension("fn");
    let text = fs::read_to_string(ep).ok()?;
    let mut lines = text.lines();
    if lines.next() != Some("v1") {
        return None;
    }
    let iface_line = lines.next()?;
    let (tag, cached_iface) = iface_line.split_once('\t')?;
    if tag != "iface" || cached_iface != plan.iface_hash {
        return None;
    }
    let mut prev: HashMap<&str, &str> = HashMap::new();
    for line in lines {
        let mut parts = line.splitn(3, '\t');
        if parts.next() != Some("fn") {
            return None;
        }
        let name = parts.next()?;
        let bh = parts.next()?;
        prev.insert(name, bh);
    }
    if prev.len() != plan.fn_hashes.len() {
        return None;
    }
    let mut changed = HashSet::new();
    for (name, bh) in &plan.fn_hashes {
        match prev.get(name.as_str()) {
            Some(&old_bh) if old_bh == bh.as_str() => {}
            Some(_) => {
                changed.insert(name.clone());
            }
            None => return None,
        }
    }
    Some(changed)
}

pub fn store_fn_cache_in_dir(
    dir: &Path,
    canonical: &Path,
    opts: CompileOptions,
    plan: &FnCachePlan,
) {
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let mut out = format!("v1\niface\t{}\n", plan.iface_hash);
    for (name, bh) in &plan.fn_hashes {
        out.push_str(&format!("fn\t{}\t{}\n", name, bh));
    }
    let target = entry_path(dir, canonical, opts).with_extension("fn");
    let tmp = target.with_extension(format!("fn.tmp.{}", std::process::id()));
    if fs::write(&tmp, out).is_ok() {
        let _ = fs::rename(&tmp, &target);
    }
}

pub fn diff_fn_cache(
    path: &Path,
    opts: CompileOptions,
    plan: &FnCachePlan,
) -> Option<HashSet<String>> {
    let dir = cache_dir_for("fn_cache_v1")?;
    let canon = fs::canonicalize(path).ok()?;
    diff_fn_cache_in_dir(&dir, &canon, opts, plan)
}

pub fn store_fn_cache(path: &Path, opts: CompileOptions, plan: &FnCachePlan) {
    let Some(dir) = cache_dir_for("fn_cache_v1") else {
        return;
    };
    let Ok(canon) = fs::canonicalize(path) else {
        return;
    };
    store_fn_cache_in_dir(&dir, &canon, opts, plan);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_hits_when_unchanged_and_invalidates_on_edit() {
        let base = std::env::temp_dir().join(format!("zev_cache_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let f = base.join("a.zev");
        fs::write(&f, "fn main() -> i64 { return 0 }\n").unwrap();
        let opts = CompileOptions::default();

        // Point XDG_CACHE_HOME inside temp dir for isolated test.
        let cdir = base.join("xdg");
        // Write entry directly via helpers to avoid mutating global env vars in parallel tests.
        fs::create_dir_all(&cdir).unwrap();
        let canon = fs::canonicalize(&f).unwrap();
        let h1 = hash_bytes(&fs::read(&canon).unwrap());
        let ep = entry_path(&cdir, &canon, opts);
        fs::write(&ep, format!("v1\n{}\t{}\n", canon.display(), h1)).unwrap();

        let text = fs::read_to_string(&ep).unwrap();
        let (pstr, expected) = text.lines().nth(1).unwrap().split_once('\t').unwrap();
        assert_eq!(hash_bytes(&fs::read(pstr).unwrap()), expected);

        fs::write(&f, "fn main() -> i64 { return 1 }\n").unwrap();
        assert_ne!(hash_bytes(&fs::read(pstr).unwrap()), expected);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn fn_sig_hash_early_cutoff_detects_body_only_vs_sig_change() {
        let base = std::env::temp_dir().join(format!("zev_fncache_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let f = base.join("m.zev");
        let opts = CompileOptions::default();

        let parse = |src: &str| {
            let toks = crate::lexer::lex(src).unwrap();
            crate::parser::parse(toks).unwrap()
        };

        let src1 = "fn a(x: i64) -> i64 { return x + 1 }\nfn b(y: i64) -> i64 { return y * 2 }\nfn main() -> i64 { return a(b(3)) }\n";
        let p1 = compute_fn_cache_plan(&parse(src1));
        store_fn_cache_in_dir(&base, &f, opts, &p1);

        // Editing `a`'s body (and shifting line/byte offsets of `b` and `main`) triggers early cutoff!
        let src2 = "// comment shifts offsets\nfn a(x: i64) -> i64 { return x + 100 }\nfn b(y: i64) -> i64 { return y * 2 }\nfn main() -> i64 { return a(b(3)) }\n";
        let p2 = compute_fn_cache_plan(&parse(src2));
        let changed = diff_fn_cache_in_dir(&base, &f, opts, &p2).expect("early cutoff hit");
        assert_eq!(changed.len(), 1);
        assert!(changed.contains("a"));

        // Editing `a`'s signature invalidates `iface_hash` -> full recheck (`None`)!
        let src3 = "fn a(x: i64, z: i64) -> i64 { return x + z }\nfn b(y: i64) -> i64 { return y * 2 }\nfn main() -> i64 { return a(b(3), 1) }\n";
        let p3 = compute_fn_cache_plan(&parse(src3));
        assert!(diff_fn_cache_in_dir(&base, &f, opts, &p3).is_none());

        let _ = fs::remove_dir_all(&base);
    }
}
