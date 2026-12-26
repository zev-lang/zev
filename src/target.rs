use std::fmt;

/// Supported compilation target triples for Zev.
///
/// Today `LinuxX86_64` has a complete zero-dependency native ELF64 backend.
/// Other targets are recognized by the frontend/IR pipeline and return a clear
/// `Z3002` diagnostic until their native object/executable emitters land.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Target {
    #[default]
    LinuxX86_64,
    LinuxAarch64,
    MacosX86_64,
    MacosAarch64,
    WindowsX86_64,
}

impl Target {
    /// Detect the target matching the current host OS and CPU architecture.
    pub fn host() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Some(Self::LinuxX86_64),
            ("linux", "aarch64") => Some(Self::LinuxAarch64),
            ("macos", "x86_64") => Some(Self::MacosX86_64),
            ("macos", "aarch64") => Some(Self::MacosAarch64),
            ("windows", "x86_64") => Some(Self::WindowsX86_64),
            _ => None,
        }
    }

    /// Parse a target name or common triple alias.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "linux-x86_64" | "x86_64-linux" | "x86_64-unknown-linux-gnu"
            | "x86_64-unknown-linux-musl" => Some(Self::LinuxX86_64),
            "linux-aarch64" | "linux-arm64" | "aarch64-linux"
            | "aarch64-unknown-linux-gnu" | "aarch64-unknown-linux-musl" => {
                Some(Self::LinuxAarch64)
            }
            "macos-x86_64" | "x86_64-macos" | "x86_64-apple-darwin" => Some(Self::MacosX86_64),
            "macos-aarch64" | "macos-arm64" | "aarch64-macos" | "aarch64-apple-darwin" => {
                Some(Self::MacosAarch64)
            }
            "windows-x86_64" | "x86_64-windows" | "x86_64-pc-windows-msvc"
            | "x86_64-pc-windows-gnu" => Some(Self::WindowsX86_64),
            _ => None,
        }
    }

    /// Canonical short name used in CLI diagnostics and help output.
    pub fn name(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "linux-x86_64",
            Self::LinuxAarch64 => "linux-aarch64",
            Self::MacosX86_64 => "macos-x86_64",
            Self::MacosAarch64 => "macos-aarch64",
            Self::WindowsX86_64 => "windows-x86_64",
        }
    }

    /// Default executable file suffix for this target.
    pub fn exe_ext(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => ".exe",
            Self::LinuxX86_64
            | Self::LinuxAarch64
            | Self::MacosX86_64
            | Self::MacosAarch64 => "",
        }
    }

    /// True if native zero-dependency executable emission is currently implemented.
    pub fn supports_native_codegen(self) -> bool {
        matches!(
            self,
            Self::LinuxX86_64
                | Self::LinuxAarch64
                | Self::MacosX86_64
                | Self::MacosAarch64
                | Self::WindowsX86_64
        )
    }

    /// True if executables produced for this target can run directly on this host.
    pub fn can_run_on_host(self) -> bool {
        Self::host() == Some(self)
    }

    /// All recognized targets for help/error messages.
    pub fn all() -> &'static [Self] {
        &[
            Self::LinuxX86_64,
            Self::LinuxAarch64,
            Self::MacosX86_64,
            Self::MacosAarch64,
            Self::WindowsX86_64,
        ]
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_target_aliases() {
        assert_eq!(Target::parse("linux-x86_64"), Some(Target::LinuxX86_64));
        assert_eq!(
            Target::parse("x86_64-unknown-linux-gnu"),
            Some(Target::LinuxX86_64)
        );
        assert_eq!(
            Target::parse("x86_64-apple-darwin"),
            Some(Target::MacosX86_64)
        );
        assert_eq!(
            Target::parse("aarch64-apple-darwin"),
            Some(Target::MacosAarch64)
        );
        assert_eq!(
            Target::parse("x86_64-pc-windows-msvc"),
            Some(Target::WindowsX86_64)
        );
        assert_eq!(Target::parse("wasm32-unknown"), None);
    }

    #[test]
    fn target_metadata() {
        assert_eq!(Target::LinuxX86_64.exe_ext(), "");
        assert_eq!(Target::WindowsX86_64.exe_ext(), ".exe");
        assert!(Target::LinuxX86_64.supports_native_codegen());
        assert!(Target::LinuxAarch64.supports_native_codegen());
        assert!(Target::MacosX86_64.supports_native_codegen());
        assert!(Target::MacosAarch64.supports_native_codegen());
        assert!(Target::WindowsX86_64.supports_native_codegen());
    }
}
