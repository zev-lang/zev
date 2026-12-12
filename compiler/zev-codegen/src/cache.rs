use std::fs;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::BuildOptions;

pub const FNV1A_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
pub const FNV1A_PRIME: u64 = 0x100000001b3;

pub fn fnv1a_step(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(FNV1A_PRIME);
    }
    h
}

pub fn fnv1a_hash(bytes: &[u8]) -> u64 {
    fnv1a_step(FNV1A_OFFSET_BASIS, bytes)
}

pub fn cache_subdir(subdir: &str) -> PathBuf {
    if let Ok(custom) = std::env::var("ZEV_CACHE_DIR")
        && !custom.is_empty() {
            return if subdir == "cache" {
                PathBuf::from(custom)
            } else {
                PathBuf::from(custom).join(subdir)
            };
        }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
        && !xdg.is_empty() {
            return PathBuf::from(xdg).join("zev").join(subdir);
        }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty() {
            return PathBuf::from(home).join(".cache").join("zev").join(subdir);
        }
    let fallback = if subdir == "cache" {
        "zev_cache".to_string()
    } else {
        format!("zev_{subdir}")
    };
    std::env::temp_dir().join(fallback)
}

pub fn cache_dir() -> PathBuf {
    cache_subdir("cache")
}

pub(crate) fn build_cache_key(backend: &str, payload: &str, opts: &BuildOptions) -> u64 {
    let mut h = fnv1a_hash(backend.as_bytes()) ^ 0x40;
    h = fnv1a_step(h, &[0]);
    h = fnv1a_step(h, payload.as_bytes());
    h = fnv1a_step(
        h,
        &[
            opts.release as u8,
            opts.debug as u8,
            opts.no_overflow_checks as u8,
            opts.opt_size as u8,
        ],
    );
    for lib in &opts.link_libs {
        h = fnv1a_step(h, &[0x1f]);
        h = fnv1a_step(h, lib.as_bytes());
    }
    for opt in [&opts.target, &opts.march, &opts.pkg_name, &opts.pkg_version, &opts.pkg_module] {
        h = fnv1a_step(h, &[0x1e]);
        if let Some(val) = opt {
            h = fnv1a_step(h, val.as_bytes());
        }
    }
    h
}

pub(crate) fn next_cache_tmp_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn try_restore_cached_bin(key: u64, output_bin: &Path) -> bool {
    let cached = cache_dir().join(format!("bin_{key:016x}"));
    if !cached.exists() {
        return false;
    }
    if let Some(parent) = output_bin.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = output_bin.with_extension(format!("tmp.{}", next_cache_tmp_id()));
    if fs::hard_link(&cached, &tmp).is_ok() {
        if fs::rename(&tmp, output_bin).is_ok() {
            return true;
        }
        let _ = fs::remove_file(&tmp);
    }
    #[cfg(unix)]
    {
        Command::new("cp")
            .arg("-f")
            .arg(&cached)
            .arg(output_bin)
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(unix))]
    {
        if fs::copy(&cached, &tmp).is_ok() {
            if fs::rename(&tmp, output_bin).is_ok() {
                return true;
            }
            let _ = fs::remove_file(&tmp);
        }
        false
    }
}

pub(crate) fn store_cached_bin(key: u64, output_bin: &Path) {
    let dir = cache_dir();
    if fs::create_dir_all(&dir).is_ok() {
        let cached = dir.join(format!("bin_{key:016x}"));
        let tmp = dir.join(format!("bin_{key:016x}.tmp.{}", next_cache_tmp_id()));
        if fs::copy(output_bin, &tmp).is_ok() {
            let _ = fs::rename(&tmp, &cached);
        } else {
            let _ = fs::remove_file(&tmp);
        }
    }
}
