use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::lock::{read_lockfile_pins, write_lockfile_if_changed};
use super::parser::parse_manifest;
use super::types::*;

pub fn discover_manifest(start_dir: &Path) -> Result<Option<(PathBuf, ZevManifest)>, String> {
    let mut cur = Some(start_dir);
    while let Some(dir) = cur {
        let candidate = dir.join("zev.mod");
        if candidate.is_file() {
            let text = fs::read_to_string(&candidate)
                .map_err(|e| format!("failed to read `{}`: {e}", candidate.display()))?;
            let mut manifest = parse_manifest(&text)?;
            if manifest.workspace.is_none() {
                manifest.workspace_root = find_workspace_root(dir);
            }
            return Ok(Some((dir.to_path_buf(), manifest)));
        }
        cur = dir.parent();
    }
    Ok(None)
}

fn find_workspace_root(member_dir: &Path) -> Option<PathBuf> {
    let canon_member = fs::canonicalize(member_dir).unwrap_or_else(|_| member_dir.to_path_buf());
    let mut cur = member_dir.parent();
    while let Some(dir) = cur {
        let candidate = dir.join("zev.mod");
        if candidate.is_file() {
            if let Ok(text) = fs::read_to_string(&candidate) {
                if let Ok(root_m) = parse_manifest(&text) {
                    if let Some(ws) = &root_m.workspace {
                        let is_member = ws.members.iter().any(|rel| {
                            let mp = fs::canonicalize(dir.join(rel)).unwrap_or_else(|_| dir.join(rel));
                            mp == canon_member
                        });
                        if is_member {
                            return Some(dir.to_path_buf());
                        }
                    }
                }
            }
        }
        cur = dir.parent();
    }
    None
}

pub fn collect_zev_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            collect_zev_files_recursive(&p, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some("zev") {
            out.push(p);
        }
    }
}

pub fn init_project(dir: &Path, pkg_name: &str, is_lib: bool) -> Result<(), String> {
    let manifest_path = dir.join("zev.mod");
    if manifest_path.exists() {
        return Err(format!(
            "`{}` already exists in this directory",
            manifest_path.display()
        ));
    }

    let src_dir = dir.join("src");
    fs::create_dir_all(&src_dir)
        .map_err(|e| format!("failed to create `{}`: {e}", src_dir.display()))?;

    let (art_block, entry_rel, starter) = if is_lib {
        (
            format!(
                "    lib \"{pkg_name}\" {{\n        entry: \"src/lib.zev\",\n        kind: static,\n        opt: debug,\n    }},"
            ),
            "src/lib.zev",
            r#"@repr("c")
pub struct Pair {
    pub a: i32
    pub b: i32
}

pub fn add_pair(p: Pair) -> i32 {
    return p.a + p.b
}

@test
fn test_add_pair() {
    let p = Pair { a: 2, b: 3 }
    assert(add_pair(p) == 5)
}
"#,
        )
    } else {
        (
            format!(
                "    bin \"{pkg_name}\" {{\n        entry: \"src/main.zev\",\n        opt: debug,\n    }},"
            ),
            "src/main.zev",
            r#"use std.io

fn greet(n: i32) -> i32 {
    return n + 1
}

fn main() {
    io.println(greet(41))
}

@test
fn test_greet() {
    assert(greet(41) == 42)
}
"#,
        )
    };

    let mod_id = pkg_name.replace('-', "_");
    let zev_mod = format!(
        "module {mod_id}\n\npackage {{\n    name: \"{pkg_name}\",\n    version: \"0.1.0\",\n}}\n\ntargets {{\n    default: native,\n}}\n\nartifacts {{\n{art_block}\n}}\n"
    );
    fs::write(&manifest_path, zev_mod)
        .map_err(|e| format!("failed to write `{}`: {e}", manifest_path.display()))?;

    let entry_path = dir.join(entry_rel);
    if !entry_path.exists() {
        fs::write(&entry_path, starter)
            .map_err(|e| format!("failed to write `{}`: {e}", entry_path.display()))?;
    }

    if let Ok(parsed) = parse_manifest(&fs::read_to_string(&manifest_path).unwrap_or_default()) {
        let _ = write_lockfile_if_changed(dir, &parsed, &HashMap::new());
    }

    Ok(())
}


pub fn resolve_dependencies(
    manifest_dir: &Path,
    manifest: &ZevManifest,
) -> Result<HashMap<String, PathBuf>, String> {
    let mut out = HashMap::new();
    let pinned_revs = read_lockfile_pins(&manifest_dir.join("zev.lock"));
    let mut resolved_git_revs = HashMap::new();
    let ws_root_manifest = manifest
        .workspace_root
        .as_ref()
        .and_then(|wr| fs::read_to_string(wr.join("zev.mod")).ok())
        .and_then(|txt| parse_manifest(&txt).ok())
        .map(|m| (manifest.workspace_root.clone().unwrap(), m));
    resolve_deps_rec(
        manifest_dir,
        manifest,
        ws_root_manifest.as_ref(),
        &pinned_revs,
        &mut resolved_git_revs,
        &mut out,
    )?;
    let _ = write_lockfile_if_changed(manifest_dir, manifest, &resolved_git_revs);
    Ok(out)
}

