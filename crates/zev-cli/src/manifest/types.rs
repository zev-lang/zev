use std::path::PathBuf;


#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OptLevel {
    #[default]
    Debug,
    Safe,
    Speed,
    Size,
}

impl OptLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Safe => "safe",
            Self::Speed => "speed",
            Self::Size => "size",
        }
    }

    pub(super) fn from_ident(s: &str) -> Option<Self> {
        match s {
            "debug" => Some(Self::Debug),
            "safe" => Some(Self::Safe),
            "speed" => Some(Self::Speed),
            "size" => Some(Self::Size),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibKind {
    Zev,
    #[default]
    Static,
    Dynamic,
}

impl LibKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Zev => "zev",
            Self::Static => "static",
            Self::Dynamic => "dynamic",
        }
    }

    pub(super) fn from_ident(s: &str) -> Option<Self> {
        match s {
            "zev" => Some(Self::Zev),
            "static" => Some(Self::Static),
            "dynamic" => Some(Self::Dynamic),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TargetPreset {
    #[default]
    Native,
    X86_64V3,
    Arm64Neon,
    X86_64LinuxGnu,
    Aarch64Macos,
    Wasm32,
    Custom(String),
}

impl TargetPreset {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Native => "native",
            Self::X86_64V3 => "x86_64_v3",
            Self::Arm64Neon => "arm64_neon",
            Self::X86_64LinuxGnu => "x86_64_linux_gnu",
            Self::Aarch64Macos => "aarch64_macos",
            Self::Wasm32 => "wasm32",
            Self::Custom(s) => s.as_str(),
        }
    }

    pub fn llvm_triple(&self) -> Option<&str> {
        match self {
            Self::Native | Self::X86_64V3 | Self::Arm64Neon => None,
            Self::X86_64LinuxGnu => Some("x86_64-unknown-linux-gnu"),
            Self::Aarch64Macos => Some("aarch64-apple-darwin"),
            Self::Wasm32 => Some("wasm32-unknown-unknown"),
            Self::Custom(s) => Some(s.as_str()),
        }
    }

    pub(super) fn from_ident(s: &str) -> Option<Self> {
        match s {
            "native" => Some(Self::Native),
            "x86_64_v3" => Some(Self::X86_64V3),
            "arm64_neon" => Some(Self::Arm64Neon),
            "x86_64_linux_gnu" => Some(Self::X86_64LinuxGnu),
            "aarch64_macos" => Some(Self::Aarch64Macos),
            "wasm32" => Some(Self::Wasm32),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GpuTarget {
    #[default]
    Auto,
    Vulkan,
    CpuFallback,
    None,
}

impl GpuTarget {
    pub(super) fn from_ident(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "vulkan" => Some(Self::Vulkan),
            "cpu_fallback" => Some(Self::CpuFallback),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NpuTarget {
    #[default]
    Auto,
    CpuFallback,
    None,
}

impl NpuTarget {
    pub(super) fn from_ident(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "cpu_fallback" => Some(Self::CpuFallback),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageMeta {
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub license: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceConfig {
    pub members: Vec<String>,
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TargetsConfig {
    pub default: TargetPreset,
    pub supported: Vec<TargetPreset>,
    pub gpu: GpuTarget,
    pub npu: NpuTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    Bin,
    Lib,
    Test,
    Example,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    pub kind: ArtifactKind,
    pub name: String,
    pub entry: Option<String>,
    pub dir: Option<String>,
    pub opt: OptLevel,
    pub lib_kind: LibKind,
    pub target: Option<TargetPreset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencySource {
    Path(String),
    Git {
        url: String,
        tag: Option<String>,
        rev: Option<String>,
        branch: Option<String>,
    },
    System {
        lib: String,
        header: Option<String>,
    },
    Workspace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    pub name: String,
    pub source: DependencySource,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ZevManifest {
    pub module: Option<String>,
    pub package: Option<PackageMeta>,
    pub workspace: Option<WorkspaceConfig>,
    pub targets: TargetsConfig,
    pub artifacts: Vec<Artifact>,
    pub deps: Vec<Dependency>,
    /// Populated when this manifest belongs to a workspace member.
    pub workspace_root: Option<PathBuf>,
}

impl ZevManifest {
    pub fn effective_name(&self) -> &str {
        self.package
            .as_ref()
            .map(|p| p.name.as_str())
            .or(self.module.as_deref())
            .unwrap_or("app")
    }

    pub fn is_virtual_workspace(&self) -> bool {
        self.workspace.is_some() && self.package.is_none() && self.artifacts.is_empty()
    }

    pub fn primary_artifact(&self, selected_bin: Option<&str>) -> Option<Artifact> {
        if let Some(name) = selected_bin {
            if let Some(a) = self.artifacts.iter().find(|a| a.name == name) {
                return Some(a.clone());
            }
        }
        if let Some(a) = self
            .artifacts
            .iter()
            .find(|a| matches!(a.kind, ArtifactKind::Bin | ArtifactKind::Lib))
        {
            return Some(a.clone());
        }
        if self.package.is_some() {
            return Some(Artifact {
                kind: ArtifactKind::Bin,
                name: self.effective_name().to_string(),
                entry: Some("src/main.zev".to_string()),
                dir: None,
                opt: OptLevel::Debug,
                lib_kind: LibKind::Static,
                target: None,
            });
        }
        None
    }

    pub fn effective_entry(&self, selected_bin: Option<&str>) -> String {
        self.primary_artifact(selected_bin)
            .and_then(|a| a.entry)
            .unwrap_or_else(|| "src/main.zev".to_string())
    }

    pub fn effective_is_lib(&self, selected_bin: Option<&str>) -> bool {
        self.primary_artifact(selected_bin)
            .is_some_and(|a| a.kind == ArtifactKind::Lib)
    }

    pub fn effective_opt(&self, selected_bin: Option<&str>) -> OptLevel {
        self.primary_artifact(selected_bin)
            .map(|a| a.opt)
            .unwrap_or(OptLevel::Debug)
    }

    pub fn system_libs(&self) -> Vec<String> {
        self.deps
            .iter()
            .filter_map(|d| match &d.source {
                DependencySource::System { lib, .. } => Some(lib.clone()),
                _ => None,
            })
            .collect()
    }
}
