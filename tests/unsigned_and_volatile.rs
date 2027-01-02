use std::fs;

use zev::{CompileOptions, Target, check_source_with, compile_source};

#[test]
fn ir_emits_unsigned_ops_and_preserves_volatile() {
    let src = r#"
fn ucmp_div(a: u64, b: u64) -> u64 {
    if a < b {
        return a / b
    }
    return a % b
}

fn mmio_poll(addr: i64) -> i64 {
    unsafe {
        let _unused = volatile_read_u8(addr)
        volatile_write_u8(addr, 65)
        let _unused32 = volatile_read_u32(addr)
        volatile_write_u32(addr, 1234)
        let _unused64 = volatile_read_u64(addr)
        volatile_write_u64(addr, 98765)
    }
    return 0
}

fn main() -> i64 {
    return (ucmp_div(10 as u64, 3 as u64) as i64) + mmio_poll(0)
}
"#;
    let opts = CompileOptions {
        check_overflow: false,
        optimize: true,
        target: Target::LinuxX86_64,
    };
    let ir_text = format!(
        "{}",
        check_source_with(src, opts).expect("check_source_with")
    );
    assert!(
        ir_text.contains("UCmp"),
        "expected UCmp in IR:\n{}",
        ir_text
    );
    assert!(
        ir_text.contains("UDiv"),
        "expected UDiv in IR:\n{}",
        ir_text
    );
    assert!(
        ir_text.contains("URem"),
        "expected URem in IR:\n{}",
        ir_text
    );
    assert!(
        ir_text.contains("VolatileLoad"),
        "expected VolatileLoad in IR:\n{}",
        ir_text
    );
    assert!(
        ir_text.contains("VolatileStore"),
        "expected VolatileStore in IR:\n{}",
        ir_text
    );

    // Ensure optimizer does not drop unused volatile loads or fold them away.
    let bin = compile_source(src, opts).expect("compile_source optimize=true");
    let opt_ir = format!("{}", bin.ir);
    assert_eq!(
        opt_ir.matches("VolatileLoad").count(),
        3,
        "optimizer dropped a VolatileLoad:\n{}",
        opt_ir
    );
    assert_eq!(
        opt_ir.matches("VolatileStore").count(),
        3,
        "optimizer dropped a VolatileStore:\n{}",
        opt_ir
    );
}

#[test]
fn aarch64_compiles_unsigned_ops_and_volatile() {
    let src = r#"
fn calc(a: u64, b: u64) -> i64 {
    if a > b {
        return ((a / b) + (a % b)) as i64
    }
    return 0
}

fn main() -> i64 {
    let s = "ABCD1234"
    var v: i64 = 0
    unsafe {
        let p = str_raw_ptr(s)
        volatile_write_u8(p, 90)
        v = volatile_read_u8(p) + volatile_read_u32(p) + volatile_read_u64(p)
        volatile_write_u32(p, 42)
        volatile_write_u64(p, 99)
    }
    return calc(20 as u64, 3 as u64) + v
}
"#;
    for optimize in [false, true] {
        let opts = CompileOptions {
            check_overflow: !optimize,
            optimize,
            target: Target::LinuxAarch64,
        };
        let bin = compile_source(src, opts).expect("aarch64 compile");
        assert!(bin.bytes.starts_with(b"\x7FELF"));
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn x86_64_runs_unsigned_ops_and_volatile_debug_and_release() {
    let src = fs::read_to_string("tests_zev/unsigned_ops.zev").expect("read unsigned_ops.zev");
    let runner = format!(
        "{}\nfn main() -> i64 {{\n    let r1 = test_u64_high_bit_cmp()\n    if r1 != 0 {{ return r1 }}\n    let r2 = test_u64_high_bit_div_rem()\n    if r2 != 0 {{ return 100 + r2 }}\n    return 0\n}}\n",
        src
    );
    for optimize in [false, true] {
        let opts = CompileOptions {
            check_overflow: !optimize,
            optimize,
            target: Target::LinuxX86_64,
        };
        let bin = compile_source(&runner, opts).expect("compile unsigned_ops");
        let tmp = std::env::temp_dir().join(format!(
            "zev_unsigned_test_{}_{}",
            std::process::id(),
            if optimize { "rel" } else { "dbg" }
        ));
        zev::write_executable(&tmp, &bin.bytes).expect("write executable");
        let status = std::process::Command::new(&tmp).status().expect("run");
        let _ = fs::remove_file(&tmp);
        assert_eq!(
            status.code(),
            Some(0),
            "unsigned_ops failed (optimize={}): {:?}",
            optimize,
            status
        );
    }
}
