use std::fs;
use std::process::Command;

use zev::{CompileOptions, ObjectOptions, Target, compile_source_with_mode};

const EM_X86_64: u16 = 0x3E;
const EM_AARCH64: u16 = 0xB7;

fn read_u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn read_u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn read_u64_le(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ])
}

fn parse_elf64_sym_names(obj: &[u8]) -> (Vec<String>, u64) {
    assert_eq!(&obj[0..4], b"\x7FELF");
    assert_eq!(read_u16_le(obj, 16), 1, "expected ET_REL");
    let shoff = read_u64_le(obj, 40) as usize;
    let shentsize = read_u16_le(obj, 58) as usize;
    let shnum = read_u16_le(obj, 60) as usize;
    let shstrndx = read_u16_le(obj, 62) as usize;

    let shstr_off = read_u64_le(obj, shoff + shstrndx * shentsize + 24) as usize;
    let mut bss_size = 0u64;
    let mut symtab = (0usize, 0usize);
    let mut strtab_off = 0usize;
    for i in 0..shnum {
        let base = shoff + i * shentsize;
        let name_off = read_u32_le(obj, base) as usize;
        let end = obj[shstr_off + name_off..]
            .iter()
            .position(|&c| c == 0)
            .unwrap();
        let name =
            std::str::from_utf8(&obj[shstr_off + name_off..shstr_off + name_off + end]).unwrap();
        let sh_type = read_u32_le(obj, base + 4);
        let sh_offset = read_u64_le(obj, base + 24) as usize;
        let sh_size = read_u64_le(obj, base + 32);
        if name == ".bss" {
            bss_size = sh_size;
        }
        if sh_type == 2 {
            symtab = (sh_offset, sh_size as usize);
        }
        if name == ".strtab" {
            strtab_off = sh_offset;
        }
    }
    let mut names = Vec::new();
    let (off, size) = symtab;
    for pos in (off..off + size).step_by(24) {
        let st_name = read_u32_le(obj, pos) as usize;
        if st_name == 0 {
            continue;
        }
        let end = obj[strtab_off + st_name..]
            .iter()
            .position(|&c| c == 0)
            .unwrap();
        let sym = std::str::from_utf8(&obj[strtab_off + st_name..strtab_off + st_name + end])
            .unwrap()
            .to_string();
        names.push(sym);
    }
    (names, bss_size)
}

#[test]
fn freestanding_obj_no_main_no_syscalls_and_aarch64() {
    let src = r#"
@export("kmain")
fn kmain(n: i64) -> i64 {
    region r {
        var v = Vec[i64].with_cap(r, 4)
        var i: i64 = 0
        while i < n {
            v.push(i)
            i = i + 1
        }
        return v.len()
    }
}
"#;
    let mode = ObjectOptions {
        emit_obj: true,
        freestanding: true,
        wasm_max_pages: None,
    };

    for (target, expected_machine) in [
        (Target::LinuxX86_64, EM_X86_64),
        (Target::LinuxAarch64, EM_AARCH64),
    ] {
        let opts = CompileOptions {
            check_overflow: false,
            optimize: true,
            target,
        };
        let bin = compile_source_with_mode(src, opts, mode).expect("freestanding compile");
        assert!(bin.is_object);
        assert_eq!(read_u16_le(&bin.bytes, 18), expected_machine);
        let (syms, bss_size) = parse_elf64_sym_names(&bin.bytes);
        assert!(syms.contains(&"kmain".to_string()), "syms={:?}", syms);
        assert!(
            !syms.contains(&"main".to_string()),
            "unexpected main in {:?}",
            syms
        );
        assert!(
            syms.contains(&"__zev_alloc_pages".to_string()),
            "missing __zev_alloc_pages in {:?}",
            syms
        );
        assert!(
            syms.contains(&"__zev_free_pages".to_string()),
            "missing __zev_free_pages in {:?}",
            syms
        );
        assert_eq!(bss_size, 0, "expected empty .bss in freestanding object");
        if target == Target::LinuxX86_64 {
            assert!(
                !bin.code.windows(2).any(|w| w == [0x0F, 0x05]),
                "freestanding x86_64 code must not contain syscall instruction"
            );
        } else {
            assert!(
                !bin.code
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|&c| u32::from_le_bytes(c) == 0xD400_0001),
                "freestanding aarch64 code must not contain svc #0 instruction"
            );
        }
    }
}

