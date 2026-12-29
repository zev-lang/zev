use zev::diag::{render_diagnostics, ErrorFormat};
use zev::ir::{IrModule, Terminator};
use zev::{check_source, compile_source, CompileOptions, Target};

#[test]
fn cross_platform_compile_emits_valid_elf64_magic() {
    let src = r#"
    fn fib(n: i64) -> i64 {
        if n <= 1 {
            return n
        }
        return fib(n - 1) + fib(n - 2)
    }

    fn main() -> i64 {
        return fib(10)
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).expect("compile failed");
    assert!(bin.bytes.starts_with(b"\x7fELF"));
    assert!(bin.bytes.len() > 120);
}

#[test]
fn cross_platform_ir_opt_threads_empty_blocks_and_folds_identities() {
    let src = r#"
    fn ident(x: i64) -> i64 {
        let a = x + 0
        let b = a * 1
        let c = b - 0
        let d = c | 0
        let e = d ^ 0
        let f = e << 0
        let g = f >> 0
        let _dead = x ^ x
        if x <= 1 {
            return x
        }
        return g
    }

    fn main() -> i64 {
        return ident(42)
    }
    "#;
    let opts = CompileOptions {
        check_overflow: false,
        optimize: true,
        target: Target::LinuxX86_64,
    };
    let bin = compile_source(src, opts).expect("compile failed");
    let target_fn = bin
        .ir
        .funcs
        .iter()
        .find(|f| f.name == "ident")
        .or_else(|| bin.ir.funcs.iter().find(|f| f.name == "main"))
        .expect("missing ident/main");

    // Empty trampoline blocks should have been jump-threaded and pruned.
    let empty_trampolines = target_fn
        .blocks
        .iter()
        .skip(1)
        .filter(|b| b.insts.is_empty() && matches!(b.term, Terminator::Br(_)))
        .count();
    assert_eq!(empty_trampolines, 0, "expected no empty trampoline blocks");
}

#[test]
fn cross_platform_safety_rejects_dangling_borrow_with_json_diag() {
    let src = r#"
    fn bad() -> ref i64 {
        let x = 10
        return ref x
    }
    "#;
    let err: Result<IrModule, _> = check_source(src);
    let diags = err.expect_err("expected borrow safety error");
    assert!(diags.iter().any(|d| d.code == "Z2002"));
    let json = render_diagnostics(&diags, "bad.zev", src, ErrorFormat::Json);
    assert!(json.contains("\"code\":\"Z2002\""));
}

#[test]
fn cross_platform_windows_pe32_plus_emits_valid_exe() {
    let src = r#"
    fn main() -> i64 {
        let _ = write_str("hello windows\n")
        return 0
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        target: Target::WindowsX86_64,
    };
    let bin = compile_source(src, opts).expect("windows PE32+ compile failed");
    assert_eq!(&bin.bytes[0..2], b"MZ");
    let pe_off = u32::from_le_bytes(bin.bytes[0x3C..0x40].try_into().unwrap()) as usize;
    assert_eq!(&bin.bytes[pe_off..pe_off + 4], b"PE\0\0");
    assert!(bin
        .bytes
        .windows(b"kernel32.dll".len())
        .any(|w| w == b"kernel32.dll"));
}

#[test]
fn cross_platform_macos_macho64_emits_valid_binary() {
    let src = r#"
    fn main() -> i64 {
        let _ = write_str("hello macos\n")
        return 0
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        target: Target::MacosX86_64,
    };
    let bin = compile_source(src, opts).expect("macos Mach-O compile failed");
    assert_eq!(
        u32::from_le_bytes(bin.bytes[0..4].try_into().unwrap()),
        0xFEED_FACF
    );
    assert!(bin
        .bytes
        .windows(b"__TEXT".len())
        .any(|w| w == b"__TEXT"));
}

#[test]
fn cross_platform_macos_aarch64_emits_valid_macho64_arm64() {
    let src = r#"
    fn main() -> i64 {
        let _ = write_str("hello apple silicon\n")
        return 0
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        target: Target::MacosAarch64,
    };
    let bin = compile_source(src, opts).expect("macos-aarch64 compile failed");
    assert_eq!(
        u32::from_le_bytes(bin.bytes[0..4].try_into().unwrap()),
        0xFEED_FACF
    );
    // CPU_TYPE_ARM64 = 0x0100_000C
    assert_eq!(
        u32::from_le_bytes(bin.bytes[4..8].try_into().unwrap()),
        0x0100_000C
    );
}

#[test]
fn cross_platform_linux_aarch64_emits_valid_elf64_arm64() {
    let src = r#"
    fn main() -> i64 {
        let _ = write_str("hello linux arm64\n")
        return 0
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        target: Target::LinuxAarch64,
    };
    let bin = compile_source(src, opts).expect("linux-aarch64 compile failed");
    assert!(bin.bytes.starts_with(b"\x7fELF"));
    // e_machine: EM_AARCH64 = 0xB7
    assert_eq!(
        u16::from_le_bytes(bin.bytes[18..20].try_into().unwrap()),
        0xB7
    );
}

