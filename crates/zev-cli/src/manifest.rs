use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    pub name: String,
    pub path: Option<String>,
    pub git: Option<String>,
    pub tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZevManifest {
    pub name: String,
    pub version: String,
    pub entry: String,
    pub kind: String, // "bin" | "lib"
    pub release: bool,
    pub libs: Vec<String>,
    pub deps: Vec<Dependency>,
}

impl Default for ZevManifest {
    fn default() -> Self {
        Self {
            name: "app".to_string(),
            version: "0.1.0".to_string(),
            entry: "src/main.zev".to_string(),
            kind: "bin".to_string(),
            release: false,
            libs: Vec::new(),
            deps: Vec::new(),
        }
    }
}

pub fn parse_manifest(src: &str) -> Result<ZevManifest, String> {
    let mut m = ZevManifest::default();
    let mut section = String::new();

    for (idx, raw_line) in src.lines().enumerate() {
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("zev.toml line {}: expected `key = value`", idx + 1));
        };
        let key = k.trim();
        let val = v.trim();

        match (section.as_str(), key) {
            ("package", "name") => m.name = parse_str(val, idx + 1)?,
            ("package", "version") => m.version = parse_str(val, idx + 1)?,
            ("package", "entry") => m.entry = parse_str(val, idx + 1)?,
            ("package", "kind") => {
                let kind = parse_str(val, idx + 1)?;
                if kind != "bin" && kind != "lib" {
                    return Err(format!(
                        "zev.toml line {}: `kind` must be \"bin\" or \"lib\"",
                        idx + 1
                    ));
                }
                m.kind = kind;
            }
            ("build", "release") => {
                m.release = match val {
                    "true" => true,
                    "false" => false,
                    _ => {
                        return Err(format!(
                            "zev.toml line {}: expected `true` or `false`",
                            idx + 1
                        ))
                    }
                };
            }
            ("build", "libs") => m.libs = parse_str_array(val, idx + 1)?,
            ("dependencies", dep_name) => {
                m.deps.push(parse_dependency(dep_name, val, idx + 1)?);
            }
            _ => {}
        }
    }

    Ok(m)
}

pub fn discover_manifest(start_dir: &Path) -> Result<Option<(PathBuf, ZevManifest)>, String> {
    let mut cur = Some(start_dir);
    while let Some(dir) = cur {
        let candidate = dir.join("zev.toml");
        if candidate.is_file() {
            let text = fs::read_to_string(&candidate)
                .map_err(|e| format!("failed to read `{}`: {e}", candidate.display()))?;
            let manifest = parse_manifest(&text)?;
            return Ok(Some((dir.to_path_buf(), manifest)));
        }
        cur = dir.parent();
    }
    Ok(None)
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
    let manifest_path = dir.join("zev.toml");
    if manifest_path.exists() {
        return Err(format!(
            "`{}` already exists in this directory",
            manifest_path.display()
        ));
    }

    let src_dir = dir.join("src");
    fs::create_dir_all(&src_dir)
        .map_err(|e| format!("failed to create `{}`: {e}", src_dir.display()))?;

    let (kind, entry_rel, starter) = if is_lib {
        (
            "lib",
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
            "bin",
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

    let toml = format!(
        "[package]\nname = \"{pkg_name}\"\nversion = \"0.1.0\"\nentry = \"{entry_rel}\"\nkind = \"{kind}\"\n\n[build]\nrelease = false\nlibs = []\n"
    );
    fs::write(&manifest_path, toml)
        .map_err(|e| format!("failed to write `{}`: {e}", manifest_path.display()))?;

    let entry_path = dir.join(entry_rel);
    if !entry_path.exists() {
        fs::write(&entry_path, starter)
            .map_err(|e| format!("failed to write `{}`: {e}", entry_path.display()))?;
    }

    Ok(())
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (i, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == '#' && !in_quotes {
            return &line[..i];
        }
    }
    line
}

fn parse_str(raw: &str, line_no: usize) -> Result<String, String> {
    let s = raw.trim();
    if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some(other) => out.push(other),
                    None => break,
                }
            } else {
                out.push(c);
            }
        }
        Ok(out)
    } else {
        Err(format!(
            "zev.toml line {line_no}: expected quoted string, got `{s}`"
        ))
    }
}

