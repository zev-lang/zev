use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::types::*;

pub(crate) fn hash_package_dir(dir: &Path) -> String {
    let mut files: Vec<PathBuf> = Vec::new();
    fn collect(root: &Path, cur: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(cur) else {
            return;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let n = name.to_string_lossy();
            if n == "target" || n == ".git" || n == ".zev-cache" {
                continue;
            }
            if p.is_dir() {
                collect(root, &p, out);
            } else if n == "zev.mod" || p.extension().is_some_and(|e| e == "zev") {
                if let Ok(rel) = p.strip_prefix(root) {
                    out.push(rel.to_path_buf());
                }
            }
        }
    }
    collect(dir, dir, &mut files);
    files.sort();
    let mut h: u64 = 0xcbf29ce484222325;
    for rel in files {
        for b in rel.to_string_lossy().as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        if let Ok(bytes) = fs::read(dir.join(&rel)) {
            for b in bytes {
                h ^= b as u64;
                h = h.wrapping_mul(0x100000001b3);
            }
        }
    }
    format!("{h:016x}")
}

pub(super) fn read_lockfile_pins(lock_path: &Path) -> HashMap<String, String> {
    read_lockfile_field(lock_path, "rev")
}

pub(super) fn read_lockfile_hashes(lock_path: &Path) -> HashMap<String, String> {
    read_lockfile_field(lock_path, "hash")
}

fn read_lockfile_field(lock_path: &Path, field: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(text) = fs::read_to_string(lock_path) else {
        return out;
    };
    let needle = format!("{field}: \"");
    let mut current_dep: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('"') {
            if let Some((name, _)) = rest.split_once("\":") {
                current_dep = Some(name.to_string());
            }
        }
        if let Some(dep_name) = &current_dep {
            if let Some(after_val) = trimmed.split(&needle).nth(1) {
                if let Some((val, _)) = after_val.split_once('"') {
                    out.insert(dep_name.clone(), val.to_string());
                }
            }
            if trimmed.ends_with("},") || trimmed == "}" {
                current_dep = None;
            }
        }
    }
    out
}

fn format_lockfile(
    manifest: &ZevManifest,
    resolved_git_revs: &HashMap<String, String>,
    resolved_hashes: &HashMap<String, String>,
) -> String {
    let pkg_name = manifest.effective_name();
    let mod_name = manifest.module.as_deref().unwrap_or(pkg_name);
    let version = manifest
        .package
        .as_ref()
        .map(|p| p.version.as_str())
        .unwrap_or("0.0.0");

    let mut out = format!(
        "// Auto-generated lockfile for Zev package `{pkg_name}`\nlock_version: \"1\"\n\npackage {{\n    name: \"{pkg_name}\",\n    module: \"{mod_name}\",\n    version: \"{version}\",\n}}\n\ndependencies {{\n"
    );
    for dep in &manifest.deps {
        match &dep.source {
            DependencySource::Path(p) => {
                let mut parts = vec![format!("path: \"{p}\"")];
                if let Some(h) = resolved_hashes.get(&dep.name) {
                    parts.push(format!("hash: \"{h}\""));
                }
                out.push_str(&format!("    \"{}\": {{ {} }},\n", dep.name, parts.join(", ")));
            }
            DependencySource::Git {
                url,
                tag,
                rev,
                branch,
            } => {
                let mut parts = vec![format!("git: \"{url}\"")];
                if let Some(t) = tag {
                    parts.push(format!("tag: \"{t}\""));
                }
                if let Some(b) = branch {
                    parts.push(format!("branch: \"{b}\""));
                }
                if let Some(r) = resolved_git_revs.get(&dep.name).or(rev.as_ref()) {
                    parts.push(format!("rev: \"{r}\""));
                }
                if let Some(h) = resolved_hashes.get(&dep.name) {
                    parts.push(format!("hash: \"{h}\""));
                }
                out.push_str(&format!("    \"{}\": {{ {} }},\n", dep.name, parts.join(", ")));
            }
            DependencySource::System { lib, header } => {
                let mut parts = vec![format!("system: \"{lib}\"")];
                if let Some(h) = header {
                    parts.push(format!("header: \"{h}\""));
                }
                out.push_str(&format!("    \"{}\": {{ {} }},\n", dep.name, parts.join(", ")));
            }
            DependencySource::Workspace => {
                let mut parts = vec!["workspace: true".to_string()];
                if let Some(h) = resolved_hashes.get(&dep.name) {
                    parts.push(format!("hash: \"{h}\""));
                }
                out.push_str(&format!("    \"{}\": {{ {} }},\n", dep.name, parts.join(", ")));
            }
        }
    }
    out.push_str("}\n");
    out
}

pub(super) fn write_lockfile_if_changed(
    manifest_dir: &Path,
    manifest: &ZevManifest,
    resolved_git_revs: &HashMap<String, String>,
    resolved_hashes: &HashMap<String, String>,
) -> Result<(), String> {
    let lock_path = manifest_dir.join("zev.lock");
    let content = format_lockfile(manifest, resolved_git_revs, resolved_hashes);
    if fs::read_to_string(&lock_path).ok().as_deref() == Some(content.as_str()) {
        return Ok(());
    }
    fs::write(&lock_path, content)
        .map_err(|e| format!("failed to write `{}`: {e}", lock_path.display()))
}