fn resolve_deps_rec(
    manifest_dir: &Path,
    manifest: &ZevManifest,
    ws_root: Option<&(PathBuf, ZevManifest)>,
    pinned_revs: &HashMap<String, String>,
    resolved_git_revs: &mut HashMap<String, String>,
    out: &mut HashMap<String, PathBuf>,
) -> Result<(), String> {
    for dep in &manifest.deps {
        if dep.name.is_empty()
            || dep.name.contains('/')
            || dep.name.contains('\\')
            || dep.name.contains("..")
        {
            return Err(format!("invalid dependency name `{}`", dep.name));
        }

        let (dep_dir, is_zev_pkg) = match &dep.source {
            DependencySource::Path(rel) => {
                let p = manifest_dir.join(rel);
                (fs::canonicalize(&p).unwrap_or(p), true)
            }
            DependencySource::Git {
                url,
                tag,
                rev,
                branch,
            } => {
                let cache_root = global_deps_cache_dir();
                fs::create_dir_all(&cache_root)
                    .map_err(|e| format!("failed to create `{}`: {e}", cache_root.display()))?;
                let target = cache_root.join(&dep.name);
                let git_ref = tag.as_deref().or(branch.as_deref());
                let effective_rev = rev.as_deref().or_else(|| pinned_revs.get(&dep.name).map(|s| s.as_str()));
                if !target.exists() {
                    let mut cmd = Command::new("git");
                    cmd.arg("clone").arg("--depth").arg("1");
                    if let Some(r) = git_ref {
                        cmd.arg("--branch").arg(r);
                    }
                    cmd.arg(url).arg(&target);
                    let status = cmd
                        .status()
                        .map_err(|e| format!("failed to invoke git: {e}"))?;
                    if !status.success() {
                        return Err(format!("git clone failed for dependency `{}`", dep.name));
                    }
                    if let Some(r) = effective_rev {
                        let _ = Command::new("git")
                            .arg("-C")
                            .arg(&target)
                            .args(["checkout", r])
                            .status();
                    }
                } else if let Some(r) = effective_rev.or(git_ref) {
                    let _ = Command::new("git")
                        .arg("-C")
                        .arg(&target)
                        .args(["fetch", "--depth", "1", "origin", r])
                        .status();
                    let _ = Command::new("git")
                        .arg("-C")
                        .arg(&target)
                        .args(["checkout", "FETCH_HEAD"])
                        .status();
                }
                if let Ok(out_rev) = Command::new("git")
                    .arg("-C")
                    .arg(&target)
                    .args(["rev-parse", "HEAD"])
                    .output()
                {
                    if out_rev.status.success() {
                        let sha = String::from_utf8_lossy(&out_rev.stdout).trim().to_string();
                        if !sha.is_empty() {
                            resolved_git_revs.insert(dep.name.clone(), sha);
                        }
                    }
                }
                (target, true)
            }
            DependencySource::System { .. } => (PathBuf::new(), false),
            DependencySource::Workspace => {
                let Some((wr_dir, wr_man)) = ws_root else {
                    return Err(format!(
                        "dependency `{}` uses `workspace: true`, but no workspace root `zev.mod` was found",
                        dep.name
                    ));
                };
                if let Some(root_dep) = wr_man.deps.iter().find(|d| d.name == dep.name) {
                    if let DependencySource::Path(rel) = &root_dep.source {
                        let p = wr_dir.join(rel);
                        (fs::canonicalize(&p).unwrap_or(p), true)
                    } else {
                        return Err(format!(
                            "workspace dependency `{}` must resolve to a path or workspace member",
                            dep.name
                        ));
                    }
                } else if let Some(ws) = &wr_man.workspace {
                    let mut matched = None;
                    for rel in &ws.members {
                        let mdir = wr_dir.join(rel);
                        if let Ok(txt) = fs::read_to_string(mdir.join("zev.mod")) {
                            if let Ok(mm) = parse_manifest(&txt) {
                                if mm.effective_name() == dep.name
                                    || mm.module.as_deref() == Some(dep.name.as_str())
                                {
                                    matched = Some(fs::canonicalize(&mdir).unwrap_or(mdir));
                                    break;
                                }
                            }
                        }
                    }
                    let Some(mpath) = matched else {
                        return Err(format!(
                            "workspace dependency `{}` not found in root `dependencies` or `workspace.members`",
                            dep.name
                        ));
                    };
                    (mpath, true)
                } else {
                    return Err(format!(
                        "workspace dependency `{}` could not be resolved",
                        dep.name
                    ));
                }
            }
        };

        if !is_zev_pkg {
            continue;
        }

        if let Some(existing) = out.get(&dep.name) {
            if existing != &dep_dir {
                return Err(format!(
                    "conflicting dependency `{}`: `{}` vs `{}`",
                    dep.name,
                    existing.display(),
                    dep_dir.display()
                ));
            }
            continue;
        }
        out.insert(dep.name.clone(), dep_dir.clone());
        if let Some(nested_mod) = Some(dep_dir.join("zev.mod")).filter(|p| p.is_file()) {
            let text = fs::read_to_string(&nested_mod)
                .map_err(|e| format!("failed to read `{}`: {e}", nested_mod.display()))?;
            let nested = parse_manifest(&text)?;
            resolve_deps_rec(&dep_dir, &nested, ws_root, pinned_revs, resolved_git_revs, out)?;
        }
    }
    Ok(())
}

fn global_deps_cache_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("ZEV_CACHE_DIR") {
        if !custom.is_empty() {
            return PathBuf::from(custom).join("deps");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("zev").join("deps");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".cache").join("zev").join("deps");
        }
    }
    std::env::temp_dir().join("zev_deps")
}
