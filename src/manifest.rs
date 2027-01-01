//! Pure-`std` `zev.toml` manifest parser, SemVer constraint matcher, SHA-256 hasher,
//! and deterministic `zev.lock` generator for local & first-party packages.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let base = raw.trim().trim_start_matches('v').split('-').next()?;
        let mut parts = base.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().unwrap_or("0").parse().ok()?;
        let patch = parts.next().unwrap_or("0").parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    pub fn matches(&self, req: &str) -> bool {
        let r = req.trim();
        if r.is_empty() || r == "*" {
            return true;
        }
        for clause in r.split(',') {
            let c = clause.trim();
            if c.is_empty() {
                continue;
            }
            if !self.matches_single(c) {
                return false;
            }
        }
        true
    }

    fn matches_single(&self, c: &str) -> bool {
        if let Some(rest) = c.strip_prefix(">=") {
            return SemVer::parse(rest).is_some_and(|v| self >= &v);
        }
        if let Some(rest) = c.strip_prefix("<=") {
            return SemVer::parse(rest).is_some_and(|v| self <= &v);
        }
        if let Some(rest) = c.strip_prefix('>') {
            return SemVer::parse(rest).is_some_and(|v| self > &v);
        }
        if let Some(rest) = c.strip_prefix('<') {
            return SemVer::parse(rest).is_some_and(|v| self < &v);
        }
        if let Some(rest) = c.strip_prefix('=') {
            return SemVer::parse(rest).is_some_and(|v| self == &v);
        }
        if let Some(rest) = c.strip_prefix('^') {
            let Some(v) = SemVer::parse(rest) else {
                return false;
            };
            if v.major > 0 {
                return self >= &v && self.major == v.major;
            }
            if v.minor > 0 {
                return self >= &v && self.major == 0 && self.minor == v.minor;
            }
            return self == &v;
        }
        if let Some(rest) = c.strip_prefix('~') {
            let Some(v) = SemVer::parse(rest) else {
                return false;
            };
            return self >= &v && self.major == v.major && self.minor == v.minor;
        }
        SemVer::parse(c).is_some_and(|v| self == &v)
    }
}

#[derive(Debug, Clone, Default)]
pub struct DepSpec {
    pub version: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NativeSpec {
    pub allow_ffi: bool,
    pub c_sources: Vec<String>,
    pub include_dirs: Vec<String>,
    pub libs: Vec<String>,
}

impl NativeSpec {
    pub fn has_inputs(&self) -> bool {
        !self.c_sources.is_empty() || !self.libs.is_empty()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Manifest {
    pub name: String,
    pub version: Option<String>,
    pub description: Option<String>,
    pub license: Option<String>,
    pub repository: Option<String>,
    pub authors: Vec<String>,
    pub entry: Option<String>,
    pub sdk: Option<String>,
    pub dependencies: BTreeMap<String, DepSpec>,
    pub workspace_members: Vec<String>,
    pub native: NativeSpec,
}

impl Manifest {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join("zev.toml");
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("failed to read '{}': {}", path.display(), e))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut m = Manifest::default();
        let mut section = String::new();
        for (line_no, raw) in text.lines().enumerate() {
            let line = strip_comment(raw).trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_string();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                return Err(format!(
                    "zev.toml line {}: expected 'key = value'",
                    line_no + 1
                ));
            };
            let key = k.trim();
            let val = v.trim();
            match section.as_str() {
                "package" => match key {
                    "name" => m.name = unquote(val),
                    "version" => m.version = Some(unquote(val)),
                    "description" => m.description = Some(unquote(val)),
                    "license" => m.license = Some(unquote(val)),
                    "repository" => m.repository = Some(unquote(val)),
                    "entry" => m.entry = Some(unquote(val)),
                    "authors" => m.authors = parse_str_array(val),
                    _ => {}
                },
                "environment" => {
                    if key == "sdk" {
                        m.sdk = Some(unquote(val));
                    }
                }
                "workspace" => {
                    if key == "members" {
                        m.workspace_members = parse_str_array(val);
                    }
                }
                "dependencies" => {
                    let dep = parse_dep_spec(val);
                    m.dependencies.insert(key.to_string(), dep);
                }
                "native" => match key {
                    "allow_ffi" => match val {
                        "true" => m.native.allow_ffi = true,
                        "false" => m.native.allow_ffi = false,
                        _ => {
                            return Err(format!(
                                "zev.toml line {}: expected boolean for 'allow_ffi'",
                                line_no + 1
                            ));
                        }
                    },
                    "c_sources" => m.native.c_sources = parse_str_array(val),
                    "include_dirs" => m.native.include_dirs = parse_str_array(val),
                    "libs" => m.native.libs = parse_str_array(val),
                    _ => {}
                },
                _ => {}
            }
        }
        Ok(m)
    }