#[test]
fn freestanding_rejects_os_syscalls() {
    let mode = ObjectOptions {
        emit_obj: true,
        freestanding: true,
        wasm_max_pages: None,
    };
    let opts = CompileOptions::default();
    for bad in [
        "@export(\"k\") fn k() -> i64 { println(\"hi\") return 0 }",
        "@export(\"k\") fn k() -> i64 { return argc() }",
        "@export(\"k\") fn k() -> i64 { let _ = sys_time_ns() return 0 }",
    ] {
        let err = compile_source_with_mode(bad, opts, mode)
            .err()
            .expect("expected freestanding rejection");
        assert!(err.iter().any(|d| d.code == "Z3003"), "got {:?}", err);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn freestanding_region_hooks_link_and_balance_alloc_free() {
    let src = r#"
@export("kmain")
fn kmain(n: i64) -> i64 {
    region r {
        var v = Vec[i64].with_cap(r, 8)
        var i: i64 = 0
        while i < n {
            v.push(i)
            i = i + 1
        }
        var sum: i64 = 0
        var j: i64 = 0
        while j < n {
            sum = sum + v[j]
            j = j + 1
        }
        return sum
    }
}
"#;
    let c_harness = r#"
#include <stdint.h>
#include <stdlib.h>
#include <stdio.h>

extern int64_t kmain(int64_t n);

static int64_t alloc_calls = 0;
static int64_t free_calls = 0;
static int64_t alloc_bytes = 0;
static int64_t free_bytes = 0;
static size_t first_alloc_size = 0;

void *__zev_alloc_pages(size_t size) {
    if (alloc_calls == 0) first_alloc_size = size;
    alloc_calls++;
    alloc_bytes += (int64_t)size;
    return calloc(1, size);
}

void __zev_free_pages(void *ptr, size_t size) {
    free_calls++;
    free_bytes += (int64_t)size;
    free(ptr);
}

int main(void) {
    int64_t got = kmain(20000);
    int64_t expected = (20000LL * 19999LL) / 2;
    if (got != expected) {
        fprintf(stderr, "sum mismatch: got %lld expected %lld\n", (long long)got, (long long)expected);
        return 1;
    }
    if (first_alloc_size != 65536) {
        fprintf(stderr, "expected 65536 initial region chunk, got %zu\n", first_alloc_size);
        return 2;
    }
    if (alloc_calls < 2) {
        fprintf(stderr, "expected region grow (>=2 allocs), got %lld\n", (long long)alloc_calls);
        return 3;
    }
    if (alloc_calls != free_calls || alloc_bytes != free_bytes) {
        fprintf(stderr, "unbalanced alloc/free: alloc=%lld(%lld) free=%lld(%lld)\n",
                (long long)alloc_calls, (long long)alloc_bytes,
                (long long)free_calls, (long long)free_bytes);
        return 4;
    }
    return 0;
}
"#;
    let mode = ObjectOptions {
        emit_obj: true,
        freestanding: true,
        wasm_max_pages: None,
    };
    let opts = CompileOptions {
        check_overflow: false,
        optimize: true,
        target: Target::LinuxX86_64,
    };
    let bin = compile_source_with_mode(src, opts, mode).expect("compile freestanding");
    let pid = std::process::id();
    let obj_path = std::env::temp_dir().join(format!("zev_fs_{}.o", pid));
    let c_path = std::env::temp_dir().join(format!("zev_fs_{}.c", pid));
    let exe_path = std::env::temp_dir().join(format!("zev_fs_{}.out", pid));
    fs::write(&obj_path, &bin.bytes).unwrap();
    fs::write(&c_path, c_harness).unwrap();
    let cc = Command::new("cc")
        .args([
            "-no-pie",
            c_path.to_str().unwrap(),
            obj_path.to_str().unwrap(),
            "-o",
            exe_path.to_str().unwrap(),
        ])
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc failed: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run = Command::new(&exe_path).output().expect("run harness");
    let _ = fs::remove_file(&obj_path);
    let _ = fs::remove_file(&c_path);
    let _ = fs::remove_file(&exe_path);
    assert!(
        run.status.success(),
        "harness failed ({:?}): {}",
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );
}
