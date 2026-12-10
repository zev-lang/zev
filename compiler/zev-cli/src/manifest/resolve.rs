use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::lock::{
    hash_package_dir, read_lockfile_hashes, read_lockfile_pins, write_lockfile_if_changed,
};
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
            validate_manifest_fs(dir, &manifest)?;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectTemplate {
    Bin,
    Lib,
    Workspace,
}

const ZEV_RESERVED_KEYWORDS: &[&str] = &[
    "fn", "let", "var", "mut", "move", "if", "else", "match", "for", "while", "loop",
    "return", "break", "continue", "struct", "enum", "trait", "impl", "pub", "use",
    "module", "extern", "unsafe", "region", "defer", "as", "and", "or", "not", "in",
    "true", "false", "self", "Self", "const", "type", "requires", "ensures", "assert",
    "panic", "sizeof", "alignof", "comptime", "union", "where", "std", "None", "Some",
    "ok", "err",
];

/// Validates a Zev package name and returns its normalized `module` identifier.
pub fn validate_package_name(name: &str) -> Result<String, String> {
    if name.is_empty() {
        return Err("package name must not be empty".to_string());
    }
    if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return Err(format!("invalid package name `{name}`: must not be a path"));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(format!(
            "invalid package name `{name}`: only ASCII letters, digits, `-`, and `_` are allowed"
        ));
    }
    let mod_id = name.replace('-', "_");
    let first = mod_id.as_bytes()[0];
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return Err(format!(
            "invalid package name `{name}`: must start with an ASCII letter or `_`"
        ));
    }
    if ZEV_RESERVED_KEYWORDS.contains(&name) || ZEV_RESERVED_KEYWORDS.contains(&mod_id.as_str()) {
        return Err(format!(
            "invalid package name `{name}`: `{mod_id}` is a reserved Zev keyword"
        ));
    }
    Ok(mod_id)
}

pub fn validate_manifest_fs(dir: &Path, m: &ZevManifest) -> Result<(), String> {
    if let Some(ws) = &m.workspace {
        if ws.members.is_empty() {
            return Err("zev.mod: `workspace.members` must not be empty".to_string());
        }
        for rel in &ws.members {
            let member_dir = dir.join(rel);
            if !member_dir.is_dir() {
                return Err(format!(
                    "zev.mod: workspace member `{rel}` directory does not exist (`{}`)",
                    member_dir.display()
                ));
            }
            if !member_dir.join("zev.mod").is_file() {
                return Err(format!(
                    "zev.mod: workspace member `{rel}` is missing `zev.mod`"
                ));
            }
        }
    }
    for art in &m.artifacts {
        if let Some(entry) = &art.entry {
            let entry_path = dir.join(entry);
            if !entry_path.is_file() {
                return Err(format!(
                    "zev.mod: artifact `{}` entry `{entry}` does not exist (`{}`)",
                    art.name,
                    entry_path.display()
                ));
            }
        }
        if let Some(art_dir) = &art.dir {
            let d = dir.join(art_dir);
            if !d.is_dir() {
                return Err(format!(
                    "zev.mod: artifact `{}` dir `{art_dir}` does not exist (`{}`)",
                    art.name,
                    d.display()
                ));
            }
        }
    }
    Ok(())
}

fn has_git_repo_in_ancestors(dir: &Path) -> bool {
    let abs = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut cur = Some(abs.as_path());
    while let Some(d) = cur {
        if d.join(".git").exists() {
            return true;
        }
        cur = d.parent();
    }
    false
}

fn maybe_git_init(dir: &Path) {
    if !has_git_repo_in_ancestors(dir) {
        let _ = Command::new("git").arg("init").arg("-q").current_dir(dir).status();
    }
}

