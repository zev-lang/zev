#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::fs;
use std::process::Command;

use zev::{CompileOptions, Target, compile_source};

fn link_and_run_with_c(name: &str, c_code: &str, zev_code: &str) -> (i32, String) {
    let pid = std::process::id();
    let base = format!("zev_abi_{}_{}", name, pid);
    let c_src = std::env::temp_dir().join(format!("{}.c", base));
    let c_obj = std::env::temp_dir().join(format!("{}_c.o", base));
    let z_obj = std::env::temp_dir().join(format!("{}_z.o", base));
    let out_bin = std::env::temp_dir().join(format!("{}.bin", base));

    fs::write(&c_src, c_code).expect("write C source");
    let cc_c = Command::new("cc")
        .args(["-c", "-O2"])
        .arg(&c_src)
        .arg("-o")
        .arg(&c_obj)
        .status()
        .expect("cc must be available");
    assert!(cc_c.success(), "[{}] compiling C object failed", name);

    let bin = compile_source(zev_code, CompileOptions::default())
        .unwrap_or_else(|d| panic!("[{}] zev compile failed: {:?}", name, d));
    assert!(bin.is_object, "[{}] expected relocatable object", name);
    fs::write(&z_obj, &bin.bytes).expect("write zev object");

    let link = Command::new("cc")
        .arg("-no-pie")
        .arg(&z_obj)
        .arg(&c_obj)
        .arg("-o")
        .arg(&out_bin)
        .status()
        .expect("cc linker must succeed");
    assert!(link.success(), "[{}] linking failed", name);

    let output = Command::new(&out_bin).output().expect("run linked binary");
    let _ = fs::remove_file(&c_src);
    let _ = fs::remove_file(&c_obj);
    let _ = fs::remove_file(&z_obj);
    let _ = fs::remove_file(&out_bin);
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

#[test]
fn abi_extern_c_six_reg_args_order_and_alignment() {
    let c_code = r#"
#include <stdint.h>
#include <stdio.h>

long c_six_args(long a, long b, long c, long d, long e, long f) {
    uintptr_t rsp;
    __asm__ volatile("mov %%rsp, %0" : "=r"(rsp));
    /* At leaf function entry under System V AMD64 ABI, rsp % 16 MUST be 8 (after 8-byte return addr). */
    if ((rsp & 0xF) != 8) {
        return -999;
    }
    return a * 1 + b * 2 + c * 3 + d * 4 + e * 5 + f * 6;
}
"#;
    let zev_code = r#"
extern "C" fn c_six_args(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64) -> i64

fn main() -> i64 {
    let r = c_six_args(1, 2, 3, 4, 5, 6)
    // 1*1 + 2*2 + 3*3 + 4*4 + 5*5 + 6*6 = 1+4+9+16+25+36 = 91
    return r
}
"#;
    let (code, _) = link_and_run_with_c("six_args", c_code, zev_code);
    assert_eq!(code, 91, "6-arg System V AMD64 call returned wrong value");
}

#[test]
fn abi_extern_c_preserves_callee_saved_and_regions_in_loop() {
    // Clobber all caller-saved GPRs in C while Zev keeps loop state & nested regions live.
    let c_code = r#"
long c_clobber_and_mix(long x, long y) {
    long acc = x * 3 + y;
    __asm__ volatile(
        ""
        : "+r"(acc)
        :
        : "rax", "rcx", "rdx", "rsi", "rdi", "r8", "r9", "r10", "r11", "cc", "memory"
    );
    return acc;
}
"#;
    let zev_code = r#"
extern "C" fn c_clobber_and_mix(x: i64, y: i64) -> i64

fn main() -> i64 {
    var total = 0
    for i in 0..8 {
        region outer {
            let v = Vec[i64].from(outer, [i, i + 1, i + 2])
            region inner {
                let w = Vec[i64].filled(inner, 2, i)
                total += c_clobber_and_mix(v[2], w[0])
            }
        }
    }
    // Each iteration: (i+2)*3 + i = 4i + 6; sum_{i=0..7} (4i + 6) = 4*28 + 48 = 160
    println("${total}")
    return 0
}
"#;
    let (code, stdout) = link_and_run_with_c("callee_saved_loop", c_code, zev_code);
    assert_eq!(code, 0);
    assert_eq!(stdout, "160\n");
}

#[test]
fn cross_backend_modern_features_compile_x86_64_and_aarch64() {
    let cases: &[(&str, &str)] = &[
        (
            "vec_filled_and_from",
            r#"
fn main() -> i64 {
    region r {
        let a = Vec[i64].from(r, [10, 20, 30])
        let b = Vec[i64].filled(r, 4, 5)
        println("${a[1] + b[3]}")
    }
    return 0
}
"#,
        ),
        (
            "nested_regions_early_return_match",
            r#"
enum Pick { First, Second }

fn compute(p: Pick, n: i64) -> i64 {
    var acc = 0
    for i in 0..n {
        region outer {
            let a = Vec[i64].from(outer, [1, 2, 3, i])
            var local = 0
            region inner {
                let b = Vec[i64].filled(inner, 3, i + 1)
                match p {
                    Pick.First => { local = b[0] + b[2] }
                    Pick.Second => { local = b[1] }
                }
                if i == 7 {
                    return acc + local + a[3]
                }
            }
            acc += local + a[0]
        }
    }
    return acc
}

fn main() -> i64 {
    println("${compute(Pick.First, 5)},${compute(Pick.First, 10)}")
    return 0
}
"#,
        ),
        (
            "trait_impl_dispatch",
            r#"
trait Double {
    fn dbl(self: ref Self) -> i64
}
struct Num { v: i64 }
impl Double for Num {
    fn dbl(self: ref Num) -> i64 { return self.v * 2 }
}
fn apply[T: Double](x: ref T) -> i64 { return x.dbl() }
fn main() -> i64 {
    let n = Num { v: 21 }
    println("${apply[Num](n)}")
    return 0
}
"#,
        ),
        (
            "region_free_print_and_eprintln",
            r#"
fn main() -> i64 {
    print("a")
    println("b")
    eprintln("err")
    return 0
}
"#,
        ),
    ];

    for (name, src) in cases {
        let x64 = compile_source(
            src,
            CompileOptions {
                target: Target::LinuxX86_64,
                ..Default::default()
            },
        )
        .unwrap_or_else(|d| panic!("[{}] linux-x86_64 failed: {:?}", name, d));
        assert_eq!(&x64.bytes[..4], b"\x7fELF", "[{}] x64 ELF magic", name);
        let x64_machine = u16::from_le_bytes([x64.bytes[18], x64.bytes[19]]);
        assert_eq!(x64_machine, 0x3e, "[{}] expected EM_X86_64", name);

        let arm64 = compile_source(
            src,
            CompileOptions {
                target: Target::LinuxAarch64,
                ..Default::default()
            },
        )
        .unwrap_or_else(|d| panic!("[{}] linux-aarch64 failed: {:?}", name, d));
        assert_eq!(&arm64.bytes[..4], b"\x7fELF", "[{}] arm64 ELF magic", name);
        let arm64_machine = u16::from_le_bytes([arm64.bytes[18], arm64.bytes[19]]);
        assert_eq!(arm64_machine, 0xb7, "[{}] expected EM_AARCH64", name);
    }
}
