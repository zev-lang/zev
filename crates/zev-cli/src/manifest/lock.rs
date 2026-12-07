use std::collections::HashMap;
use std::fs;
use std::path::Path;

use super::types::*;

pub(super) fn read_lockfile_pins(lock_path: &Path) -> HashMap<String, String> {
    let mut pins = HashMap::new();
    let Ok(text) = fs::read_to_string(lock_path) else {
        return pins;
    };
    let mut current_dep: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('"') {
            if let Some((name, _)) = rest.split_once("\":") {
                current_dep = Some(name.to_string());
            }
        }
        if let Some(dep_name) = &current_dep {
            if let Some(after_rev) = trimmed.split("rev: \"").nth(1) {
                if let Some((sha, _)) = after_rev.split_once('"') {
                    pins.insert(dep_name.clone(), sha.to_string());
                }
            }
            if trimmed.ends_with("},") || trimmed == "}" {
                current_dep = None;
            }
        }
    }
    pins
}

fn format_lockfile(manifest: &ZevManifest, resolved_git_revs: &HashMap<String, String>) -> String {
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
                out.push_str(&format!("    \"{}\": {{ path: \"{p}\" }},\n", dep.name));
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
                out.push_str(&format!("    \"{}\": {{ workspace: true }},\n", dep.name));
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
) -> Result<(), String> {
    let lock_path = manifest_dir.join("zev.lock");
    let content = format_lockfile(manifest, resolved_git_revs);
    if fs::read_to_string(&lock_path).ok().as_deref() == Some(content.as_str()) {
        return Ok(());
    }
    fs::write(&lock_path, content)
        .map_err(|e| format!("failed to write `{}`: {e}", lock_path.display()))
}