fn write_common_project_files(dir: &Path, pkg_name: &str, is_workspace: bool) -> Result<(), String> {
    let gitignore_path = dir.join(".gitignore");
    if !gitignore_path.exists() {
        fs::write(&gitignore_path, "/target/\n*.ll\n*.o\n")
            .map_err(|e| format!("failed to write `{}`: {e}", gitignore_path.display()))?;
    }
    let readme_path = dir.join("README.md");
    if !readme_path.exists() {
        let body = if is_workspace {
            format!(
                "# {pkg_name}\n\nZev workspace.\n\n```bash\nzev build\nzev test\n```\n"
            )
        } else {
            format!(
                "# {pkg_name}\n\nA Zev project.\n\n```bash\nzev build\nzev run\nzev test\n```\n"
            )
        };
        fs::write(&readme_path, body)
            .map_err(|e| format!("failed to write `{}`: {e}", readme_path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
pub fn init_project(dir: &Path, pkg_name: &str, is_lib: bool) -> Result<(), String> {
    let template = if is_lib {
        ProjectTemplate::Lib
    } else {
        ProjectTemplate::Bin
    };
    init_project_with_template(dir, pkg_name, template)
}

pub fn new_project(
    dir: &Path,
    pkg_name: Option<&str>,
    template: ProjectTemplate,
) -> Result<String, String> {
    if dir.exists() {
        let is_non_empty = fs::read_dir(dir)
            .map(|mut rd| rd.next().is_some())
            .unwrap_or(true);
        if is_non_empty {
            return Err(format!(
                "destination `{}` already exists and is not empty",
                dir.display()
            ));
        }
    }
    let derived_name = match pkg_name {
        Some(n) => n.to_string(),
        None => dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && *s != ".")
            .ok_or_else(|| format!("cannot infer package name from `{}`", dir.display()))?
            .to_string(),
    };
    let _ = validate_package_name(&derived_name)?;
    fs::create_dir_all(dir)
        .map_err(|e| format!("failed to create `{}`: {e}", dir.display()))?;
    init_project_with_template(dir, &derived_name, template)?;
    Ok(derived_name)
}

pub fn init_project_with_template(
    dir: &Path,
    pkg_name: &str,
    template: ProjectTemplate,
) -> Result<(), String> {
    let mod_id = validate_package_name(pkg_name)?;
    let manifest_path = dir.join("zev.mod");
    if manifest_path.exists() {
        return Err(format!(
            "`{}` already exists in this directory",
            manifest_path.display()
        ));
    }

    if template == ProjectTemplate::Workspace {
        let core_dir = dir.join("packages/core");
        fs::create_dir_all(&core_dir)
            .map_err(|e| format!("failed to create `{}`: {e}", core_dir.display()))?;
        let ws_mod = "workspace {\n    members: [\"packages/core\"],\n}\n";
        fs::write(&manifest_path, ws_mod)
            .map_err(|e| format!("failed to write `{}`: {e}", manifest_path.display()))?;
        if !core_dir.join("zev.mod").exists() {
            init_project_with_template(&core_dir, "core", ProjectTemplate::Lib)?;
        }
        write_common_project_files(dir, pkg_name, true)?;
        maybe_git_init(dir);
        return Ok(());
    }

    let is_lib = template == ProjectTemplate::Lib;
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

    let zev_mod = format!(
        "module {mod_id}\n\npackage {{\n    name: \"{pkg_name}\",\n    version: \"0.1.0\",\n}}\n\ntargets {{\n    default: native,\n}}\n\nartifacts {{\n{art_block}\n}}\n"
    );
    fs::write(&manifest_path, zev_mod)
        .map_err(|e| format!("failed to write `{}`: {e}", manifest_path.display()))?;

    // Guard against overwriting existing source or test files in `zev init`
    let entry_path = dir.join(entry_rel);
    if !entry_path.exists() {
        fs::write(&entry_path, starter)
            .map_err(|e| format!("failed to write `{}`: {e}", entry_path.display()))?;
    }
    write_common_project_files(dir, pkg_name, false)?;
    maybe_git_init(dir);

    if let Ok(parsed) = parse_manifest(&fs::read_to_string(&manifest_path).unwrap_or_default()) {
        let _ = write_lockfile_if_changed(dir, &parsed, &HashMap::new(), &HashMap::new());
    }

    Ok(())
}


pub fn resolve_dependencies(
    manifest_dir: &Path,
    manifest: &ZevManifest,
) -> Result<HashMap<String, PathBuf>, String> {
    resolve_dependencies_with_mode(manifest_dir, manifest, false, false)
}

pub fn resolve_dependencies_with_mode(
    manifest_dir: &Path,
    manifest: &ZevManifest,
    locked: bool,
    update: bool,
) -> Result<HashMap<String, PathBuf>, String> {
    let mut out = HashMap::new();
    let lock_path = manifest_dir.join("zev.lock");
    let pinned_revs = if update {
        HashMap::new()
    } else {
        read_lockfile_pins(&lock_path)
    };
    let pinned_hashes = read_lockfile_hashes(&lock_path);
    let mut resolved_git_revs = HashMap::new();
    let mut resolved_hashes = HashMap::new();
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
        &mut resolved_hashes,
        &mut out,
    )?;
    if locked {
        if !resolved_hashes.is_empty() && !lock_path.is_file() {
            return Err("zev.lock is missing (run `zev update` to generate it)".to_string());
        }
        for (name, actual) in &resolved_hashes {
            let Some(expected) = pinned_hashes.get(name) else {
                return Err(format!(
                    "zev.lock is missing dependency `{name}` (run `zev update` to refresh)"
                ));
            };
            if expected != actual {
                return Err(format!(
                    "zev.lock checksum mismatch for `{name}`: expected `{expected}`, got `{actual}` (run `zev update` to refresh)"
                ));
            }
        }
        for (name, actual_rev) in &resolved_git_revs {
            let Some(expected_rev) = pinned_revs.get(name) else {
                return Err(format!(
                    "zev.lock is missing git revision for `{name}` (run `zev update` to refresh)"
                ));
            };
            if expected_rev != actual_rev {
                return Err(format!(
                    "zev.lock git revision mismatch for `{name}`: expected `{expected_rev}`, got `{actual_rev}` (run `zev update` to refresh)"
                ));
            }
        }
        if pinned_hashes.keys().any(|k| !resolved_hashes.contains_key(k)) {
            return Err("zev.lock is out of sync with zev.mod (run `zev update` to refresh)".to_string());
        }
    } else {
        let _ = write_lockfile_if_changed(manifest_dir, manifest, &resolved_git_revs, &resolved_hashes);
    }
    Ok(out)
}

pub fn add_dependency_to_manifest(manifest_dir: &Path, spec: &str) -> Result<String, String> {
    let mod_path = manifest_dir.join("zev.mod");
    let mut text = fs::read_to_string(&mod_path)
        .map_err(|e| format!("failed to read `{}`: {e}", mod_path.display()))?;
    let (dep_name, dep_entry) = if spec.starts_with("http://")
        || spec.starts_with("https://")
        || spec.starts_with("git@")
        || spec.ends_with(".git")
    {
        let raw_name = spec
            .rsplit('/')
            .next()
            .unwrap_or("dep")
            .trim_end_matches(".git")
            .to_string();
        (raw_name.clone(), format!("    \"{raw_name}\": {{ git: \"{spec}\" }},"))
    } else {
        let (explicit_name, path_str) = if let Some((n, p)) = spec.split_once('=') {
            (Some(n.trim().to_string()), p.trim())
        } else {
            (None, spec)
        };
        let target = if Path::new(path_str).is_absolute() {
            PathBuf::from(path_str)
        } else {
            manifest_dir.join(path_str)
        };
        let dep_mod_path = target.join("zev.mod");
        let name = if let Some(n) = explicit_name {
            n
        } else if let Ok(dep_txt) = fs::read_to_string(&dep_mod_path) {
            parse_manifest(&dep_txt)?
                .effective_name()
                .to_string()
        } else {
            target
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("dep")
                .to_string()
        };
        (name.clone(), format!("    \"{name}\": {{ path: \"{path_str}\" }},"))
    };

    if text.contains(&format!("\"{dep_name}\":")) {
        return Err(format!("dependency `{dep_name}` is already listed in `zev.mod`"));
    }

    if let Some(pos) = text.find("dependencies {") {
        let body_start = pos + "dependencies {".len();
        if let Some(insert_at) = find_closing_brace(&text, body_start) {
            let prefix = if text[..insert_at].ends_with('\n') { "" } else { "\n" };
            text.insert_str(insert_at, &format!("{prefix}{dep_entry}\n"));
        } else {
            text.push_str(&format!("\n{dep_entry}\n"));
        }
    } else {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("\ndependencies {{\n{dep_entry}\n}}\n"));
    }
    fs::write(&mod_path, &text)
        .map_err(|e| format!("failed to write `{}`: {e}", mod_path.display()))?;
    let parsed = parse_manifest(&text)?;
    let _ = resolve_dependencies_with_mode(manifest_dir, &parsed, false, true)?;
    Ok(dep_name)
}

fn resolve_deps_rec(
    manifest_dir: &Path,
    manifest: &ZevManifest,
    ws_root: Option<&(PathBuf, ZevManifest)>,
    pinned_revs: &HashMap<String, String>,
    resolved_git_revs: &mut HashMap<String, String>,
    resolved_hashes: &mut HashMap<String, String>,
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
                let git_ref = tag.as_deref().or(branch.as_deref());
                let effective_rev = rev.as_deref().or_else(|| pinned_revs.get(&dep.name).map(|s| s.as_str()));
                let target = cache_root.join(git_cache_dir_name(&dep.name, url, effective_rev.or(git_ref)));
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
        resolved_hashes.insert(dep.name.clone(), hash_package_dir(&dep_dir));
        if let Some(nested_mod) = Some(dep_dir.join("zev.mod")).filter(|p| p.is_file()) {
            let text = fs::read_to_string(&nested_mod)
                .map_err(|e| format!("failed to read `{}`: {e}", nested_mod.display()))?;
            let nested = parse_manifest(&text)?;
            resolve_deps_rec(
                &dep_dir,
                &nested,
                ws_root,
                pinned_revs,
                resolved_git_revs,
                resolved_hashes,
                out,
            )?;
        }
    }
    Ok(())
}

fn global_deps_cache_dir() -> PathBuf {
    zev_codegen::cache_subdir("deps")
}

fn find_closing_brace(text: &str, body_start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 1usize;
    let mut i = body_start;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn git_cache_dir_name(name: &str, url: &str, rev_or_ref: Option<&str>) -> String {
    let mut h = zev_codegen::fnv1a_hash(url.as_bytes());
    h = zev_codegen::fnv1a_step(h, &[0xff]);
    if let Some(r) = rev_or_ref {
        h = zev_codegen::fnv1a_step(h, r.as_bytes());
    }
    format!("{name}-{h:016x}")
}
