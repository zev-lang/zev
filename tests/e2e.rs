#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::env;
use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use zev::diag::{ErrorFormat, render_diagnostics};
use zev::elf::write_executable;
use zev::{CompileOptions, compile_source};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn exec_with_retry(path: &std::path::Path) -> std::process::Output {
    for _ in 0..50 {
        match Command::new(path).output() {
            Ok(out) => return out,
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(e) => panic!("failed to execute elf64: {}", e),
        }
    }
    panic!("executable remained busy (ETXTBSY)");
}

fn run_zev(source: &str) -> i32 {
    let bin = compile_source(source, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile failed: {:?}", diags));
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_e2e_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).expect("failed to write executable");
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    out.status.code().expect("process terminated by signal")
}

#[test]
fn e2e_return_constant() {
    assert_eq!(run_zev("fn main() -> i64 { return 42 }"), 42);
}

#[test]
fn e2e_arithmetic_and_precedence() {
    let src = r#"
    fn main() -> i64 {
        let a = 10 + 5 * 4
        let b = (a - 6) / 2
        let c = b % 10
        return a + b + c
    }
    "#;
    // a = 30, b = 12, c = 2 => 44
    assert_eq!(run_zev(src), 44);
}

#[test]
fn e2e_if_else_and_short_circuit() {
    let src = r#"
    fn main() -> i64 {
        let x = 0
        if x != 0 && (10 / x > 1) {
            return 1
        } else if x == 0 || (10 / x > 1) {
            return 77
        }
        return 2
    }
    "#;
    assert_eq!(run_zev(src), 77);
}

#[test]
fn e2e_while_sum_and_break_continue() {
    let src = r#"
    fn main() -> i64 {
        var i = 0
        var sum = 0
        while i < 20 {
            i = i + 1
            if i == 5 {
                continue
            }
            if i > 10 {
                break
            }
            sum = sum + i
        }
        return sum
    }
    "#;
    // 1..=10 minus 5 = 55 - 5 = 50
    assert_eq!(run_zev(src), 50);
}

#[test]
fn e2e_recursion_fibonacci() {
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
    assert_eq!(run_zev(src), 55);
}

#[test]
fn e2e_six_arguments_sysv_abi() {
    let src = r#"
    fn sum6(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64) -> i64 {
        return a + b + c + d + e + f
    }

    fn main() -> i64 {
        return sum6(1, 2, 3, 4, 5, 6)
    }
    "#;
    assert_eq!(run_zev(src), 21);
}

#[test]
fn e2e_more_than_six_arguments_stack_passed() {
    let src = r#"
    fn sum8(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64, g: i64, h: i64) -> i64 {
        return a + b + c + d + e + f + g + h
    }

    fn sum9(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64, g: i64, h: i64, i: i64) -> i64 {
        return a + b + c + d + e + f + g + h + i
    }

    fn main() -> i64 {
        return sum8(1, 2, 3, 4, 5, 6, 7, 8) + sum9(1, 2, 3, 4, 5, 6, 7, 8, 9)
    }
    "#;
    // 36 + 45 = 81
    assert_eq!(run_zev(src), 81);
}

