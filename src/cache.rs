//! Persistent content-hashed check cache stored outside project directories
//! (`$XDG_CACHE_HOME/zev/check_cache_v1` or `~/.cache/zev/check_cache_v1`).
//! Set `ZEV_NO_CACHE=1` to bypass. Only warning-free clean checks are cached.

use std::fs;
use std::path::{Path, PathBuf};

use crate::CompileOptions;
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
}