    pub fn resolve_entry(&self, dir: &Path) -> Option<PathBuf> {
        if let Some(e) = &self.entry {
            let p = dir.join(e);
            if p.exists() {
                return Some(p);
            }
        }
        for cand in ["src/main.zev", "src/lib.zev"] {
            let p = dir.join(cand);
            if p.exists() {
                return Some(p);
            }
        }
        None
    }

    pub fn check_sdk(&self, current_sdk: &str) -> Result<(), String> {
        let Some(req) = &self.sdk else {
            return Ok(());
        };
        let Some(cur) = SemVer::parse(current_sdk) else {
            return Ok(());
        };
        if !cur.matches(req) {
            return Err(format!(
                "SDK mismatch: project requires sdk '{}', but installed zev is '{}'",
                req, current_sdk
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockEntry {
    pub name: String,
    pub version: String,
    pub source: String,
    pub checksum: String,
}

#[derive(Debug, Clone, Default)]
pub struct LockFile {
    pub packages: Vec<LockEntry>,
}

impl LockFile {
    pub fn render(&self) -> String {
        let mut out = String::from("# Generated by zev — do not edit by hand.\nversion = 1\n");
        let mut sorted = self.packages.clone();
        sorted.sort_by(|a, b| a.name.cmp(&b.name));
        for p in sorted {
            out.push_str(&format!(
                "\n[[package]]\nname = \"{}\"\nversion = \"{}\"\nsource = \"{}\"\nchecksum = \"{}\"\n",
                p.name, p.version, p.source, p.checksum
            ));
        }
        out
    }

    pub fn parse(text: &str) -> Self {
        let mut lf = LockFile::default();
        let mut cur: Option<LockEntry> = None;
        for raw in text.lines() {
            let line = strip_comment(raw).trim();
            if line.is_empty() {
                continue;
            }
            if line == "[[package]]" {
                if let Some(e) = cur.take() {
                    lf.packages.push(e);
                }
                cur = Some(LockEntry {
                    name: String::new(),
                    version: String::new(),
                    source: String::new(),
                    checksum: String::new(),
                });
                continue;
            }
            if let (Some(entry), Some((k, v))) = (cur.as_mut(), line.split_once('=')) {
                let val = unquote(v.trim());
                match k.trim() {
                    "name" => entry.name = val,
                    "version" => entry.version = val,
                    "source" => entry.source = val,
                    "checksum" => entry.checksum = val,
                    _ => {}
                }
            }
        }
        if let Some(e) = cur.take() {
            lf.packages.push(e);
        }
        lf
    }
}

/// Resolve all local `[dependencies]` of `dir`, verify SemVer constraints,
/// compute deterministic SHA-256 checksums, and return the resulting `LockFile`.
pub fn resolve_local_lock(dir: &Path, manifest: &Manifest) -> Result<LockFile, String> {
    let mut entries = Vec::new();
    for (name, spec) in &manifest.dependencies {
        let pkg_dir = find_local_package_dir(dir, name, spec).ok_or_else(|| {
            format!(
                "dependency '{}' not found locally (checked path and packages/{})",
                name, name
            )
        })?;
        let pkg_manifest = Manifest::load(&pkg_dir).unwrap_or_default();
        if let Err(e) = pkg_manifest.check_sdk(env!("CARGO_PKG_VERSION")) {
            return Err(format!("dependency '{}': {}", name, e));
        }
        let pkg_ver = pkg_manifest
            .version
            .clone()
            .unwrap_or_else(|| "0.1.0".to_string());
        if let Some(req) = &spec.version {
            let sv = SemVer::parse(&pkg_ver)
                .ok_or_else(|| format!("package '{}' has invalid semver '{}'", name, pkg_ver))?;
            if !sv.matches(req) {
                return Err(format!(
                    "dependency '{}' requires version '{}', but local package at '{}' is '{}'",
                    name,
                    req,
                    pkg_dir.display(),
                    pkg_ver
                ));
            }
        }
        let checksum = hash_package_dir(&pkg_dir)?;
        let abs_proj = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let abs_pkg = fs::canonicalize(&pkg_dir).unwrap_or_else(|_| pkg_dir.clone());
        let rel = relative_path(&abs_proj, &abs_pkg);
        let source = format!("local:{}", rel);
        entries.push(LockEntry {
            name: name.clone(),
            version: pkg_ver,
            source,
            checksum: format!("sha256:{}", checksum),
        });
    }
    Ok(LockFile { packages: entries })
}

fn relative_path(from: &Path, to: &Path) -> String {
    use std::path::Component;
    let f: Vec<Component<'_>> = from.components().collect();
    let t: Vec<Component<'_>> = to.components().collect();
    let mut common = 0;
    while common < f.len() && common < t.len() && f[common] == t[common] {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..f.len() {
        parts.push("..".to_string());
    }
    for c in &t[common..] {
        parts.push(c.as_os_str().to_string_lossy().to_string());
    }
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

fn find_local_package_dir(project_dir: &Path, name: &str, spec: &DepSpec) -> Option<PathBuf> {
    if let Some(rel) = &spec.path {
        let p = project_dir.join(rel);
        if p.is_dir() {
            return Some(fs::canonicalize(&p).unwrap_or(p));
        }
        return None;
    }
    // Walk ancestors looking for `packages/<name>/zev.toml`.
    let abs = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    let mut cur: Option<&Path> = Some(abs.as_path());
    while let Some(d) = cur {
        let cand = d.join("packages").join(name);
        if cand.join("zev.toml").exists()
            || cand.join("src/main.zev").exists()
            || cand.join("src/lib.zev").exists()
        {
            return Some(cand);
        }
        cur = d.parent();
    }
    None
}

/// Deterministic SHA-256 over all sorted `.zev` files + `zev.toml` in a package directory.
pub fn hash_package_dir(dir: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    collect_files(dir, &mut files);
    files.sort();
    let mut hasher = Sha256::new();
    for p in files {
        let rel = p.strip_prefix(dir).unwrap_or(&p).to_string_lossy();
        hasher.update(rel.as_bytes());
        hasher.update(&[0]);
        let bytes = fs::read(&p)
            .map_err(|e| format!("failed to read '{}' for hashing: {}", p.display(), e))?;
        hasher.update(&bytes);
        hasher.update(&[0]);
    }
    Ok(hasher.finalize_hex())
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if name != ".git" && name != "target" {
                collect_files(&p, out);
            }
        } else if name == "zev.toml" || name.ends_with(".zev") {
            out.push(p);
        }
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_str = false;
    let mut prev = ' ';
    for (i, c) in line.char_indices() {
        if c == '"' && prev != '\\' {
            in_str = !in_str;
        } else if c == '#' && !in_str {
            return &line[..i];
        }
        prev = c;
    }
    line
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

fn parse_str_array(s: &str) -> Vec<String> {
    let s = s.trim();
    let inner = s
        .strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
        .unwrap_or(s);
    inner
        .split(',')
        .map(|p| unquote(p.trim()))
        .filter(|p| !p.is_empty())
        .collect()
}

fn parse_dep_spec(val: &str) -> DepSpec {
    let v = val.trim();
    if v.starts_with('{') && v.ends_with('}') {
        let mut spec = DepSpec::default();
        for part in v[1..v.len() - 1].split(',') {
            if let Some((k, pv)) = part.split_once('=') {
                match k.trim() {
                    "version" => spec.version = Some(unquote(pv)),
                    "path" => spec.path = Some(unquote(pv)),
                    _ => {}
                }
            }
        }
        spec
    } else {
        DepSpec {
            version: Some(unquote(v)),
            path: None,
        }
    }
}

/// Minimal FIPS 180-4 SHA-256 implementation (pure `std`, zero crates).
pub(crate) struct Sha256 {
    h: [u32; 8],
    buf: Vec<u8>,
    len_bits: u64,
}

const K256: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Sha256 {
    pub(crate) fn new() -> Self {
        Self {
            h: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: Vec::with_capacity(64),
            len_bits: 0,
        }
    }

    pub(crate) fn update(&mut self, data: &[u8]) {
        self.len_bits = self.len_bits.wrapping_add((data.len() as u64) * 8);
        self.buf.extend_from_slice(data);
        while self.buf.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&self.buf[..64]);
            self.compress(&block);
            self.buf.drain(..64);
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K256[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
        self.h[5] = self.h[5].wrapping_add(f);
        self.h[6] = self.h[6].wrapping_add(g);
        self.h[7] = self.h[7].wrapping_add(h);
    }

    pub(crate) fn finalize_hex(mut self) -> String {
        let len_bits = self.len_bits;
        self.buf.push(0x80);
        while (self.buf.len() % 64) != 56 {
            self.buf.push(0);
        }
        self.buf.extend_from_slice(&len_bits.to_be_bytes());
        while self.buf.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&self.buf[..64]);
            self.compress(&block);
            self.buf.drain(..64);
        }
        let mut hex = String::with_capacity(64);
        for word in self.h {
            hex.push_str(&format!("{:08x}", word));
        }
        hex
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_matching_rules() {
        let v = SemVer::parse("0.2.3").unwrap();
        assert!(v.matches(">=0.2.0"));
        assert!(v.matches("^0.2.0"));
        assert!(!v.matches("^0.3.0"));
        assert!(v.matches("~0.2.1"));
        assert!(!v.matches("~0.3.0"));
        assert!(v.matches(">=0.2.0, <0.3.0"));
        assert!(!v.matches(">=0.2.0, <0.2.2"));
        assert!(SemVer::parse("1.4.0").unwrap().matches("^1.2.3"));
        assert!(!SemVer::parse("2.0.0").unwrap().matches("^1.2.3"));
    }

    #[test]
    fn manifest_parse_and_lock_roundtrip() {
        let raw = r#"
[package]
name = "demo"
version = "0.1.0"
description = "Demo app"
license = "MIT"
authors = ["Alice", "Bob"]

[environment]
sdk = ">=0.2.0"

[dependencies]
http = "^0.1.0"
local_lib = { path = "../local_lib", version = ">=0.1.0" }
"#;
        let m = Manifest::parse(raw).unwrap();
        assert_eq!(m.name, "demo");
        assert_eq!(m.authors, vec!["Alice", "Bob"]);
        assert_eq!(m.sdk.as_deref(), Some(">=0.2.0"));
        assert_eq!(m.dependencies["http"].version.as_deref(), Some("^0.1.0"));
        assert_eq!(
            m.dependencies["local_lib"].path.as_deref(),
            Some("../local_lib")
        );
        assert!(m.check_sdk("0.2.0-dev").is_ok());
        assert!(m.check_sdk("0.1.9").is_err());

        let lf = LockFile {
            packages: vec![LockEntry {
                name: "http".into(),
                version: "0.1.0".into(),
                source: "local:packages/http".into(),
                checksum: "sha256:abc".into(),
            }],
        };
        let rendered = lf.render();
        let parsed = LockFile::parse(&rendered);
        assert_eq!(parsed.packages, lf.packages);
    }

    #[test]
    fn manifest_parses_native_section() {
        let raw = r#"
[package]
name = "ui_app"
version = "0.1.0"

[native]
allow_ffi = true
c_sources = ["native/shim.c", "native/text.c"]
include_dirs = ["native/include"]
libs = ["m", "native/libhost.a"]
"#;
        let m = Manifest::parse(raw).unwrap();
        assert!(m.native.allow_ffi);
        assert!(m.native.has_inputs());
        assert_eq!(m.native.c_sources, vec!["native/shim.c", "native/text.c"]);
        assert_eq!(m.native.include_dirs, vec!["native/include"]);
        assert_eq!(m.native.libs, vec!["m", "native/libhost.a"]);

        let bad = "[native]\nallow_ffi = yes\n";
        assert!(Manifest::parse(bad).is_err());
    }

    #[test]
    fn sha256_empty_vector() {
        let s = Sha256::new();
        assert_eq!(
            s.finalize_hex(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