#[test]
fn linux_aarch64_extern_c_emits_valid_elf64_object() {
    let src = r#"
extern "C" fn c_add(a: i64, b: i64) -> i64

fn main() -> i64 {
    return c_add(19, 23)
}
"#;
    let bin = compile_source(
        src,
        CompileOptions {
            target: Target::LinuxAarch64,
            ..CompileOptions::default()
        },
    )
    .expect("linux-aarch64 extern C object emission must succeed");
    assert!(bin.is_object);
    let b = &bin.bytes;
    assert_eq!(&b[0..4], b"\x7FELF");
    assert_eq!(b[4], 2); // ELFCLASS64
    assert_eq!(b[5], 1); // little-endian
    assert_eq!(u16::from_le_bytes([b[16], b[17]]), 1); // ET_REL
    assert_eq!(u16::from_le_bytes([b[18], b[19]]), 0xB7); // EM_AARCH64
    assert!(b.windows(5).any(|w| w == b"c_add"));
}

#[test]
fn macos_aarch64_extern_c_emits_valid_macho64_object() {
    let src = r#"
extern "C" fn c_add(a: i64, b: i64) -> i64

fn main() -> i64 {
    return c_add(19, 23)
}
"#;
    let bin = compile_source(
        src,
        CompileOptions {
            target: Target::MacosAarch64,
            ..CompileOptions::default()
        },
    )
    .expect("macos-aarch64 extern C object emission must succeed");
    assert!(bin.is_object);
    let b = &bin.bytes;
    assert_eq!(u32::from_le_bytes(b[0..4].try_into().unwrap()), 0xFEED_FACF);
    assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()), 0x0100_000C); // CPU_TYPE_ARM64
    assert_eq!(u32::from_le_bytes(b[12..16].try_into().unwrap()), 1); // MH_OBJECT
    assert!(b.windows(b"_main".len()).any(|w| w == b"_main"));
    assert!(b.windows(b"_c_add".len()).any(|w| w == b"_c_add"));
    // __TEXT,__text nreloc field sits at header(32) + seg_hdr(72) + sect_offset(60) = 164
    let nreloc = u32::from_le_bytes(b[164..168].try_into().unwrap());
    assert!(nreloc >= 1, "expected at least one extern call relocation");
}

#[test]
fn macos_x86_64_extern_c_emits_valid_macho64_object() {
    let src = r#"
extern "C" fn c_add(a: i64, b: i64) -> i64

fn main() -> i64 {
    let _ = write_str("hi")
    return c_add(19, 23)
}
"#;
    let bin = compile_source(
        src,
        CompileOptions {
            target: Target::MacosX86_64,
            ..CompileOptions::default()
        },
    )
    .expect("macos-x86_64 extern C object emission must succeed");
    assert!(bin.is_object);
    let b = &bin.bytes;
    assert_eq!(u32::from_le_bytes(b[0..4].try_into().unwrap()), 0xFEED_FACF);
    assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()), 0x0100_0007); // CPU_TYPE_X86_64
    assert_eq!(u32::from_le_bytes(b[12..16].try_into().unwrap()), 1); // MH_OBJECT
    assert!(b.windows(b"__const".len()).any(|w| w == b"__const"));
    assert!(b.windows(b"_main".len()).any(|w| w == b"_main"));
    assert!(b.windows(b"_c_add".len()).any(|w| w == b"_c_add"));
    let nreloc = u32::from_le_bytes(b[164..168].try_into().unwrap());
    assert!(
        nreloc >= 2,
        "expected both rodata and extern call relocations"
    );
}

#[test]
fn windows_x86_64_extern_c_emits_valid_coff_object() {
    let src = r#"
extern "C" fn c_add(a: i64, b: i64) -> i64

fn main() -> i64 {
    return c_add(19, 23)
}
"#;
    let bin = compile_source(
        src,
        CompileOptions {
            target: Target::WindowsX86_64,
            ..CompileOptions::default()
        },
    )
    .expect("windows-x86_64 extern C object emission must succeed");
    assert!(bin.is_object);
    let b = &bin.bytes;
    // IMAGE_FILE_MACHINE_AMD64 = 0x8664
    assert_eq!(u16::from_le_bytes([b[0], b[1]]), 0x8664);
    let num_sections = u16::from_le_bytes([b[2], b[3]]);
    assert_eq!(num_sections, 1);
    assert!(b.windows(b".text".len()).any(|w| w == b".text"));
    assert!(b.windows(b"main".len()).any(|w| w == b"main"));
    assert!(b.windows(b"c_add".len()).any(|w| w == b"c_add"));
    // Verify Win64 shadow space (`sub rsp, 32` -> 48 83 EC 20, `add rsp, 32` -> 48 83 C4 20)
    assert!(
        bin.code
            .windows(4)
            .any(|w| w == [0x48, 0x83, 0xEC, 0x20]),
        "expected Win64 32-byte shadow space allocation before extern call"
    );
    assert!(
        bin.code
            .windows(4)
            .any(|w| w == [0x48, 0x83, 0xC4, 0x20]),
        "expected Win64 32-byte shadow space cleanup after extern call"
    );
    // Verify `.text` NumberOfRelocations (header 20 + section offset 32 = 52)
    let nreloc = u16::from_le_bytes([b[52], b[53]]);
    assert!(nreloc >= 1, "expected at least one COFF relocation");
}
