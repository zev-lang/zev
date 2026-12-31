#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod common;

use common::run_zev_output;
use zev::diag::{ErrorFormat, render_diagnostics};
use zev::elf::write_executable;
use zev::{CompileOptions, Target, check_source, compile_source};

fn lcg_next(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state
}

fn run_with_opts(src: &str, opts: CompileOptions) -> (i32, String) {
    let bin = compile_source(src, opts).unwrap_or_else(|d| panic!("compile failed: {:?}", d));
    let id = common::COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("zev_diff_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).expect("write exe");
    let out = common::exec_with_retry(&path);
    let _ = std::fs::remove_file(&path);
    (
        out.status.code().expect("signal"),
        String::from_utf8(out.stdout).expect("utf8"),
    )
}

/// Tests AVX2 `VecSumI64` across every length boundary (0, tails 1..3, loop4, loop8, unaligned,
/// large) and both positive & negative values.
#[test]
fn avx2_vecsum_exhaustive_length_boundaries() {
    let lengths: [i64; 22] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 15, 16, 17, 23, 24, 31, 32, 33, 63, 64, 129,
    ];
    let mut src = String::from(
        r#"
fn sum_all(v: ref Vec[i64]) -> i64 {
    var sum = 0
    let n = vec_len(v)
    var i = 0
    while i < n {
        sum = sum + vec_get(v, i)
        i = i + 1
    }
    return sum
}
fn main() -> i64 {
    region r {
"#,
    );
    let mut expected = Vec::new();
    for (li, &len) in lengths.iter().enumerate() {
        src.push_str(&format!(
            "        var v{} = vec_new[i64](r, {})\n",
            li,
            len.max(1)
        ));
        let mut s = 0i64;
        for j in 0..len {
            let val = if j % 3 == 0 { -(j * 7 + 1) } else { j * 13 + 5 };
            s = s.wrapping_add(val);
            src.push_str(&format!("        vec_push(mut v{}, {})\n", li, val));
        }
        src.push_str(&format!(
            "        print_i64(sum_all(ref v{}))\n        write_str(\"\\n\")\n",
            li
        ));
        expected.push(s.to_string());
    }
    src.push_str("        return 0\n    }\n    return 1\n}\n");
    let (code, stdout) = run_zev_output(&src);
    assert_eq!(code, 0);
    let actual: Vec<&str> = stdout.lines().collect();
    assert_eq!(actual, expected);
}

/// Tests `hoist_loop_range_guards` matrix guard safety for `n = -1, 0, 1, 2, 3, 5`:
/// negative and zero `n` MUST NOT falsely trap!
#[test]
fn bce_matrix_guard_handles_negative_zero_and_small_n() {
    let src = r#"
fn fill_and_diag(d: mut Vec[i64], n: i64) -> i64 {
    var k = 0
    while k < n {
        let kn = k * n
        var i = 0
        while i < n {
            let in_ = i * n
            let a = vec_get(ref d, in_ + k)
            var j = 0
            while j < n {
                let b = vec_get(ref d, kn + j)
                let c = vec_get(ref d, in_ + j)
                if a + b < c {
                    vec_set(d, in_ + j, a + b)
                }
                j = j + 1
            }
            i = i + 1
        }
        k = k + 1
    }
    if n > 0 {
        return vec_get(ref d, 0)
    }
    return 99
}

fn main() -> i64 {
    region r {
        var empty = vec_new[i64](r, 1)
        print_i64(fill_and_diag(mut empty, -5))
        write_str(",")
        print_i64(fill_and_diag(mut empty, 0))
        write_str(",")
        var m = vec_new[i64](r, 16)
        var i = 0
        while i < 16 {
            vec_push(mut m, if i == 0 { 7 } else { 10 })
            i = i + 1
        }
        print_i64(fill_and_diag(mut m, 4))
        write_str(",")
        print_i64(fill_and_diag(mut m, 1))
        return 0
    }
    return 1
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "99,99,7,7");
}

/// Differential tests: compiles randomized programs with `optimize: false` vs `optimize: true`
/// and asserts exact identical exit code and stdout.
#[test]
fn differential_opt_vs_unopt_randomized_programs() {
    let mut rng = 0x1234_5678_9ABC_DEF0u64;
    let binops = ["+", "-", "*", "&", "|", "^"];
    let mut srcs = Vec::new();
    for _ in 0..80 {
        let mut s = String::from(
            "fn h(a: i64, b: i64, c: i64) -> i64 {\n    var x = a\n    var y = b\n    var z = c\n",
        );
        let n_stmts = 4 + (lcg_next(&mut rng) % 8) as usize;
        for _ in 0..n_stmts {
            let lhs = ["x", "y", "z"][(lcg_next(&mut rng) as usize) % 3];
            let r1 = ["x", "y", "z"][(lcg_next(&mut rng) as usize) % 3];
            let r2 = ["x", "y", "z"][(lcg_next(&mut rng) as usize) % 3];
            let op = binops[(lcg_next(&mut rng) as usize) % binops.len()];
            let imm = (lcg_next(&mut rng) % 15) as i64;
            if lcg_next(&mut rng) % 2 == 0 {
                s.push_str(&format!("    {} = ({} {} {}) & 65535\n", lhs, r1, op, r2));
            } else {
                s.push_str(&format!("    {} = ({} {} {}) & 65535\n", lhs, r1, op, imm));
            }
        }
        s.push_str("    return (x ^ y ^ z) & 127\n}\nfn main() -> i64 {\n    var acc = 0\n    var i = 0\n    while i < 5 {\n        acc = acc + h(i + 3, i * 2 + 1, 7 - i)\n        i = i + 1\n    }\n    print_i64(acc)\n    return 0\n}\n");
        srcs.push(s);
    }
    let unopt = CompileOptions {
        check_overflow: false,
        optimize: false,
        target: Target::LinuxX86_64,
    };
    let opt = CompileOptions {
        check_overflow: false,
        optimize: true,
        target: Target::LinuxX86_64,
    };
    for (idx, src) in srcs.iter().enumerate() {
        let (c0, o0) = run_with_opts(src, unopt);
        let (c1, o1) = run_with_opts(src, opt);
        assert_eq!(c0, c1, "exit code mismatch on diff program {}", idx);
        assert_eq!(o0, o1, "stdout mismatch on diff program {}", idx);
    }
}

/// Negative safety & diagnostic schema matrix: verifies every invalid program is rejected
/// with a stable `Zxxxx` code, valid line/col, and valid JSON + human rendering.
#[test]
fn negative_safety_and_diagnostic_matrix() {
    let cases = [
        // Immutability / assign
        "fn main() -> i64 { let x = 1\n x = 2\n return x }",
        // Type mismatches
        "fn main() -> i64 { return true }",
        "fn main() -> i64 { let x: i64 = \"hi\"\n return x }",
        "fn main() -> i64 { let x: f64 = 1.0\n let y: i64 = 2\n return x + y }",
        // Undefined names
        "fn main() -> i64 { return missing_var }",
        "fn main() -> i64 { return missing_fn(1, 2) }",
        // Arity mismatch
        "fn f(a: i64) -> i64 { return a }\nfn main() -> i64 { return f(1, 2) }",
        // Missing return
        "fn f(x: i64) -> i64 { if x > 0 { return 1 } }\nfn main() -> i64 { return f(1) }",
        // Region escape
        "fn main() -> i64 { var out = 0\n region r { var v = vec_new[i64](r, 4)\n return v }\n return out }",
        // Conflicting borrows
        "fn f(a: mut i64, b: ref i64) -> i64 { return *b }\nfn main() -> i64 { var x = 1\n return f(mut x, ref x) }",
        // Mut borrow of immutable binding
        "fn f(a: mut i64) {}\nfn main() -> i64 { let x = 1\n f(mut x)\n return x }",
        // Non-exhaustive match
        "fn f(b: bool) -> i64 { match b { true => return 1 } }\nfn main() -> i64 { return f(true) }",
        // Non-bool condition
        "fn main() -> i64 { if 42 { return 1 }\n return 0 }",
        "fn main() -> i64 { while 1 { break }\n return 0 }",
        // Bad contract type
        "fn f(x: i64) -> i64 requires x { return x }\nfn main() -> i64 { return f(1) }",
        // Break / continue outside loop
        "fn main() -> i64 { break\n return 0 }",
        "fn main() -> i64 { continue\n return 0 }",
        // Syntax errors
        "fn main( -> i64 { return 0 }",
        "fn main() -> i64 { let = 1\n return 0 }",
        "fn main() -> i64 { return 1 + }",
    ];
    for (i, src) in cases.iter().enumerate() {
        let errs = check_source(src).expect_err(&format!("case {} should fail: {}", i, src));
        assert!(!errs.is_empty(), "case {} returned empty diags", i);
        for d in &errs {
            assert!(
                d.code.starts_with('Z') && d.code.len() == 5,
                "invalid diagnostic code '{}' on case {}",
                d.code,
                i
            );
            let (line, col) = d.line_col(src);
            assert!(line >= 1 && col >= 1, "bad line/col on case {}", i);
        }
        let json = render_diagnostics(&errs, "test.zev", src, ErrorFormat::Json);
        assert!(json.starts_with('[') && json.ends_with(']'));
        assert!(json.contains("\"code\":\"Z"));
        let human = render_diagnostics(&errs, "test.zev", src, ErrorFormat::Human);
        assert!(human.contains("error[Z"));
    }
}

#[test]
fn call_site_trait_bounds_and_duplicate_trait_rejected() {
    use zev::{CompileOptions, compile_source};
    let opts = CompileOptions::default();

    // Unsatisfied trait bound at call site must fail with Z1005.
    let missing_impl = r#"
trait Score {
    fn score(self: ref Self) -> i64
}
struct Foo { x: i64 }
fn get_score[T: Score](a: ref T) -> i64 {
    return a.score()
}
fn main() -> i64 {
    let f = Foo { x: 1 }
    return get_score[Foo](f)
}
"#;
    let errs = match compile_source(missing_impl, opts) {
        Err(e) => e,
        Ok(_) => panic!("expected Z1005 for unsatisfied trait bound"),
    };
    assert!(
        errs.iter().any(|d| d.code == "Z1005"),
        "expected Z1005, got {:?}",
        errs
    );

    // Duplicate trait declaration must fail with Z1001.
    let dup_trait = r#"
trait Dup { fn a(self: ref Self) -> i64 }
trait Dup { fn b(self: ref Self) -> i64 }
fn main() -> i64 { return 0 }
"#;
    let errs2 = match compile_source(dup_trait, opts) {
        Err(e) => e,
        Ok(_) => panic!("expected Z1001 for duplicate trait"),
    };
    assert!(
        errs2.iter().any(|d| d.code == "Z1001"),
        "expected Z1001, got {:?}",
        errs2
    );
}

#[test]
fn trait_impl_typed_signature_checking() {
    use zev::{CompileOptions, compile_source};
    let opts = CompileOptions::default();

    // Matching typed signature (with `Self` substituted to `Foo`) must pass.
    let valid = r#"
trait Score {
    fn score(self: ref Self, bonus: i64) -> i64
}
struct Foo { x: i64 }
impl Score for Foo {
    fn score(self: ref Foo, bonus: i64) -> i64 {
        return self.x + bonus
    }
}
fn main() -> i64 {
    let f = Foo { x: 40 }
    return f.score(2)
}
"#;
    assert!(
        compile_source(valid, opts).is_ok(),
        "expected valid typed trait impl to compile"
    );

    // Mismatched parameter type must fail with Z1005.
    let bad_param = r#"
trait Score {
    fn score(self: ref Self, bonus: i64) -> i64
}
struct Foo { x: i64 }
impl Score for Foo {
    fn score(self: ref Foo, bonus: bool) -> i64 {
        return if bonus { self.x } else { 0 }
    }
}
fn main() -> i64 { return 0 }
"#;
    let errs = match compile_source(bad_param, opts) {
        Err(e) => e,
        Ok(_) => panic!("expected Z1005 for param type mismatch"),
    };
    assert!(
        errs.iter()
            .any(|d| d.code == "Z1005" && d.message.contains("parameter 2")),
        "expected Z1005 parameter mismatch, got {:?}",
        errs
    );

    // Mismatched return type must fail with Z1005.
    let bad_ret = r#"
trait Score {
    fn score(self: ref Self) -> i64
}
struct Foo { x: i64 }
impl Score for Foo {
    fn score(self: ref Foo) -> bool {
        return self.x > 0
    }
}
fn main() -> i64 { return 0 }
"#;
    let errs2 = match compile_source(bad_ret, opts) {
        Err(e) => e,
        Ok(_) => panic!("expected Z1005 for return type mismatch"),
    };
    assert!(
        errs2
            .iter()
            .any(|d| d.code == "Z1005" && d.message.contains("return type")),
        "expected Z1005 return type mismatch, got {:?}",
        errs2
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn licm_does_not_hoist_from_short_circuit_merge() {
    use std::fs;
    use std::process::Command;
    use zev::{CompileOptions, compile_source, write_executable};

    // Regression test caught by zevos/vm: short-circuit `&&` with `||` emits an
    // out-of-order merge block that must not be mistaken for a natural loop back-edge.
    let src = r#"
fn check(ekind: i64, eidx: i64, flen: i64) -> i64 {
    region r {
        var v = Vec[i64].with_cap(r, 4)
        v.push(flen)
        if ekind == 0 && (eidx < 0 || eidx >= v.len()) {
            return 1
        }
        return 0
    }
}

fn main() -> i64 {
    if check(0, 0, 1) != 0 { return 1 }
    if check(0, 1, 1) != 1 { return 2 }
    if check(0, -1, 1) != 1 { return 3 }
    if check(1, 5, 1) != 0 { return 4 }
    return 0
}
"#;
    for optimize in [false, true] {
        let opts = CompileOptions {
            check_overflow: !optimize,
            optimize,
            ..CompileOptions::default()
        };
        let bin = compile_source(src, opts).expect("compile failed");
        let tmp = std::env::temp_dir().join(format!(
            "zev_licm_sc_{}_{}",
            std::process::id(),
            if optimize { "rel" } else { "dbg" }
        ));
        write_executable(&tmp, &bin.bytes).expect("write failed");
        let status = Command::new(&tmp).status().expect("run failed");
        let _ = fs::remove_file(&tmp);
        assert_eq!(status.code(), Some(0), "failed with optimize={}", optimize);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn x86_64_val_cache_does_not_skip_cross_block_load_slot() {
    use std::fs;
    use std::process::Command;
    use zev::{CompileOptions, compile_source, write_executable};

    // Regression test caught by zevos/kernel/cap: `is_used_only_next` must not skip a
    // promoted `LoadSlot` whose `dst` is in `cross_block_vregs` (spilling it clobbers `rax`).
    let src = r#"
struct Tab {
    a: i64,
    stride: i64,
    slots: Vec[i64],
}

fn move_slot(t: mut Tab, src_cell: i64, dst_cell: i64, src_slot: i64, dst_slot: i64, flag: i64) -> i64 {
    if flag == 1 {
        let src_flat = src_cell * t.stride + src_slot
        let dst_flat = dst_cell * t.stride + dst_slot
        var s = t.slots
        s[src_flat] = -1
        s[dst_flat] = 77
        return dst_flat
    }
    return dst_slot
}

fn main() -> i64 {
    region r {
        var slots = Vec[i64].filled(r, 64, 0)
        var t = Tab { a: 0, stride: 16, slots: slots }
        let df = move_slot(mut t, 1, 2, 0, 0, 1)
        if df != 32 { return 1 }
        if t.slots[32] != 77 { return 2 }
        return 0
    }
}
"#;
    for optimize in [false, true] {
        let opts = CompileOptions {
            check_overflow: !optimize,
            optimize,
            ..CompileOptions::default()
        };
        let bin = compile_source(src, opts).expect("compile failed");
        let tmp = std::env::temp_dir().join(format!(
            "zev_rax_loadslot_{}_{}",
            std::process::id(),
            if optimize { "rel" } else { "dbg" }
        ));
        write_executable(&tmp, &bin.bytes).expect("write failed");
        let status = Command::new(&tmp).status().expect("run failed");
        let _ = fs::remove_file(&tmp);
        assert_eq!(status.code(), Some(0), "failed with optimize={}", optimize);
    }
}
