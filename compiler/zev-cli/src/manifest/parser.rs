use super::types::*;

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokKind {
    Ident(String),
    Str(String),
    Bool(bool),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Colon,
    Comma,
    Dot,
    Eof,
}

#[derive(Debug, Clone)]
struct Tok {
    kind: TokKind,
    line: usize,
    col: usize,
}

struct Lexer<'a> {
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    col: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
            col: 1,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<u8> {
        self.bytes.get(self.pos + 1).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(b)
    }

    fn tokenize(&mut self) -> Result<Vec<Tok>, String> {
        let mut out = Vec::new();
        while let Some(b) = self.peek() {
            if b.is_ascii_whitespace() {
                self.bump();
                continue;
            }
            if b == b'/' && self.peek_next() == Some(b'/') {
                while let Some(c) = self.bump() {
                    if c == b'\n' {
                        break;
                    }
                }
                continue;
            }
            if b == b'/' && self.peek_next() == Some(b'*') {
                let sl = self.line;
                let sc = self.col;
                self.bump();
                self.bump();
                let mut closed = false;
                while let Some(c) = self.bump() {
                    if c == b'*' && self.peek() == Some(b'/') {
                        self.bump();
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return Err(format!("zev.mod:{sl}:{sc}: unterminated block comment"));
                }
                continue;
            }

            let line = self.line;
            let col = self.col;
            match b {
                b'{' => {
                    self.bump();
                    out.push(Tok { kind: TokKind::LBrace, line, col });
                }
                b'}' => {
                    self.bump();
                    out.push(Tok { kind: TokKind::RBrace, line, col });
                }
                b'[' => {
                    self.bump();
                    out.push(Tok { kind: TokKind::LBracket, line, col });
                }
                b']' => {
                    self.bump();
                    out.push(Tok { kind: TokKind::RBracket, line, col });
                }
                b':' => {
                    self.bump();
                    out.push(Tok { kind: TokKind::Colon, line, col });
                }
                b',' => {
                    self.bump();
                    out.push(Tok { kind: TokKind::Comma, line, col });
                }
                b'.' => {
                    self.bump();
                    out.push(Tok { kind: TokKind::Dot, line, col });
                }
                b'"' => {
                    let s = self.lex_string(line, col)?;
                    out.push(Tok { kind: TokKind::Str(s), line, col });
                }
                c if c.is_ascii_alphabetic() || c == b'_' => {
                    let mut ident = String::new();
                    while let Some(ch) = self.peek() {
                        if ch.is_ascii_alphanumeric() || ch == b'_' || ch == b'-' {
                            ident.push(ch as char);
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let kind = match ident.as_str() {
                        "true" => TokKind::Bool(true),
                        "false" => TokKind::Bool(false),
                        _ => TokKind::Ident(ident),
                    };
                    out.push(Tok { kind, line, col });
                }
                other => {
                    return Err(format!(
                        "zev.mod:{line}:{col}: unexpected character `{}`",
                        other as char
                    ));
                }
            }
        }
        out.push(Tok {
            kind: TokKind::Eof,
            line: self.line,
            col: self.col,
        });
        Ok(out)
    }

    fn lex_string(&mut self, start_line: usize, start_col: usize) -> Result<String, String> {
        self.bump(); // opening quote
        let mut out = String::new();
        while let Some(b) = self.bump() {
            match b {
                b'"' => return Ok(out),
                b'\\' => match self.bump() {
                    Some(b'n') => out.push('\n'),
                    Some(b'r') => out.push('\r'),
                    Some(b't') => out.push('\t'),
                    Some(b'\\') => out.push('\\'),
                    Some(b'"') => out.push('"'),
                    Some(c) => out.push(c as char),
                    None => break,
                },
                b'\n' => {
                    return Err(format!(
                        "zev.mod:{start_line}:{start_col}: unterminated string literal"
                    ));
                }
                c => out.push(c as char),
            }
        }
        Err(format!(
            "zev.mod:{start_line}:{start_col}: unterminated string literal"
        ))
    }
}

struct Parser {
    toks: Vec<Tok>,
    idx: usize,
}

impl Parser {
    fn new(toks: Vec<Tok>) -> Self {
        Self { toks, idx: 0 }
    }

    fn cur(&self) -> &Tok {
        self.toks.get(self.idx).unwrap_or_else(|| self.toks.last().unwrap())
    }

    fn bump(&mut self) -> Tok {
        let t = self.cur().clone();
        if self.idx + 1 < self.toks.len() {
            self.idx += 1;
        }
        t
    }

    fn err<T>(&self, msg: impl std::fmt::Display) -> Result<T, String> {
        let t = self.cur();
        Err(format!("zev.mod:{}:{}: {msg}", t.line, t.col))
    }

    fn expect(&mut self, kind: &TokKind, desc: &str) -> Result<Tok, String> {
        if &self.cur().kind == kind {
            Ok(self.bump())
        } else {
            self.err(format!("expected {desc}"))
        }
    }

    fn eat_comma(&mut self) {
        if self.cur().kind == TokKind::Comma {
            self.bump();
        }
    }

    fn expect_str(&mut self) -> Result<String, String> {
        match self.bump() {
            Tok { kind: TokKind::Str(s), .. } => Ok(s),
            t => Err(format!("zev.mod:{}:{}: expected string literal", t.line, t.col)),
        }
    }

    fn expect_bool(&mut self) -> Result<bool, String> {
        match self.bump() {
            Tok { kind: TokKind::Bool(b), .. } => Ok(b),
            t => Err(format!(
                "zev.mod:{}:{}: expected `true` or `false`",
                t.line, t.col
            )),
        }
    }

    fn expect_ident(&mut self, what: &str) -> Result<(String, usize, usize), String> {
        match self.bump() {
            Tok { kind: TokKind::Ident(s), line, col } => Ok((s, line, col)),
            t => Err(format!("zev.mod:{}:{}: expected {what}", t.line, t.col)),
        }
    }

    fn expect_str_array(&mut self) -> Result<Vec<String>, String> {
        self.expect(&TokKind::LBracket, "`[`")?;
        let mut items = Vec::new();
        while self.cur().kind != TokKind::RBracket {
            items.push(self.expect_str()?);
            if self.cur().kind == TokKind::Comma {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(&TokKind::RBracket, "`]`")?;
        Ok(items)
    }

    fn expect_target(&mut self) -> Result<TargetPreset, String> {
        match self.cur().kind.clone() {
            TokKind::Ident(s) => {
                let t = self.bump();
                TargetPreset::from_ident(&s).ok_or_else(|| {
                    format!(
                        "zev.mod:{}:{}: unknown target `{s}` (expected: native, x86_64_v3, arm64_neon, x86_64_linux_gnu, aarch64_macos, wasm32, or triple string)",
                        t.line, t.col
                    )
                })
            }
            TokKind::Str(s) => {
                self.bump();
                Ok(TargetPreset::Custom(s))
            }
            _ => self.err("expected target preset identifier or triple string"),
        }
    }

    fn parse_manifest(&mut self) -> Result<ZevManifest, String> {
        let mut m = ZevManifest::default();
        while self.cur().kind != TokKind::Eof {
            let (kw, line, col) = self.expect_ident("top-level section (`module`, `package`, `workspace`, `targets`, `artifacts`, `dependencies`)")?;
            match kw.as_str() {
                "module" => {
                    if m.module.is_some() {
                        return Err(format!("zev.mod:{line}:{col}: duplicate `module` declaration"));
                    }
                    let (first, _, _) = self.expect_ident("module path")?;
                    let mut path = first;
                    while self.cur().kind == TokKind::Dot {
                        self.bump();
                        let (seg, _, _) = self.expect_ident("module segment")?;
                        path.push('.');
                        path.push_str(&seg);
                    }
                    m.module = Some(path);
                }
                "package" => {
                    if m.package.is_some() {
                        return Err(format!("zev.mod:{line}:{col}: duplicate `package` block"));
                    }
                    m.package = Some(self.parse_package(line, col)?);
                }
                "workspace" => {
                    if m.workspace.is_some() {
                        return Err(format!("zev.mod:{line}:{col}: duplicate `workspace` block"));
                    }
                    m.workspace = Some(self.parse_workspace()?);
                }
                "targets" => {
                    m.targets = self.parse_targets()?;
                }
                "artifacts" => {
                    m.artifacts.extend(self.parse_artifacts()?);
                }
                "dependencies" => {
                    m.deps.extend(self.parse_dependencies()?);
                }
                other => {
                    return Err(format!(
                        "zev.mod:{line}:{col}: unknown top-level section `{other}` (expected: module, package, workspace, targets, artifacts, dependencies)"
                    ));
                }
            }
        }
        Ok(m)
    }

    fn parse_package(&mut self, block_line: usize, block_col: usize) -> Result<PackageMeta, String> {
        self.expect(&TokKind::LBrace, "`{`")?;
        let mut name: Option<String> = None;
        let mut version: Option<String> = None;
        let mut description: Option<String> = None;
        let mut license: Option<String> = None;
        while self.cur().kind != TokKind::RBrace {
            let (key, line, col) = self.expect_ident("package field")?;
            self.expect(&TokKind::Colon, "`:`")?;
            match key.as_str() {
                "name" => name = Some(self.expect_str()?),
                "version" => version = Some(self.expect_str()?),
                "description" => description = Some(self.expect_str()?),
                "license" => license = Some(self.expect_str()?),
                other => {
                    return Err(format!(
                        "zev.mod:{line}:{col}: unknown `package` field `{other}` (expected: name, version, description, license)"
                    ));
                }
            }
            self.eat_comma();
        }
        self.expect(&TokKind::RBrace, "`}`")?;
        let name = name.ok_or_else(|| {
            format!("zev.mod:{block_line}:{block_col}: `package` is missing required field `name`")
        })?;
        let version = version.ok_or_else(|| {
            format!("zev.mod:{block_line}:{block_col}: `package` is missing required field `version`")
        })?;
        Ok(PackageMeta {
            name,
            version,
            description,
            license,
        })
    }

    fn parse_workspace(&mut self) -> Result<WorkspaceConfig, String> {
        self.expect(&TokKind::LBrace, "`{`")?;
        let mut ws = WorkspaceConfig::default();
        while self.cur().kind != TokKind::RBrace {
            let (key, line, col) = self.expect_ident("workspace field")?;
            self.expect(&TokKind::Colon, "`:`")?;
            match key.as_str() {
                "members" => ws.members = self.expect_str_array()?,
                "exclude" => ws.exclude = self.expect_str_array()?,
                other => {
                    return Err(format!(
                        "zev.mod:{line}:{col}: unknown `workspace` field `{other}` (expected: members, exclude)"
                    ));
                }
            }
            self.eat_comma();
        }
        self.expect(&TokKind::RBrace, "`}`")?;
        Ok(ws)
    }

    fn parse_targets(&mut self) -> Result<TargetsConfig, String> {
        self.expect(&TokKind::LBrace, "`{`")?;
        let mut cfg = TargetsConfig::default();
        while self.cur().kind != TokKind::RBrace {
            let (key, line, col) = self.expect_ident("targets field")?;
            self.expect(&TokKind::Colon, "`:`")?;
            match key.as_str() {
                "default" => cfg.default = self.expect_target()?,
                "supported" => {
                    self.expect(&TokKind::LBracket, "`[`")?;
                    let mut list = Vec::new();
                    while self.cur().kind != TokKind::RBracket {
                        list.push(self.expect_target()?);
                        if self.cur().kind == TokKind::Comma {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    self.expect(&TokKind::RBracket, "`]`")?;
                    cfg.supported = list;
                }
                "gpu" => {
                    let (v, vl, vc) = self.expect_ident("gpu target")?;
                    cfg.gpu = GpuTarget::from_ident(&v).ok_or_else(|| {
                        format!("zev.mod:{vl}:{vc}: unknown gpu target `{v}` (expected: auto, vulkan, cpu_fallback, none)")
                    })?;
                }
                other => {
                    return Err(format!(
                        "zev.mod:{line}:{col}: unknown `targets` field `{other}` (expected: default, supported, gpu)"
                    ));
                }
            }
            self.eat_comma();
        }
        self.expect(&TokKind::RBrace, "`}`")?;
        Ok(cfg)
    }

    fn parse_artifacts(&mut self) -> Result<Vec<Artifact>, String> {
        self.expect(&TokKind::LBrace, "`{`")?;
        let mut out = Vec::new();
        while self.cur().kind != TokKind::RBrace {
            let (kind_kw, kl, kc) = self.expect_ident("artifact kind (`bin`, `lib`, `test`, `example`)")?;
            let kind = match kind_kw.as_str() {
                "bin" => ArtifactKind::Bin,
                "lib" => ArtifactKind::Lib,
                "test" => ArtifactKind::Test,
                "example" => ArtifactKind::Example,
                other => {
                    return Err(format!(
                        "zev.mod:{kl}:{kc}: unknown artifact kind `{other}` (expected: bin, lib, test, example)"
                    ));
                }
            };
            let name = self.expect_str()?;
            self.expect(&TokKind::LBrace, "`{`")?;
            let mut entry: Option<String> = None;
            let mut dir: Option<String> = None;
            let mut opt = OptLevel::Debug;
            let mut lib_kind = LibKind::Static;
            let mut target: Option<TargetPreset> = None;

            while self.cur().kind != TokKind::RBrace {
                let (key, line, col) = self.expect_ident("artifact field")?;
                self.expect(&TokKind::Colon, "`:`")?;
                match key.as_str() {
                    "entry" => entry = Some(self.expect_str()?),
                    "dir" => dir = Some(self.expect_str()?),
                    "opt" => {
                        let (v, vl, vc) = self.expect_ident("optimization level")?;
                        opt = OptLevel::from_ident(&v).ok_or_else(|| {
                            format!("zev.mod:{vl}:{vc}: unknown opt level `{v}` (expected: debug, safe, speed, size)")
                        })?;
                    }
                    "kind" => {
                        if kind != ArtifactKind::Lib {
                            return Err(format!("zev.mod:{line}:{col}: `kind` is only valid on `lib` artifacts"));
                        }
                        let (v, vl, vc) = self.expect_ident("library kind")?;
                        lib_kind = LibKind::from_ident(&v).ok_or_else(|| {
                            format!("zev.mod:{vl}:{vc}: unknown lib kind `{v}` (expected: zev, static, dynamic)")
                        })?;
                    }
                    "target" => target = Some(self.expect_target()?),
                    other => {
                        return Err(format!(
                            "zev.mod:{line}:{col}: unknown artifact field `{other}` (expected: entry, dir, opt, kind, target)"
                        ));
                    }
                }
                self.eat_comma();
            }
            self.expect(&TokKind::RBrace, "`}`")?;
            if kind != ArtifactKind::Test && entry.is_none() {
                return Err(format!(
                    "zev.mod:{kl}:{kc}: artifact `{name}` requires `entry`"
                ));
            }
            if kind == ArtifactKind::Test && entry.is_none() && dir.is_none() {
                return Err(format!(
                    "zev.mod:{kl}:{kc}: test artifact `{name}` requires `entry` or `dir`"
                ));
            }
            out.push(Artifact {
                kind,
                name,
                entry,
                dir,
                opt,
                lib_kind,
                target,
            });
            self.eat_comma();
        }
        self.expect(&TokKind::RBrace, "`}`")?;
        Ok(out)
    }

    fn parse_dependencies(&mut self) -> Result<Vec<Dependency>, String> {
        self.expect(&TokKind::LBrace, "`{`")?;
        let mut out = Vec::new();
        while self.cur().kind != TokKind::RBrace {
            let nl = self.cur().line;
            let nc = self.cur().col;
            let name = match self.cur().kind.clone() {
                TokKind::Str(s) => {
                    self.bump();
                    s
                }
                TokKind::Ident(s) => {
                    self.bump();
                    s
                }
                _ => return self.err("expected dependency name"),
            };
            self.expect(&TokKind::Colon, "`:`")?;

            if let TokKind::Str(path_str) = self.cur().kind.clone() {
                self.bump();
                out.push(Dependency {
                    name,
                    source: DependencySource::Path(path_str),
                });
                self.eat_comma();
                continue;
            }

            self.expect(&TokKind::LBrace, "`{`")?;
            let mut path: Option<String> = None;
            let mut git: Option<String> = None;
            let mut tag: Option<String> = None;
            let mut rev: Option<String> = None;
            let mut branch: Option<String> = None;
            let mut system: Option<String> = None;
            let mut header: Option<String> = None;
            let mut workspace = false;

            while self.cur().kind != TokKind::RBrace {
                let (key, line, col) = self.expect_ident("dependency field")?;
                self.expect(&TokKind::Colon, "`:`")?;
                match key.as_str() {
                    "path" => path = Some(self.expect_str()?),
                    "git" => git = Some(self.expect_str()?),
                    "tag" => tag = Some(self.expect_str()?),
                    "rev" => rev = Some(self.expect_str()?),
                    "branch" => branch = Some(self.expect_str()?),
                    "system" => system = Some(self.expect_str()?),
                    "header" => header = Some(self.expect_str()?),
                    "workspace" => workspace = self.expect_bool()?,
                    other => {
                        return Err(format!(
                            "zev.mod:{line}:{col}: unknown dependency key `{other}` (expected: path, git, tag, rev, branch, system, header, workspace)"
                        ));
                    }
                }
                self.eat_comma();
            }
            self.expect(&TokKind::RBrace, "`}`")?;

            let source_count = path.is_some() as u8
                + git.is_some() as u8
                + system.is_some() as u8
                + workspace as u8;
            if source_count == 0 {
                return Err(format!(
                    "zev.mod:{nl}:{nc}: dependency `{name}` must specify one of `path`, `git`, `system`, or `workspace: true`"
                ));
            }
            if source_count > 1 {
                return Err(format!(
                    "zev.mod:{nl}:{nc}: dependency `{name}` cannot combine multiple sources (`path`, `git`, `system`, `workspace`)"
                ));
            }

            let source = if let Some(p) = path {
                DependencySource::Path(p)
            } else if let Some(url) = git {
                DependencySource::Git {
                    url,
                    tag,
                    rev,
                    branch,
                }
            } else if let Some(lib) = system {
                DependencySource::System { lib, header }
            } else {
                DependencySource::Workspace
            };

            out.push(Dependency { name, source });
            self.eat_comma();
        }
        self.expect(&TokKind::RBrace, "`}`")?;
        Ok(out)
    }
}

pub fn parse_manifest(src: &str) -> Result<ZevManifest, String> {
    let toks = Lexer::new(src).tokenize()?;
    let manifest = Parser::new(toks).parse_manifest()?;
    validate_manifest_structure(&manifest)?;
    Ok(manifest)
}

fn is_valid_semver(ver: &str) -> bool {
    let core = ver.split('+').next().unwrap_or("");
    let core = core.split('-').next().unwrap_or("");
    let mut parts = core.split('.');
    let (Some(maj), Some(min), Some(pat), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    [maj, min, pat].into_iter().all(|p| {
        !p.is_empty()
            && p.bytes().all(|b| b.is_ascii_digit())
            && (p.len() == 1 || !p.starts_with('0'))
    })
}

fn validate_manifest_structure(m: &ZevManifest) -> Result<(), String> {
    if let Some(pkg) = &m.package {
        if pkg.name.trim().is_empty() {
            return Err("zev.mod: `package.name` must not be empty".to_string());
        }
        if !is_valid_semver(&pkg.version) {
            return Err(format!(
                "zev.mod: invalid semver `package.version` `{}` (expected `MAJOR.MINOR.PATCH`)",
                pkg.version
            ));
        }
    }
    let mut seen_artifacts = std::collections::HashSet::new();
    for art in &m.artifacts {
        if art.name.trim().is_empty() {
            return Err("zev.mod: artifact name must not be empty".to_string());
        }
        if !seen_artifacts.insert((art.kind, art.name.as_str())) {
            return Err(format!(
                "zev.mod: duplicate artifact `{}`",
                art.name
            ));
        }
    }
    Ok(())
}

pub fn format_manifest(m: &ZevManifest) -> String {
    let mut out = String::new();
    if let Some(mod_path) = &m.module {
        out.push_str(&format!("module {mod_path}\n\n"));
    }
    if let Some(pkg) = &m.package {
        out.push_str("package {\n");
        out.push_str(&format!("    name: \"{}\",\n", pkg.name));
        out.push_str(&format!("    version: \"{}\",\n", pkg.version));
        if let Some(desc) = &pkg.description {
            out.push_str(&format!("    description: \"{desc}\",\n"));
        }
        if let Some(lic) = &pkg.license {
            out.push_str(&format!("    license: \"{lic}\",\n"));
        }
        out.push_str("}\n\n");
    }
    if let Some(ws) = &m.workspace {
        out.push_str("workspace {\n");
        let members: Vec<String> = ws.members.iter().map(|s| format!("\"{s}\"")).collect();
        out.push_str(&format!("    members: [{}],\n", members.join(", ")));
        if !ws.exclude.is_empty() {
            let ex: Vec<String> = ws.exclude.iter().map(|s| format!("\"{s}\"")).collect();
            out.push_str(&format!("    exclude: [{}],\n", ex.join(", ")));
        }
        out.push_str("}\n\n");
    }
    if m.targets != TargetsConfig::default() {
        out.push_str("targets {\n");
        out.push_str(&format!("    default: {},\n", m.targets.default.as_str()));
        if !m.targets.supported.is_empty() {
            let sup: Vec<&str> = m.targets.supported.iter().map(|t| t.as_str()).collect();
            out.push_str(&format!("    supported: [{}],\n", sup.join(", ")));
        }
        out.push_str("}\n\n");
    }
    if !m.artifacts.is_empty() {
        out.push_str("artifacts {\n");
        for a in &m.artifacts {
            let kw = match a.kind {
                ArtifactKind::Bin => "bin",
                ArtifactKind::Lib => "lib",
                ArtifactKind::Test => "test",
                ArtifactKind::Example => "example",
            };
            out.push_str(&format!("    {kw} \"{}\" {{\n", a.name));
            if let Some(e) = &a.entry {
                out.push_str(&format!("        entry: \"{e}\",\n"));
            }
            if let Some(d) = &a.dir {
                out.push_str(&format!("        dir: \"{d}\",\n"));
            }
            if a.kind == ArtifactKind::Lib {
                out.push_str(&format!("        kind: {},\n", a.lib_kind.as_str()));
            }
            out.push_str(&format!("        opt: {},\n", a.opt.as_str()));
            out.push_str("    },\n");
        }
        out.push_str("}\n\n");
    }
    if !m.deps.is_empty() {
        out.push_str("dependencies {\n");
        for d in &m.deps {
            match &d.source {
                DependencySource::Path(p) => {
                    out.push_str(&format!("    \"{}\": {{ path: \"{p}\" }},\n", d.name));
                }
                DependencySource::Git { url, tag, rev, branch } => {
                    let mut parts = vec![format!("git: \"{url}\"")];
                    if let Some(t) = tag {
                        parts.push(format!("tag: \"{t}\""));
                    }
                    if let Some(r) = rev {
                        parts.push(format!("rev: \"{r}\""));
                    }
                    if let Some(b) = branch {
                        parts.push(format!("branch: \"{b}\""));
                    }
                    out.push_str(&format!("    \"{}\": {{ {} }},\n", d.name, parts.join(", ")));
                }
                DependencySource::System { lib, header } => {
                    let mut parts = vec![format!("system: \"{lib}\"")];
                    if let Some(h) = header {
                        parts.push(format!("header: \"{h}\""));
                    }
                    out.push_str(&format!("    \"{}\": {{ {} }},\n", d.name, parts.join(", ")));
                }
                DependencySource::Workspace => {
                    out.push_str(&format!("    \"{}\": {{ workspace: true }},\n", d.name));
                }
            }
        }
        out.push_str("}\n");
    }
    out.trim_end().to_string() + "\n"
}