#[test]
fn negative_immutable_assign_rejected_with_json() {
    let src = r#"
    fn main() -> i64 {
        let x = 10
        x = 20
        return x
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z2001");
    let json = render_diagnostics(&err, "test.zev", src, ErrorFormat::Json);
    assert!(json.contains("\"code\":\"Z2001\""));
}

#[test]
fn negative_type_mismatch_rejected() {
    let src = r#"
    fn main() -> i64 {
        let x: i64 = true
        return x
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z1005");
}

#[test]
fn negative_missing_return_rejected() {
    let src = r#"
    fn main() -> i64 {
        let x = 5
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z1008");
}

#[test]
fn negative_overflow_traps_in_safe_mode() {
    let src = r#"
    fn main() -> i64 {
        let big = 9223372036854775807
        let one = 1
        return big + one
    }
    "#;
    // Wait: constant folder only folds when checked_add is Some, so overflow stays in IR and traps via ud2!
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_ovf_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert!(!out.status.success(), "expected overflow trap (SIGILL)");
}

fn run_zev_output(source: &str) -> (i32, String) {
    let bin = compile_source(source, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile failed: {:?}", diags));
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_out_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).expect("failed to write executable");
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    (
        out.status.code().expect("process terminated by signal"),
        String::from_utf8(out.stdout).expect("stdout utf8"),
    )
}

#[test]
fn e2e_direct_syscall_write_str_stdout() {
    let src = r#"
    fn main() -> i64 {
        let n = write_str("hello from zev!\n")
        return n
    }
    "#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(stdout, "hello from zev!\n");
    assert_eq!(code, 16);
}

#[test]
fn e2e_struct_and_scoped_ref_mut_borrows() {
    let src = r#"
    struct Point {
        x: i64
        y: i64
    }

    fn scale(p: mut Point, factor: i64) {
        p.x = p.x * factor
        p.y = p.y * factor
    }

    fn sum_coords(p: ref Point) -> i64 {
        return p.x + p.y
    }

    fn main() -> i64 {
        var pt = Point { x: 3, y: 4 }
        scale(mut pt, 5)
        return sum_coords(ref pt)
    }
    "#;
    // (3*5) + (4*5) = 15 + 20 = 35
    assert_eq!(run_zev(src), 35);
}

#[test]
fn negative_return_borrow_rejected() {
    let src = r#"
    struct Point { x: i64 }
    fn bad(p: ref Point) -> ref Point {
        return p
    }
    fn main() -> i64 { return 0 }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z2002");
}

#[test]
fn negative_struct_storing_borrow_rejected() {
    let src = r#"
    struct Point { x: i64 }
    struct Holder { p: ref Point }
    fn main() -> i64 { return 0 }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z2003");
}

#[test]
fn negative_conflicting_borrow_aliasing_rejected() {
    let src = r#"
    struct Point { x: i64 }
    fn clash(a: mut Point, b: ref Point) -> i64 {
        return a.x + b.x
    }
    fn main() -> i64 {
        var pt = Point { x: 1 }
        return clash(mut pt, ref pt)
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z2004");
}

#[test]
fn negative_mut_borrow_of_immutable_let_rejected() {
    let src = r#"
    struct Point { x: i64 }
    fn bump(p: mut Point) {
        p.x = p.x + 1
    }
    fn main() -> i64 {
        let pt = Point { x: 1 }
        bump(mut pt)
        return pt.x
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z2005");
}

#[test]
fn e2e_region_arena_mmap_alloc_and_borrow() {
    let src = r#"
    struct Pair {
        a: i64
        b: i64
    }

    fn bump(p: mut Pair, delta: i64) {
        p.a = p.a + delta
        p.b = p.b + delta
    }

    fn main() -> i64 {
        var total = 0
        region arena {
            var p1 = arena_new(arena, Pair { a: 10, b: 20 })
            let p2 = arena_new(arena, Pair { a: 5, b: 7 })
            bump(mut p1, 3)
            total = p1.a + p1.b + p2.a + p2.b
        }
        return total
    }
    "#;
    // (13 + 23) + (5 + 7) = 48
    assert_eq!(run_zev(src), 48);
}

#[test]
fn e2e_region_early_return_unmaps_cleanly() {
    let src = r#"
    struct Box { val: i64 }

    fn main() -> i64 {
        region r {
            let b = arena_new(r, Box { val: 64 })
            return b.val
        }
        return 0
    }
    "#;
    assert_eq!(run_zev(src), 64);
}

#[test]
fn negative_region_escape_return_rejected() {
    let src = r#"
    struct Box { val: i64 }

    fn main() -> Box {
        region r {
            let b = arena_new(r, Box { val: 1 })
            return b
        }
        return Box { val: 0 }
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert!(
        err.iter().any(|d| d.code == "Z2006"),
        "expected Z2006, got {:?}",
        err
    );
}

#[test]
fn negative_region_escape_outer_assign_rejected() {
    let src = r#"
    struct Box { val: i64 }

    fn main() -> i64 {
        var outer = Box { val: 0 }
        region r {
            let inner = arena_new(r, Box { val: 99 })
            outer = inner
        }
        return outer.val
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert!(
        err.iter().any(|d| d.code == "Z2006"),
        "expected Z2006, got {:?}",
        err
    );
}

#[test]
fn e2e_vec_push_get_set_len_in_region() {
    let src = r#"
    fn main() -> i64 {
        region arena {
            var v = vec_new(arena, 8)
            vec_push(mut v, 10)
            vec_push(mut v, 20)
            vec_push(mut v, 12)
            vec_set(mut v, 1, 25)
            return vec_get(ref v, 0) + vec_get(ref v, 1) + vec_get(ref v, 2) + vec_len(ref v)
        }
        return 0
    }
    "#;
    // 10 + 25 + 12 + 3 = 50
    assert_eq!(run_zev(src), 50);
}

#[test]
fn e2e_vec_prime_sieve_100() {
    let src = r#"
    fn main() -> i64 {
        region arena {
            let limit = 100
            var is_prime = vec_new(arena, 101)
            var i = 0
            while i <= limit {
                vec_push(mut is_prime, 1)
                i = i + 1
            }
            vec_set(mut is_prime, 0, 0)
            vec_set(mut is_prime, 1, 0)
            var p = 2
            while p * p <= limit {
                if vec_get(ref is_prime, p) == 1 {
                    var m = p * p
                    while m <= limit {
                        vec_set(mut is_prime, m, 0)
                        m = m + p
                    }
                }
                p = p + 1
            }
            var count = 0
            var k = 0
            while k <= limit {
                count = count + vec_get(ref is_prime, k)
                k = k + 1
            }
            return count
        }
        return 0
    }
    "#;
    // There are 25 primes <= 100!
    assert_eq!(run_zev(src), 25);
}

#[test]
fn negative_vec_oob_traps() {
    let src = r#"
    fn main() -> i64 {
        region arena {
            var v = vec_new(arena, 4)
            vec_push(mut v, 7)
            return vec_get(ref v, 1)
        }
        return 0
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_oob_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert!(
        !out.status.success(),
        "expected out-of-bounds trap (SIGILL)"
    );
}

#[test]
fn negative_vec_escape_region_rejected() {
    let src = r#"
    fn main() -> i64 {
        region arena {
            var v = vec_new(arena, 4)
            return v
        }
        return 0
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert!(
        err.iter().any(|d| d.code == "Z2006"),
        "expected Z2006, got {:?}",
        err
    );
}

#[test]
fn e2e_for_range_with_continue_and_break() {
    let src = r#"
    fn main() -> i64 {
        var sum = 0
        for i in 1..20 {
            if i == 5 {
                continue
            }
            if i > 10 {
                break
            }
            sum = sum + i
        }
        return sum
    }
    "#;
    // 1..=10 minus 5 = 50
    assert_eq!(run_zev(src), 50);
}

#[test]
fn e2e_match_int_and_bool_exhaustive() {
    let src = r#"
    fn classify(x: i64) -> i64 {
        match x {
            -1 => return 10,
            0 => return 20,
            42 => return 30,
            _ => return 40,
        }
    }

    fn flag(b: bool) -> i64 {
        match b {
            true => return 7,
            false => return 3,
        }
    }

    fn main() -> i64 {
        return classify(-1) + classify(42) + classify(99) + flag(true) + flag(false)
    }
    "#;
    // 10 + 30 + 40 + 7 + 3 = 90
    assert_eq!(run_zev(src), 90);
}

#[test]
fn negative_for_loop_var_immutable() {
    let src = r#"
    fn main() -> i64 {
        for i in 0..5 {
            i = 10
        }
        return 0
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z2001");
}

#[test]
fn e2e_contracts_requires_and_ensures_pass() {
    let src = r#"
    fn divide_pos(a: i64, b: i64) -> i64
        requires b > 0
        ensures result >= 0
    {
        return a / b
    }

    fn main() -> i64 {
        return divide_pos(84, 2)
    }
    "#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn negative_requires_contract_traps() {
    let src = r#"
    fn divide_pos(a: i64, b: i64) -> i64
        requires b > 0
    {
        return a / b
    }

    fn main() -> i64 {
        return divide_pos(10, 0)
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_req_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert!(
        !out.status.success(),
        "expected requires contract trap (SIGILL)"
    );
}

#[test]
fn negative_ensures_contract_traps() {
    let src = r#"
    fn bad_abs(x: i64) -> i64
        ensures result >= 0
    {
        return x
    }

    fn main() -> i64 {
        return bad_abs(-5)
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_ens_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert!(
        !out.status.success(),
        "expected ensures contract trap (SIGILL)"
    );
}

#[test]
fn negative_non_bool_contract_rejected() {
    let src = r#"
    fn bad(x: i64) -> i64
        requires x
    {
        return x
    }
    fn main() -> i64 { return bad(1) }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z1005");
}

#[test]
fn e2e_multifile_import_and_diamond_dedup() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = env::temp_dir().join(format!("zev_mod_{}_{}", std::process::id(), id));
    fs::create_dir_all(dir.join("math")).unwrap();
    fs::write(
        dir.join("math/base.zev"),
        "fn base_val() -> i64 { return 10 }\n",
    )
    .unwrap();
    fs::write(
        dir.join("math/left.zev"),
        "import base\nfn left_val() -> i64 { return base_val() + 5 }\n",
    )
    .unwrap();
    fs::write(
        dir.join("math/right.zev"),
        "import base\nfn right_val() -> i64 { return base_val() * 2 }\n",
    )
    .unwrap();
    let main_path = dir.join("main.zev");
    fs::write(
        &main_path,
        "import math.left\nimport math.right\nfn main() -> i64 { return left_val() + right_val() }\n",
    )
    .unwrap();

    let bin = zev::compile_file(&main_path, CompileOptions::default()).unwrap();
    let exe = dir.join("app");
    write_executable(&exe, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&exe);
    let _ = fs::remove_dir_all(&dir);
    // (10+5) + (10*2) = 35
    assert_eq!(out.status.code(), Some(35));
}

#[test]
fn negative_circular_import_rejected() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = env::temp_dir().join(format!("zev_cyc_{}_{}", std::process::id(), id));
    fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.zev");
    let b = dir.join("b.zev");
    fs::write(&a, "import b\nfn main() -> i64 { return 0 }\n").unwrap();
    fs::write(&b, "import a\nfn helper() -> i64 { return 1 }\n").unwrap();

    let err = zev::compile_file(&a, CompileOptions::default())
        .err()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(err[0].code, "Z1010");
}

#[test]
fn e2e_at_test_harness_runs_native_tests() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = env::temp_dir().join(format!("zev_at_test_{}_{}", std::process::id(), id));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("suite.zev");
    fs::write(
        &path,
        r#"
        fn add(a: i64, b: i64) -> i64 { return a + b }

        @test
        fn test_add_passes() -> i64 {
            if add(2, 3) == 5 { return 0 }
            return 1
        }

        @test
        fn test_add_fails() -> i64 {
            return 1
        }
        "#,
    )
    .unwrap();

    let tests = zev::compile_tests_file(&path, CompileOptions::default()).unwrap();
    assert_eq!(tests.len(), 2);

    let bin0 = dir.join("t0");
    let bin1 = dir.join("t1");
    write_executable(&bin0, &tests[0].elf_bytes).unwrap();
    write_executable(&bin1, &tests[1].elf_bytes).unwrap();
    let o0 = exec_with_retry(&bin0);
    let o1 = exec_with_retry(&bin1);
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(o0.status.code(), Some(0));
    assert_eq!(o1.status.code(), Some(1));
}

#[test]
fn e2e_result_ok_err_try_propagation() {
    let src = r#"
    fn safe_div(a: i64, b: i64) -> Result[i64, i64] {
        if b == 0 {
            return Err(99)
        }
        return Ok(a / b)
    }

    fn compute(x: i64, y: i64) -> Result[i64, i64] {
        let q = safe_div(x, y)?
        return Ok(q + 10)
    }

    fn main() -> i64 {
        let ok_val = unwrap_or(compute(40, 2), 0)
        let err_val = unwrap_or(compute(40, 0), 5)
        let is_good = is_ok(compute(40, 2))
        if is_good {
            return ok_val + err_val
        }
        return 0
    }
    "#;
    // ok_val = 20 + 10 = 30; err_val = 5 => 35
    assert_eq!(run_zev(src), 35);
}

#[test]
fn e2e_option_some_none_and_try() {
    let src = r#"
    fn half_even(n: i64) -> Option[i64] {
        if n % 2 != 0 {
            return None
        }
        return Some(n / 2)
    }

    fn quarter(n: i64) -> Option[i64] {
        let h = half_even(n)?
        return half_even(h)
    }

    fn main() -> i64 {
        let a = unwrap_or(quarter(80), 1)
        let b = unwrap_or(quarter(10), 7)
        if is_some(quarter(80)) && !is_some(quarter(10)) {
            return a + b
        }
        return 0
    }
    "#;
    // a = 20, b = 7 => 27
    assert_eq!(run_zev(src), 27);
}

#[test]
fn negative_try_in_wrong_return_type_rejected() {
    let src = r#"
    fn might_fail() -> Result[i64, i64] { return Err(1) }
    fn main() -> i64 {
        let x = might_fail()?
        return x
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z1005");
}

#[test]
fn e2e_print_i64_zero_pos_neg_and_min() {
    let src = r#"
    fn main() -> i64 {
        print_i64(0)
        write_str(" ")
        print_i64(42)
        write_str(" ")
        print_i64(-123456)
        write_str(" ")
        print_i64(-9223372036854775807 - 1)
        write_str("\n")
        return 0
    }
    "#;
    let opts = CompileOptions {
        check_overflow: false,
        optimize: true,
        ..Default::default()
    };
    let bin = compile_source(src, opts).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_pi64_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "0 42 -123456 -9223372036854775808\n"
    );
}

#[test]
fn e2e_eprint_str_stderr_and_early_exit() {
    let src = r#"
    fn main() -> i64 {
        eprint_str("warn: zev\n")
        exit(77)
        return 0
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_err_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(77));
    assert_eq!(String::from_utf8(out.stderr).unwrap(), "warn: zev\n");
}

#[test]
fn e2e_file_cat_via_direct_syscalls() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let data_path = env::temp_dir().join(format!("zev_cat_in_{}_{}.txt", std::process::id(), id));
    let payload = "hello direct linux syscalls!\n";
    fs::write(&data_path, payload).unwrap();

    let src = format!(
        r#"
        fn cat_file() -> Result[i64, i64] {{
            let fd = sys_open_read("{}")?
            let n = sys_read_echo(fd)?
            sys_close(fd)
            return Ok(n)
        }}

        fn main() -> i64 {{
            return unwrap_or(cat_file(), 200)
        }}
        "#,
        data_path.display()
    );
    let (code, stdout) = run_zev_output(&src);
    let _ = fs::remove_file(&data_path);
    assert_eq!(stdout, payload);
    assert_eq!(code, payload.len() as i32);
}

#[test]
fn e2e_file_open_missing_returns_err() {
    let src = r#"
    fn try_missing() -> Result[i64, i64] {
        let fd = sys_open_read("/tmp/definitely_missing_zev_file_12345")?
        return Ok(fd)
    }

    fn main() -> i64 {
        if is_ok(try_missing()) {
            return 1
        }
        return unwrap_or(try_missing(), 88)
    }
    "#;
    assert_eq!(run_zev(src), 88);
}

#[test]
fn e2e_generic_functions_monomorphized() {
    let src = r#"
    fn identity[T](x: T) -> T {
        return x
    }

    fn wrap[T](x: T) -> T {
        return identity[T](x)
    }

    fn main() -> i64 {
        let n = wrap[i64](42)
        let ok = wrap[bool](true)
        if ok {
            return n
        }
        return 0
    }
    "#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn e2e_user_defined_enum_with_payload_and_match() {
    let src = r#"
    enum Shape {
        Point
        Circle(i64)
        Square(i64)
    }

    fn make_circle(r: i64) -> Shape {
        return Shape.Circle(r)
    }

    fn metric(s: Shape) -> i64 {
        match s {
            Shape.Point => return 1,
            Shape.Circle(r) => return r * 2,
            Shape.Square(side) => return side * 4,
        }
    }

    fn main() -> i64 {
        let p = Shape.Point
        let c = make_circle(10)
        let sq = Shape.Square(5)
        return metric(p) + metric(c) + metric(sq)
    }
    "#;
    // Wait: passing enum `s` as param — verify!
    // 1 + 20 + 20 = 41
    assert_eq!(run_zev(src), 41);
}

#[test]
fn e2e_user_defined_enum_unit_match_exhaustive() {
    let src = r#"
    enum Color {
        Red
        Green
        Blue
    }

    fn code(c: Color) -> i64 {
        match c {
            Color.Red => return 10,
            Color.Green => return 20,
            Color.Blue => return 30,
        }
    }

    fn main() -> i64 {
        return code(Color.Red) + code(Color.Blue)
    }
    "#;
    assert_eq!(run_zev(src), 40);
}

#[test]
fn negative_enum_missing_payload_binding_rejected() {
    let src = r#"
    enum Shape {
        Point
        Circle(i64)
    }
    fn main() -> i64 {
        let s = Shape.Circle(5)
        match s {
            Shape.Point => return 0,
            Shape.Circle => return 1,
        }
        return 0
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z1005");
}

#[test]
fn e2e_str_fat_pointer_pass_return_and_len() {
    let src = r#"
    fn pick_msg(ok: bool) -> str {
        if ok {
            return "hello fat ptr!\n"
        }
        return "no!\n"
    }

    fn greet(msg: str) -> i64 {
        write_str(msg)
        return str_len(msg)
    }

    fn main() -> i64 {
        let m = pick_msg(true)
        let n = greet(m)
        let m2 = pick_msg(false)
        write_str(m2)
        return n + str_len(m2)
    }
    "#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(stdout, "hello fat ptr!\nno!\n");
    assert_eq!(code, 19);
}

#[test]
fn e2e_str_local_var_eprint_stderr() {
    let src = r#"
    fn main() -> i64 {
        let msg = "stderr var\n"
        eprint_str(msg)
        return str_len(msg)
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_str_err_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(11));
    assert_eq!(String::from_utf8(out.stderr).unwrap(), "stderr var\n");
}

#[test]
fn e2e_f64_sse2_math_and_struct_distance() {
    let src = r#"
    struct Point {
        x: f64
        y: f64
    }

    fn distance_sq(a: ref Point, b: ref Point) -> f64 {
        let dx = a.x - b.x
        let dy = a.y - b.y
        return dx * dx + dy * dy
    }

    fn scale(p: mut Point, factor: f64) {
        p.x = p.x * factor
        p.y = p.y * factor
    }

    fn main() -> i64 {
        var p = Point { x: 3.0, y: 4.0 }
        let origin = Point { x: 0.0, y: 0.0 }
        scale(mut p, 2.0)
        let d = distance_sq(ref p, ref origin)
        // d = 6^2 + 8^2 = 100.0
        let neg = -2.5
        if d == 100.0 && d > 99.5 && (d / 4.0) == 25.0 && neg < 0.0 && (-neg) == 2.5 {
            return 42
        }
        return 1
    }
    "#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn negative_f64_mixed_with_i64_rejected() {
    let src = r#"
    fn main() -> i64 {
        let x = 1 + 2.0
        return 0
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z1005");
}

#[test]
fn e2e_cli_argc_and_arg_at() {
    let src = r#"
    fn main() -> i64 {
        let n = argc()
        for i in 1..n {
            write_str(arg_at(i))
            write_str("\n")
        }
        return n
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_argv_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let mut out = None;
    for _ in 0..50 {
        match Command::new(&path).args(["hello", "zev"]).output() {
            Ok(o) => {
                out = Some(o);
                break;
            }
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(e) => panic!("exec failed: {}", e),
        }
    }
    let _ = fs::remove_file(&path);
    let out = out.unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "hello\nzev\n");
}

#[test]
fn negative_arg_at_oob_traps() {
    let src = r#"
    fn main() -> i64 {
        write_str(arg_at(99))
        return 0
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_argoob_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert!(
        !out.status.success(),
        "expected arg_at out-of-bounds trap (SIGILL)"
    );
}

#[test]
fn e2e_str_eq_and_str_byte_at() {
    let src = r#"
    fn main() -> i64 {
        let a = "zev"
        let b = "zev"
        let c = "zig"
        let empty1 = ""
        let empty2 = ""
        if str_eq(a, b) && !str_eq(a, c) && str_eq(empty1, empty2) && !str_eq(a, empty1) {
            return str_byte_at(a, 0) + str_byte_at(a, 1) + str_byte_at(a, 2) - 256
        }
        return 1
    }
    "#;
    // 'z'(122) + 'e'(101) + 'v'(118) = 341; 341 - 256 = 85
    assert_eq!(run_zev(src), 85);
}

#[test]
fn negative_str_byte_at_oob_traps() {
    let src = r#"
    fn main() -> i64 {
        return str_byte_at("hi", 2)
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_sboob_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert!(
        !out.status.success(),
        "expected str_byte_at OOB trap (SIGILL)"
    );
}

#[test]
fn e2e_real_cli_cat_example_on_runtime_argv() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = env::temp_dir().join(format!("zev_catcli_{}_{}", std::process::id(), id));
    fs::create_dir_all(&dir).unwrap();
    let data = dir.join("sample.txt");
    let content = "standalone zev cat utility works!\n";
    fs::write(&data, content).unwrap();

    let bin = zev::compile_file(
        std::path::Path::new("examples/cat.zev"),
        CompileOptions::default(),
    )
    .unwrap();
    let exe = dir.join("cat");
    write_executable(&exe, &bin.elf_bytes).unwrap();

    let mut out = None;
    for _ in 0..50 {
        match Command::new(&exe).arg(&data).output() {
            Ok(o) => {
                out = Some(o);
                break;
            }
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(e) => panic!("exec failed: {}", e),
        }
    }
    let _ = fs::remove_dir_all(&dir);
    let out = out.unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), content);
}

#[test]
fn e2e_generic_struct_monomorphized() {
    let src = r#"
    struct Pair[T, U] {
        first: T
        second: U
    }

    fn get_first_scaled(p: ref Pair[i64, f64]) -> i64 {
        if p.second == 2.5 {
            return p.first * 2
        }
        return 0
    }

    fn main() -> i64 {
        let p1 = Pair[i64, f64] { first: 21, second: 2.5 }
        let p2 = Pair[i64, bool] { first: 5, second: true }
        if p2.second {
            return get_first_scaled(ref p1) + p2.first
        }
        return 0
    }
    "#;
    // 21*2 + 5 = 47
    assert_eq!(run_zev(src), 47);
}

#[test]
fn e2e_bitwise_ops_runtime_and_folded() {
    let src = r#"
    fn mix(a: i64, b: i64, s: i64) -> i64 {
        let masked = a & b
        let joined = a | b
        let xored = a ^ b
        let left = 3 << s
        let right = 64 >> s
        return masked + joined + xored + left + right
    }

    fn main() -> i64 {
        let rt = mix(12, 10, 2)
        // masked=8, joined=14, xored=6, left=12, right=16 => 56
        let cf = (0b1100 & 0b1010) + (0b1100 | 0b1010) + (1 << 3)
        // cf = 8 + 14 + 8 = 30
        return rt + cf
    }
    "#;
    // 56 + 30 = 86
    assert_eq!(run_zev(src), 86);
}

#[test]
fn e2e_vec_generic_f64_and_bool() {
    let src = r#"
    fn main() -> i64 {
        region arena {
            var vf = vec_new[f64](arena, 4)
            vec_push(mut vf, 1.5)
            vec_push(mut vf, 2.5)
            var vb = vec_new[bool](arena, 2)
            vec_push(mut vb, true)
            let sum = vec_get(ref vf, 0) + vec_get(ref vf, 1)
            if vec_get(ref vb, 0) && sum == 4.0 {
                return 42
            }
            return 1
        }
        return 0
    }
    "#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn negative_vec_generic_type_mismatch_rejected() {
    let src = r#"
    fn main() -> i64 {
        region arena {
            var vf = vec_new[f64](arena, 4)
            vec_push(mut vf, 123)
            return 0
        }
        return 0
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z1005");
}

#[test]
fn e2e_integer_widths_and_as_casts() {
    let src = r#"
    fn main() -> i64 {
        let b: u8 = 257 as u8
        let big_u: u64 = 10 as u64
        let neg_i32: i32 = -5 as i32
        let f: f64 = 20 as f64
        let back: i64 = (f * 1.5) as i64
        let flag: i64 = true as i64
        // b = 1, big_u = 10, neg_i32 = -5, back = 30, flag = 1 => 37
        return (b as i64) + (big_u as i64) + (neg_i32 as i64) + back + flag
    }
    "#;
    assert_eq!(run_zev(src), 37);
}

#[test]
fn negative_implicit_width_mixing_rejected() {
    let src = r#"
    fn main() -> i64 {
        let b: u8 = 1 as u8
        let x: i64 = 2
        return b + x
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert_eq!(err[0].code, "Z1005");
}

#[test]
fn e2e_nested_structs_and_chained_field_access() {
    let src = r#"
    struct Point {
        x: i64
        y: i64
    }

    struct Rect {
        origin: Point
        size: Point
    }

    fn area(r: ref Rect) -> i64 {
        return r.size.x * r.size.y
    }

    fn main() -> i64 {
        let r = Rect {
            origin: Point { x: 3, y: 4 },
            size: Point { x: 5, y: 6 }
        }
        // 3 + 4 + (5 * 6) = 37
        return r.origin.x + r.origin.y + area(ref r)
    }
    "#;
    assert_eq!(run_zev(src), 37);
}

#[test]
fn negative_recursive_struct_cycle_rejected() {
    let src = r#"
    struct Node {
        val: i64
        next: Node
    }
    fn main() -> i64 { return 0 }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert!(
        err.iter().any(|d| d.code == "Z1009"),
        "expected Z1009, got {:?}",
        err
    );
}

#[test]
fn e2e_str_slice_zero_copy() {
    let src = r#"
    fn main() -> i64 {
        let s = "hello zev lang!"
        let mid = str_slice(s, 6, 9)
        write_str(mid)
        write_str("\n")
        return str_len(mid)
    }
    "#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(stdout, "zev\n");
    assert_eq!(code, 3);
}

#[test]
fn negative_str_slice_oob_traps() {
    let src = r#"
    fn main() -> i64 {
        let s = "abc"
        let bad = str_slice(s, 2, 5)
        return str_len(bad)
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_slcoob_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert!(
        !out.status.success(),
        "expected str_slice OOB trap (SIGILL)"
    );
}

#[test]
fn e2e_region_strbuf_dynamic_string_builder() {
    let src = r#"
    fn main() -> i64 {
        region arena {
            var sb = sbuf_new(arena, 64)
            sbuf_push_str(mut sb, "hello ")
            sbuf_push_str(mut sb, "zev")
            sbuf_push_byte(mut sb, 33)
            sbuf_push_byte(mut sb, 10)
            let built = sbuf_as_str(ref sb)
            write_str(built)
            return str_len(built)
        }
        return 0
    }
    "#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(stdout, "hello zev!\n");
    assert_eq!(code, 11);
}

#[test]
fn negative_strbuf_escape_region_rejected() {
    let src = r#"
    fn main() -> i64 {
        region arena {
            var sb = sbuf_new(arena, 16)
            return sb
        }
        return 0
    }
    "#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    assert!(
        err.iter().any(|d| d.code == "Z2006"),
        "expected Z2006, got {:?}",
        err
    );
}

#[test]
fn e2e_tail_call_optimization_million_depth() {
    let src = r#"
    fn sum_tail(n: i64, acc: i64) -> i64 {
        if n == 0 {
            return acc
        }
        return sum_tail(n - 1, acc + n)
    }

    fn main() -> i64 {
        return sum_tail(1000000, 0) % 256
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_tco_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    // sum(1..=1_000_000) = 500_000_500_000; % 256 = 32
    assert_eq!(out.status.code(), Some(32));
}

#[test]
fn e2e_leaf_inlining_and_strength_reduction_ir() {
    let src = r#"
    fn mul_eight(x: i64) -> i64 {
        return x * 8
    }

    fn main() -> i64 {
        var x = 5
        if argc() > 99 {
            x = 7
        }
        return mul_eight(x)
    }
    "#;
    let opts = CompileOptions {
        check_overflow: false,
        optimize: true,
        ..Default::default()
    };
    let bin = compile_source(src, opts).unwrap();
    let ir_text = format!("{}", bin.ir);
    assert!(
        ir_text.contains("Shl"),
        "expected Mul * 8 to strength-reduce to Shl:\n{}",
        ir_text
    );
    assert!(
        !ir_text.contains("callee: \"mul_eight\""),
        "expected mul_eight to be inlined:\n{}",
        ir_text
    );

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_inl_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(40));
}

#[test]
fn e2e_generic_enum_maybe_i64_and_f64() {
    let src = r#"
    enum Maybe[T] {
        Nothing,
        Just(T),
    }

    fn unwrap_i64(m: Maybe[i64], fallback: i64) -> i64 {
        match m {
            Maybe.Just(v) => return v,
            Maybe.Nothing => return fallback,
        }
        return fallback
    }

    fn unwrap_f64(m: Maybe[f64], fallback: f64) -> f64 {
        match m {
            Maybe.Just(v) => return v,
            Maybe.Nothing => return fallback,
        }
        return fallback
    }

    fn main() -> i64 {
        let a: Maybe[i64] = Maybe[i64].Just(42)
        let b: Maybe[i64] = Maybe[i64].Nothing
        let c: Maybe[f64] = Maybe[f64].Just(2.5)
        let r1 = unwrap_i64(a, 0)
        let r2 = unwrap_i64(b, 7)
        let r3 = (unwrap_f64(c, 0.0) * 2.0) as i64
        return r1 + r2 + r3
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        ..Default::default()
    };
    let bin = compile_source(src, opts).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_gen_enum_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(54));
}

#[test]
fn negative_generic_enum_arity_mismatch_rejected() {
    let src = r#"
    enum Maybe[T] {
        Nothing,
        Just(T),
    }

    fn main() -> i64 {
        let a: Maybe[i64] = Maybe[i64, bool].Just(1)
        return 0
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        ..Default::default()
    };
    let err = match compile_source(src, opts) {
        Ok(_) => panic!("expected Z1006 arity mismatch"),
        Err(e) => e,
    };
    let has_z1006 = err.iter().any(|d| d.code == "Z1006");
    assert!(has_z1006, "expected Z1006 diagnostic, got: {:?}", err);
}

#[test]
fn e2e_generic_option_and_result_scalars() {
    let src = r#"
    fn safe_half(x: f64) -> Option[f64] {
        if x < 0.0 {
            return None
        }
        return Some(x / 2.0)
    }

    fn safe_div(a: f64, b: f64) -> Result[f64, i64] {
        if b == 0.0 {
            return Err(9)
        }
        return Ok(a / b)
    }

    fn chain_div(a: f64, b: f64) -> Result[i64, i64] {
        let q: f64 = safe_div(a, b)?
        return Ok((q * 2.0) as i64)
    }

    fn flag_opt(b: bool) -> Option[bool] {
        if b {
            return Some(true)
        }
        return None
    }

    fn main() -> i64 {
        let h1 = unwrap_or(safe_half(10.0), 0.0)
        let h2 = unwrap_or(safe_half(-4.0), 3.0)
        let d1 = unwrap_or(chain_div(12.0, 4.0), 0)
        let d2 = unwrap_or(chain_div(12.0, 0.0), 5)
        let f1 = unwrap_or(flag_opt(true), false)
        let f2 = is_some(safe_half(-1.0))
        let f3 = is_ok(safe_div(1.0, 1.0))
        var bonus = 0
        if f1 && !f2 && f3 {
            bonus = 1
        }
        return (h1 + h2) as i64 + d1 + d2 + bonus
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        ..Default::default()
    };
    let bin = compile_source(src, opts).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_gen_optres_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    // (5.0 + 3.0) + 6 + 5 + 1 = 20
    assert_eq!(out.status.code(), Some(20));
}

#[test]
fn negative_option_multiword_str_rejected() {
    let src = r#"
    fn main() -> i64 {
        let x: Option[str] = None
        return 0
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        ..Default::default()
    };
    let err = match compile_source(src, opts) {
        Ok(_) => panic!("expected Z0103 for Option[str]"),
        Err(e) => e,
    };
    assert!(
        err.iter().any(|d| d.code == "Z0103"),
        "expected Z0103, got: {:?}",
        err
    );
}

#[test]
fn e2e_unreachable_block_pruning() {
    let src = r#"
    fn main() -> i64 {
        if false {
            return 99
        }
        return 17
    }
    "#;
    let bin = compile_source(
        src,
        CompileOptions {
            check_overflow: true,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    let main_fn = bin.ir.funcs.iter().find(|f| f.name == "main").unwrap();
    let ir_text = format!("{}", bin.ir);
    assert!(
        !ir_text.contains("val: 99"),
        "expected unreachable branch with 99 to be pruned:\n{}",
        ir_text
    );
    assert!(
        main_fn.blocks.len() <= 3,
        "expected dead blocks pruned, got {}",
        main_fn.blocks.len()
    );

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_prune_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(17));
}

#[test]
fn e2e_bmi2_variable_and_imm_shifts() {
    let src = r#"
    fn dyn_shifts(x: i64, s: i64) -> i64 {
        let a = x << s
        let b = a >> 2
        return b
    }

    fn main() -> i64 {
        var s = 4
        if argc() > 99 {
            s = 3
        }
        // (3 << 4) >> 2 = 48 >> 2 = 12
        let r1 = dyn_shifts(3, s)
        // (-64) >> 3 = -8 -> 12 + (-8) = 4
        let neg = -64
        var s2 = 3
        if argc() > 99 {
            s2 = 2
        }
        let r2 = neg >> s2
        return r1 + r2 + 10
    }
    "#;
    let bin = compile_source(
        src,
        CompileOptions {
            check_overflow: false,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_bmi2_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(14));
}

#[test]
fn e2e_avx2_str_eq_all_lengths() {
    let src = r#"
    fn main() -> i64 {
        var score = 0
        // Empty
        if str_eq("", "") { score = score + 1 }
        // Short (<8)
        if str_eq("abc", "abc") { score = score + 2 }
        if !str_eq("abc", "abd") { score = score + 4 }
        // Medium (8..31)
        if str_eq("0123456789abcdef", "0123456789abcdef") { score = score + 8 }
        if !str_eq("0123456789abcdef", "0123456789abcdeX") { score = score + 16 }
        // Exact 32 bytes (1 AVX2 chunk)
        let a32 = "0123456789abcdef0123456789abcdef"
        let b32 = "0123456789abcdef0123456789abcdef"
        let c32 = "0123456789abcdef0123456789abcdeZ"
        if str_eq(a32, b32) { score = score + 32 }
        if !str_eq(a32, c32) { score = score + 64 }
        // >32 bytes (AVX2 loop + 8-byte + 1-byte scalar tail)
        let a45 = "0123456789abcdef0123456789abcdef_TAIL_1234567"
        let b45 = "0123456789abcdef0123456789abcdef_TAIL_1234567"
        let c45 = "0123456789abcdef0123456789abcdef_TAIL_123456X"
        if str_eq(a45, b45) { score = score + 1 }
        if !str_eq(a45, c45) { score = score + 2 }
        // Length mismatch
        if !str_eq("short", "longer_string") { score = score + 4 }
        return score
    }
    "#;
    let bin = compile_source(
        src,
        CompileOptions {
            check_overflow: true,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_avx2_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    // 1+2+4+8+16+32+64+1+2+4 = 134
    assert_eq!(out.status.code(), Some(134));
}

#[test]
fn sys_read_fd_reads_file_into_strbuf() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let data_path = env::temp_dir().join(format!("zev_read_fd_{}_{}.txt", std::process::id(), id));
    let expected = "hello from sys_read_fd!\n";
    fs::write(&data_path, expected).unwrap();
    let src = format!(
        r#"
    fn main() -> i64 {{
        region r {{
            let res = sys_open_read("{}")
            if !is_ok(res) {{ return 1 }}
            let fd = unwrap_or(res, -1)
            var buf = sbuf_new(r, 128)
            let rd = sys_read_fd(fd, mut buf)
            let _ = sys_close(fd)
            if !is_ok(rd) {{ return 2 }}
            let n = unwrap_or(rd, 0)
            if n != 24 {{ return 3 }}
            if !str_eq(sbuf_as_str(ref buf), "hello from sys_read_fd!\n") {{ return 4 }}
            return n
        }}
    }}
    "#,
        data_path.display()
    );
    let bin = compile_source(
        &src,
        CompileOptions {
            check_overflow: true,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    let path = env::temp_dir().join(format!("zev_read_fd_bin_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(&data_path);
    assert_eq!(out.status.code(), Some(24));
}

#[test]
fn selfhost_bootstrap_compiles_file_cli() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let compiler_path =
        env::temp_dir().join(format!("zev_selfhost_cli_{}_{}", std::process::id(), id));
    let input_path =
        env::temp_dir().join(format!("zev_selfhost_in_{}_{}.zev", std::process::id(), id));
    let output_path =
        env::temp_dir().join(format!("zev_selfhost_out_{}_{}", std::process::id(), id));

    let bootstrap_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(
        &bootstrap_path,
        CompileOptions {
            check_overflow: false,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    write_executable(&compiler_path, &bin.elf_bytes).unwrap();

    fs::write(
        &input_path,
        "fn fact(n: i64) -> i64 { if n <= 1 { return 1 } return n * fact(n - 1) }\nfn main() -> i64 { let f = fact(5) write_str(\"5! = \") print_i64(f) return f }\n",
    )
    .unwrap();

    let compile_out = Command::new(&compiler_path)
        .arg(&input_path)
        .arg(&output_path)
        .output()
        .unwrap();
    assert_eq!(
        compile_out.status.code(),
        Some(0),
        "bootstrap compiler failed: stdout={} stderr={}",
        String::from_utf8_lossy(&compile_out.stdout),
        String::from_utf8_lossy(&compile_out.stderr)
    );

    // chmod +x on output emitted by bootstrap
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&output_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&output_path, perms).unwrap();
    }

    let run_out = exec_with_retry(&output_path);
    let _ = fs::remove_file(&compiler_path);
    let _ = fs::remove_file(&input_path);
    let _ = fs::remove_file(&output_path);

    assert_eq!(String::from_utf8_lossy(&run_out.stdout), "5! = 120\n");
    assert_eq!(run_out.status.code(), Some(120));
}

#[test]
fn selfhost_bootstrap_for_elseif_and_six_params() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let compiler_path =
        env::temp_dir().join(format!("zev_selfhost_ext_{}_{}", std::process::id(), id));
    let input_path =
        env::temp_dir().join(format!("zev_selfhost_ext_in_{}_{}.zev", std::process::id(), id));
    let output_path =
        env::temp_dir().join(format!("zev_selfhost_ext_out_{}_{}", std::process::id(), id));

    let bootstrap_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(
        &bootstrap_path,
        CompileOptions {
            check_overflow: false,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    write_executable(&compiler_path, &bin.elf_bytes).unwrap();

    fs::write(
        &input_path,
        "fn sum6(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64) -> i64 { return a + b + c + d + e + f }\n\
         fn classify(x: i64) -> i64 { if x < 0 { return 1 } else if x == 0 { return 2 } else if x < 10 { return 3 } else { return 4 } }\n\
         fn main() -> i64 {\n\
             var s = 0\n\
             for i in 0..10 { if i == 5 { continue } if i == 8 { break } s = s + i }\n\
             let k = classify(0) * 10 + classify(5) + classify(99) + classify(-1)\n\
             let total = sum6(1, 2, 3, 4, 5, 6)\n\
             print_i64(s)\n\
             print_i64(k)\n\
             return total\n\
         }\n",
    )
    .unwrap();

    let compile_out = Command::new(&compiler_path)
        .arg(&input_path)
        .arg(&output_path)
        .output()
        .unwrap();
    assert_eq!(compile_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&output_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&output_path, perms).unwrap();
    }

    let run_out = exec_with_retry(&output_path);
    let _ = fs::remove_file(&compiler_path);
    let _ = fs::remove_file(&input_path);
    let _ = fs::remove_file(&output_path);

    // s = 0+1+2+3+4+6+7 = 23; k = 2*10 + 3 + 4 + 1 = 28; total = 1+2+3+4+5+6 = 21
    assert_eq!(String::from_utf8_lossy(&run_out.stdout), "23\n28\n");
    assert_eq!(run_out.status.code(), Some(21));
}
