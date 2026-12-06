#![allow(dead_code)]

mod c_emit;

use std::fs;
use std::path::Path;
use std::process::Command;

use zev_syntax::ast::Program;

pub use c_emit::emit_c;

pub fn compile_to_native(
    program: &Program,
    output_bin: &Path,
    emit_c_only: bool,
) -> Result<(), String> {
    let c_source = emit_c(program)?;
    if emit_c_only {
        fs::write(output_bin, &c_source)
            .map_err(|e| format!("failed to write C output `{}`: {e}", output_bin.display()))?;
        return Ok(());
    }

    let tmp_c = std::env::temp_dir().join(format!(
        "zev_stage1_{}_{}.c",
        std::process::id(),
        output_bin
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("out")
    ));
    fs::write(&tmp_c, &c_source)
        .map_err(|e| format!("failed to write temp C file `{}`: {e}", tmp_c.display()))?;

    let cc = if Command::new("clang").arg("--version").output().is_ok() {
        "clang"
    } else {
        "cc"
    };

    let status = Command::new(cc)
        .arg("-std=c11")
        .arg("-O2")
        .arg("-pthread")
        .arg("-Wno-parentheses-equality")
        .arg("-Wno-unused-value")
        .arg(&tmp_c)
        .arg("-o")
        .arg(output_bin)
        .status()
        .map_err(|e| format!("failed to invoke `{cc}`: {e}"))?;

    let _ = fs::remove_file(&tmp_c);

    if !status.success() {
        return Err(format!("`{cc}` exited with status {status}"));
    }
    Ok(())
}