fn parse_str_array(raw: &str, line_no: usize) -> Result<Vec<String>, String> {
    let s = raw.trim();
    if !(s.starts_with('[') && s.ends_with(']')) {
        return Err(format!(
            "zev.toml line {line_no}: expected array `[...]`, got `{s}`"
        ));
    }
    let inner = s[1..s.len() - 1].trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for c in inner.chars() {
        if escaped {
            cur.push(c);
            escaped = false;
        } else if c == '\\' && in_quotes {
            cur.push(c);
            escaped = true;
        } else if c == '"' {
            in_quotes = !in_quotes;
            cur.push(c);
        } else if c == ',' && !in_quotes {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                items.push(parse_str(trimmed, line_no)?);
            }
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        items.push(parse_str(trimmed, line_no)?);
    }
    Ok(items)
}

fn parse_dependency(name: &str, raw: &str, line_no: usize) -> Result<Dependency, String> {
    let s = raw.trim();
    if s.starts_with('"') {
        let p = parse_str(s, line_no)?;
        return Ok(Dependency {
            name: name.to_string(),
            path: Some(p),
            git: None,
            tag: None,
        });
    }
    if !(s.starts_with('{') && s.ends_with('}')) {
        return Err(format!(
            "zev.toml line {line_no}: expected string or inline table `{{ path = \"...\" }}`"
        ));
    }
    let inner = s[1..s.len() - 1].trim();
    let mut dep = Dependency {
        name: name.to_string(),
        path: None,
        git: None,
        tag: None,
    };
    for part in inner.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((k, v)) = part.split_once('=') else {
            return Err(format!(
                "zev.toml line {line_no}: invalid dependency field `{part}`"
            ));
        };
        match k.trim() {
            "path" => dep.path = Some(parse_str(v, line_no)?),
            "git" => dep.git = Some(parse_str(v, line_no)?),
            "tag" => dep.tag = Some(parse_str(v, line_no)?),
            other => {
                return Err(format!(
                    "zev.toml line {line_no}: unknown dependency key `{other}`"
                ))
            }
        }
    }
    if dep.path.is_none() && dep.git.is_none() {
        return Err(format!(
            "zev.toml line {line_no}: dependency `{name}` must specify `path` or `git`"
        ));
    }
    Ok(dep)
}

pub fn resolve_dependencies(
    manifest_dir: &Path,
    manifest: &ZevManifest,
) -> Result<HashMap<String, PathBuf>, String> {
    let mut out = HashMap::new();
    resolve_deps_rec(manifest_dir, manifest, &mut out)?;
    Ok(out)
}

fn resolve_deps_rec(
    manifest_dir: &Path,
    manifest: &ZevManifest,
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
        let dep_dir = if let Some(rel) = &dep.path {
            let p = manifest_dir.join(rel);
            fs::canonicalize(&p).unwrap_or(p)
        } else if let Some(url) = &dep.git {
            let cache_root = manifest_dir.join(".zev").join("deps");
            fs::create_dir_all(&cache_root)
                .map_err(|e| format!("failed to create `{}`: {e}", cache_root.display()))?;
            let target = cache_root.join(&dep.name);
            if !target.exists() {
                let mut cmd = Command::new("git");
                cmd.arg("clone").arg("--depth").arg("1");
                if let Some(tag) = &dep.tag {
                    cmd.arg("--branch").arg(tag);
                }
                cmd.arg(url).arg(&target);
                let status = cmd
                    .status()
                    .map_err(|e| format!("failed to invoke git: {e}"))?;
                if !status.success() {
                    return Err(format!("git clone failed for dependency `{}`", dep.name));
                }
            } else if let Some(tag) = &dep.tag {
                let _ = Command::new("git")
                    .arg("-C")
                    .arg(&target)
                    .args(["fetch", "--depth", "1", "origin", tag])
                    .status();
                let _ = Command::new("git")
                    .arg("-C")
                    .arg(&target)
                    .args(["checkout", "FETCH_HEAD"])
                    .status();
            }
            target
        } else {
            continue;
        };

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
        let nested_toml = dep_dir.join("zev.toml");
        if nested_toml.is_file() {
            let text = fs::read_to_string(&nested_toml)
                .map_err(|e| format!("failed to read `{}`: {e}", nested_toml.display()))?;
            let nested = parse_manifest(&text)?;
            resolve_deps_rec(&dep_dir, &nested, out)?;
        }
    }
    Ok(())
}
