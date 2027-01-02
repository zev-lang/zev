#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
#![allow(unused_imports)]

mod common;

use std::env;
use std::fs;
use std::process::Command;
use std::sync::atomic::Ordering;

use common::{COUNTER, exec_with_retry, run_zev, run_zev_output};
use zev::diag::{ErrorFormat, render_diagnostics};
use zev::elf::write_executable;
use zev::{CompileOptions, compile_source};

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
    write_executable(&path, &bin.bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert!(!out.status.success(), "expected overflow trap (SIGILL)");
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
    write_executable(&path, &bin.bytes).unwrap();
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
    write_executable(&path, &bin.bytes).unwrap();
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
    write_executable(&path, &bin.bytes).unwrap();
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
fn e2e_region_grows_past_1mib() {
    let src = r#"
    fn main() -> i64 {
        region big {
            var a = sbuf_new(big, 600000)
            var b = sbuf_new(big, 600000)
            var c = sbuf_new(big, 600000)
            var d = vec_new[i64](big, 200000)
            sbuf_push_byte(mut a, 11)
            sbuf_push_byte(mut b, 22)
            sbuf_push_byte(mut c, 33)
            vec_push(mut d, 4)
            let sa = sbuf_as_str(ref a)
            let sb = sbuf_as_str(ref b)
            let sc = sbuf_as_str(ref c)
            return (str_byte_at(sa, 0) as i64) + (str_byte_at(sb, 0) as i64) + (str_byte_at(sc, 0) as i64) + vec_get(ref d, 0)
        }
        return 0
    }
    "#;
    // 11 + 22 + 33 + 4 = 70 across linked mmap chunks (~3.4 MiB total)!
    assert_eq!(run_zev(src), 70);
}

#[test]
fn e2e_first_class_function_pointers() {
    let src = r#"
    fn double(x: i64) -> i64 {
        return x * 2
    }

    fn inc(x: i64) -> i64 {
        return x + 1
    }

    fn apply(f: fn(i64) -> i64, x: i64) -> i64 {
        return f(x)
    }

    fn main() -> i64 {
        let g: fn(i64) -> i64 = double
        let a = g(10)
        let b = apply(inc, a)
        let c = apply(double, b)
        return c
    }
    "#;
    // a = 20, b = 21, c = 42
    assert_eq!(run_zev(src), 42);
}

#[test]
fn e2e_vec_pop_clear_cap() {
    let src = r#"
    fn main() -> i64 {
        region r {
            var v = vec_new[i64](r, 8)
            let c = vec_cap(ref v)
            vec_push(mut v, 10)
            vec_push(mut v, 20)
            vec_push(mut v, 30)
            let a = vec_pop(mut v)
            let b = vec_pop(mut v)
            let len_after_pop = vec_len(ref v)
            vec_clear(mut v)
            let len_after_clear = vec_len(ref v)
            vec_push(mut v, 7)
            let d = vec_pop(mut v)
            return c + a + b + len_after_pop + len_after_clear + d
        }
        return 0
    }
    "#;
    // 8 + 30 + 20 + 1 + 0 + 7 = 66
    assert_eq!(run_zev(src), 66);
}

#[test]
fn negative_vec_pop_empty_traps() {
    let src = r#"
    fn main() -> i64 {
        region r {
            var v = vec_new[i64](r, 4)
            return vec_pop(mut v)
        }
        return 0
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_vec_pop_trap_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert!(!out.status.success(), "expected trap on empty vec_pop");
}

#[test]
fn e2e_vec_auto_grow() {
    let src = r#"
    fn main() -> i64 {
        region r {
            var v = vec_new[i64](r, 2)
            for i in 0..1000 {
                vec_push(mut v, i)
            }
            if vec_len(ref v) != 1000 {
                return 1
            }
            if vec_cap(ref v) < 1000 {
                return 2
            }
            var sum = 0
            for i in 0..1000 {
                sum = sum + vec_get(ref v, i)
            }
            // sum(0..1000) = 499500; 499500 % 256 = 60
            if sum != 499500 {
                return 3
            }
            return 42
        }
        return 0
    }
    "#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn e2e_for_in_vec_iteration() {
    let src = r#"
    fn main() -> i64 {
        region r {
            var nums = vec_new[i64](r, 4)
            vec_push(mut nums, 10)
            vec_push(mut nums, 20)
            vec_push(mut nums, 30)
            vec_push(mut nums, 40)
            var sum = 0
            for x in nums {
                if x == 20 {
                    continue
                }
                if x == 40 {
                    break
                }
                sum = sum + x
            }

            var words = vec_new[str](r, 2)
            vec_push(mut words, "zev")
            vec_push(mut words, "fast")
            var total_chars = 0
            for w in ref words {
                total_chars = total_chars + str_len(w)
            }
            // sum = 10 + 30 = 40; total_chars = 3 + 4 = 7 => 47
            return sum + total_chars
        }
        return 0
    }
    "#;
    assert_eq!(run_zev(src), 47);
}

#[test]
fn sbuf_auto_grows_past_initial_cap() {
    let src = r#"
fn main() -> i64 {
    region r {
        var b = sbuf_new(r, 4)
        sbuf_push_str(mut b, "hello ")
        sbuf_push_str(mut b, "world! ")
        for i in 0..100 {
            sbuf_push_byte(mut b, 65)
        }
        let s = sbuf_as_str(ref b)
        if str_len(s) != 113 {
            return 1
        }
        if str_byte_at(s, 0) != 104 || str_byte_at(s, 12) != 32 || str_byte_at(s, 112) != 65 {
            return 2
        }
        return 0
    }
    return 9
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn tcp_nonblock_and_poll_read_loopback() {
    let src = r#"
fn main() -> i64 {
    let port = 19847
    let lres = sys_tcp_listen(port)
    if !is_ok(lres) { return 1 }
    let lfd = unwrap_or(lres, -1)

    if !is_ok(sys_set_nonblock(lfd)) {
        sys_close(lfd)
        return 2
    }

    // Idle listener with timeout_ms=0 must return Ok(0) immediately.
    let p_idle = sys_poll_read(lfd, 0)
    if !is_ok(p_idle) || unwrap_or(p_idle, -1) != 0 {
        sys_close(lfd)
        return 3
    }

    // Connect a client to trigger readiness on the listener.
    let cres = sys_tcp_connect(port)
    if !is_ok(cres) {
        sys_close(lfd)
        return 4
    }
    let cfd = unwrap_or(cres, -1)

    // Listener should now report readable (Ok(1)).
    let p_ready = sys_poll_read(lfd, 100)
    if !is_ok(p_ready) || unwrap_or(p_ready, -1) != 1 {
        sys_close(cfd)
        sys_close(lfd)
        return 5
    }

    let ares = sys_tcp_accept(lfd)
    if !is_ok(ares) {
        sys_close(cfd)
        sys_close(lfd)
        return 6
    }
    let afd = unwrap_or(ares, -1)
    sys_close(afd)
    sys_close(cfd)
    sys_close(lfd)
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn epoll_event_loop_loopback() {
    let src = r#"
fn main() -> i64 {
    let port = 19848
    let eres = sys_epoll_create()
    if !is_ok(eres) { return 1 }
    let epfd = unwrap_or(eres, -1)

    let lres = sys_tcp_listen(port)
    if !is_ok(lres) {
        sys_close(epfd)
        return 2
    }
    let lfd = unwrap_or(lres, -1)
    sys_set_nonblock(lfd)

    // EPOLL_CTL_ADD = 1
    if !is_ok(sys_epoll_ctl(epfd, 1, lfd)) {
        sys_close(lfd)
        sys_close(epfd)
        return 3
    }

    // Idle epoll wait must time out returning Ok(-1).
    let w_idle = sys_epoll_wait_one(epfd, 0)
    if !is_ok(w_idle) || unwrap_or(w_idle, -99) != -1 {
        sys_close(lfd)
        sys_close(epfd)
        return 4
    }

    // Connect a client -> listener becomes ready -> epoll returns Ok(lfd).
    let cres = sys_tcp_connect(port)
    if !is_ok(cres) {
        sys_close(lfd)
        sys_close(epfd)
        return 5
    }
    let cfd = unwrap_or(cres, -1)

    let w_ready = sys_epoll_wait_one(epfd, 100)
    if !is_ok(w_ready) || unwrap_or(w_ready, -1) != lfd {
        sys_close(cfd)
        sys_close(lfd)
        sys_close(epfd)
        return 6
    }

    let ares = sys_tcp_accept(lfd)
    if !is_ok(ares) {
        sys_close(cfd)
        sys_close(lfd)
        sys_close(epfd)
        return 7
    }
    let afd = unwrap_or(ares, -1)
    sys_epoll_ctl(epfd, 1, afd)

    // Send data from client -> epoll returns Ok(afd).
    if !is_ok(sys_write_fd(cfd, "ping")) {
        sys_close(afd)
        sys_close(cfd)
        sys_close(lfd)
        sys_close(epfd)
        return 8
    }

    let w_data = sys_epoll_wait_one(epfd, 100)
    if !is_ok(w_data) || unwrap_or(w_data, -1) != afd {
        sys_close(afd)
        sys_close(cfd)
        sys_close(lfd)
        sys_close(epfd)
        return 9
    }

    sys_close(afd)
    sys_close(cfd)
    sys_close(lfd)
    sys_close(epfd)
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn sys_ev_unified_loopback() {
    let src = r#"
fn main() -> i64 {
    let port = 19849
    let eres = sys_ev_create()
    if !is_ok(eres) { return 1 }
    let evfd = unwrap_or(eres, -1)
    let lres = sys_tcp_listen(port)
    if !is_ok(lres) {
        sys_close(evfd)
        return 2
    }
    let lfd = unwrap_or(lres, -1)
    sys_set_nonblock(lfd)
    sys_ev_ctl(evfd, 1, lfd)
    let w_idle = sys_ev_wait_one(evfd, 0)
    if !is_ok(w_idle) || unwrap_or(w_idle, -99) != -1 {
        sys_close(lfd)
        sys_close(evfd)
        return 3
    }
    let cres = sys_tcp_connect(port)
    if !is_ok(cres) {
        sys_close(lfd)
        sys_close(evfd)
        return 4
    }
    let cfd = unwrap_or(cres, -1)
    let w_ready = sys_ev_wait_one(evfd, 100)
    if !is_ok(w_ready) || unwrap_or(w_ready, -1) != lfd {
        sys_close(cfd)
        sys_close(lfd)
        sys_close(evfd)
        return 5
    }
    sys_close(cfd)
    sys_close(lfd)
    sys_close(evfd)
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn sys_epoll_wait_batched_multiple_clients() {
    let src = r#"
fn main() -> i64 {
    let port = 19850
    let eres = sys_epoll_create()
    if !is_ok(eres) { return 1 }
    let epfd = unwrap_or(eres, -1)

    let lres = sys_tcp_listen(port)
    if !is_ok(lres) {
        sys_close(epfd)
        return 2
    }
    let lfd = unwrap_or(lres, -1)
    sys_set_nonblock(lfd)

    region r {
        // Start with cap=1 to exercise auto-grow inside sys_epoll_wait.
        var events = vec_new[i64](r, 1)

        // max_events <= 0 returns Ok(0) without touching out.
        let zres = sys_epoll_wait(epfd, mut events, 0, 10)
        if !is_ok(zres) || unwrap_or(zres, -1) != 0 || vec_len(ref events) != 0 {
            sys_close(lfd)
            sys_close(epfd)
            return 3
        }

        // Connect two clients and accept both before watching them together.
        let c1 = unwrap_or(sys_tcp_connect(port), -1)
        let c2 = unwrap_or(sys_tcp_connect(port), -1)
        if c1 < 0 || c2 < 0 {
            sys_close(lfd)
            sys_close(epfd)
            return 4
        }
        let a1 = unwrap_or(sys_tcp_accept(lfd), -1)
        let a2 = unwrap_or(sys_tcp_accept(lfd), -1)
        if a1 < 0 || a2 < 0 {
            sys_close(c1)
            sys_close(c2)
            sys_close(lfd)
            sys_close(epfd)
            return 5
        }
        sys_epoll_ctl(epfd, 1, a1)
        sys_epoll_ctl(epfd, 1, a2)

        // Idle wait must time out returning Ok(0).
        let idle = sys_epoll_wait(epfd, mut events, 16, 0)
        if !is_ok(idle) || unwrap_or(idle, -1) != 0 {
            sys_close(a1)
            sys_close(a2)
            sys_close(c1)
            sys_close(c2)
            sys_close(lfd)
            sys_close(epfd)
            return 6
        }

        // Make both accepted sockets readable at the same time.
        sys_write_fd(c1, "one")
        sys_write_fd(c2, "two")
        sys_sleep_ms(5)

        let wres = sys_epoll_wait(epfd, mut events, 16, 100)
        let count = unwrap_or(wres, -1)
        if !is_ok(wres) || count != 2 || vec_len(ref events) != 2 {
            sys_close(a1)
            sys_close(a2)
            sys_close(c1)
            sys_close(c2)
            sys_close(lfd)
            sys_close(epfd)
            return 7
        }
        let f0 = vec_get(ref events, 0)
        let f1 = vec_get(ref events, 1)
        let seen_both = (f0 == a1 && f1 == a2) || (f0 == a2 && f1 == a1)
        if !seen_both {
            sys_close(a1)
            sys_close(a2)
            sys_close(c1)
            sys_close(c2)
            sys_close(lfd)
            sys_close(epfd)
            return 8
        }

        // Also test unified alias sys_ev_wait after vec_clear.
        vec_clear(mut events)
        let wres2 = sys_ev_wait(epfd, mut events, 16, 100)
        if !is_ok(wres2) || unwrap_or(wres2, -1) != 2 || vec_len(ref events) != 2 {
            sys_close(a1)
            sys_close(a2)
            sys_close(c1)
            sys_close(c2)
            sys_close(lfd)
            sys_close(epfd)
            return 9
        }

        sys_close(a1)
        sys_close(a2)
        sys_close(c1)
        sys_close(c2)
    }

    sys_close(lfd)
    sys_close(epfd)
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn sys_thread_spawn_and_join_parallel() {
    let src = r#"
fn worker(id: i64) -> i64 {
    region r {
        var v = vec_new[i64](r, 4)
        vec_push(mut v, id * 10)
        vec_push(mut v, id * 5)
        sys_sleep_ms(5)
        return vec_get(ref v, 0) + vec_get(ref v, 1)
    }
    return -1
}

fn main() -> i64 {
    // Joining null handle must fail with Err(EINVAL=22).
    let bad = sys_thread_join(0)
    if is_ok(bad) {
        return 1
    }

    let t1 = sys_thread_spawn(worker, 1)
    let t2 = sys_thread_spawn(worker, 2)
    let t3 = sys_thread_spawn(worker, 3)
    let t4 = sys_thread_spawn(worker, 4)
    if !is_ok(t1) || !is_ok(t2) || !is_ok(t3) || !is_ok(t4) {
        return 2
    }

    let r1 = sys_thread_join(unwrap_or(t1, 0))
    let r2 = sys_thread_join(unwrap_or(t2, 0))
    let r3 = sys_thread_join(unwrap_or(t3, 0))
    let r4 = sys_thread_join(unwrap_or(t4, 0))
    if !is_ok(r1) || !is_ok(r2) || !is_ok(r3) || !is_ok(r4) {
        return 3
    }

    let sum = unwrap_or(r1, 0) + unwrap_or(r2, 0) + unwrap_or(r3, 0) + unwrap_or(r4, 0)
    // (15 + 30 + 45 + 60) = 150
    if sum != 150 {
        return 4
    }
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn sys_atomic_multi_thread_counter_and_cas() {
    let src = r#"
fn bump(counter: i64) -> i64 {
    var i = 0
    while i < 10000 {
        sys_atomic_add(counter, 1)
        i = i + 1
    }
    return 0
}

fn main() -> i64 {
    let ares = sys_atomic_new(0)
    if !is_ok(ares) {
        return 1
    }
    let counter = unwrap_or(ares, 0)

    let t1 = sys_thread_spawn(bump, counter)
    let t2 = sys_thread_spawn(bump, counter)
    let t3 = sys_thread_spawn(bump, counter)
    let t4 = sys_thread_spawn(bump, counter)
    if !is_ok(t1) || !is_ok(t2) || !is_ok(t3) || !is_ok(t4) {
        sys_atomic_free(counter)
        return 2
    }

    sys_thread_join(unwrap_or(t1, 0))
    sys_thread_join(unwrap_or(t2, 0))
    sys_thread_join(unwrap_or(t3, 0))
    sys_thread_join(unwrap_or(t4, 0))

    let final_val = sys_atomic_load(counter)
    if final_val != 40000 {
        sys_atomic_free(counter)
        return 3
    }

    // CAS mismatch leaves value unchanged, returns old value (40000).
    let prev_miss = sys_atomic_cas(counter, 123, 999)
    if prev_miss != 40000 || sys_atomic_load(counter) != 40000 {
        sys_atomic_free(counter)
        return 4
    }

    // CAS match updates value to 999, returns old value (40000).
    let prev_hit = sys_atomic_cas(counter, 40000, 999)
    if prev_hit != 40000 || sys_atomic_load(counter) != 999 {
        sys_atomic_free(counter)
        return 5
    }

    if sys_atomic_free(counter) != 0 {
        return 6
    }
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn u64_logical_right_shift_imm_and_var() {
    let src = r#"
fn shr_var(x: u64, n: u64) -> u64 {
    return x >> n
}
fn main() -> i64 {
    let neg_one = -1
    let u = neg_one as u64
    // Immediate logical shift: 0xffffffffffffffff >> 1 == 0x7fffffffffffffff (> 0)
    let imm_res = (u >> (1 as u64)) as i64
    if imm_res <= 0 {
        return 1
    }
    // Variable logical shift: 0xffffffffffffffff >> 63 == 1
    let var_res = shr_var(u, 63 as u64) as i64
    if var_res != 1 {
        return 2
    }
    // Signed i64 shift must stay arithmetic: -1 >> 1 == -1
    if (neg_one >> 1) != -1 {
        return 3
    }
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn extern_c_with_region_and_env_get_aligned() {
    use std::fs;
    use std::process::Command;

    let pid = std::process::id();
    let c_src = std::env::temp_dir().join(format!("zev_align_c_{}.c", pid));
    let c_obj = std::env::temp_dir().join(format!("zev_align_c_{}.o", pid));
    let z_obj = std::env::temp_dir().join(format!("zev_align_z_{}.o", pid));
    let out_bin = std::env::temp_dir().join(format!("zev_align_bin_{}", pid));

    // Check SysV ABI 16-byte stack alignment at function entry (rsp % 16 == 8 after call).
    fs::write(
        &c_src,
        r#"#include <stdint.h>
long check_rsp_align(long a, long b) {
    uintptr_t rsp;
    __asm__ volatile("mov %%rsp, %0" : "=r"(rsp));
    // SysV AMD64 ABI requires rsp % 16 == 8 at function entry (right after `call` pushed return addr).
    if ((rsp & 15) != 8) return -1;
    return a + b;
}
"#,
    )
    .unwrap();
    let cc_c = Command::new("cc")
        .args(["-c", "-O2"])
        .arg(&c_src)
        .arg("-o")
        .arg(&c_obj)
        .status()
        .expect("cc must be available");
    assert!(cc_c.success());

    let src = r#"
extern "C" fn check_rsp_align(a: i64, b: i64) -> i64

fn main() -> i64 {
    region r {
        var v = vec_new[i64](r, 8)
        vec_push(mut v, 19)
        vec_push(mut v, 23)
        // Object-mode sys_env_get reads libc's real `environ` via R_X86_64_GOTPCREL.
        let env = sys_env_get("ZEV_TEST_ENV")
        match env {
            Some(val) => {
                if !str_eq(val, "hello_environ") {
                    return 3
                }
            }
            None => return 2,
        }
        let sum = check_rsp_align(vec_get(ref v, 0), vec_get(ref v, 1))
        if sum != 42 {
            return 4
        }
    }
    return 0
}
"#;
    let bin = zev::compile_source(src, zev::CompileOptions::default()).unwrap();
    assert!(bin.is_object);
    fs::write(&z_obj, &bin.bytes).unwrap();
    let link = Command::new("cc")
        .arg("-no-pie")
        .arg(&z_obj)
        .arg(&c_obj)
        .arg("-o")
        .arg(&out_bin)
        .status()
        .expect("cc link failed");
    assert!(link.success());
    let rc = Command::new(&out_bin)
        .env("ZEV_TEST_ENV", "hello_environ")
        .status()
        .unwrap()
        .code()
        .unwrap_or(-1);
    let _ = fs::remove_file(&c_src);
    let _ = fs::remove_file(&c_obj);
    let _ = fs::remove_file(&z_obj);
    let _ = fs::remove_file(&out_bin);
    assert_eq!(rc, 0);
}

#[test]
fn match_shorthand_ok_err_some_none() {
    let src = r#"
fn safe_div(a: i64, b: i64) -> Result[i64, i64] {
    if b == 0 {
        return Err(22)
    }
    return Ok(a / b)
}

fn find_pos(x: i64) -> Option[i64] {
    if x > 0 {
        return Some(x)
    }
    return None
}

fn main() -> i64 {
    match safe_div(84, 2) {
        Ok(v) => {
            if v != 42 { return 1 }
        }
        Err(_e) => { return 2 }
    }
    match safe_div(10, 0) {
        Ok(_v) => { return 3 }
        Err(e) => {
            if e != 22 { return 4 }
        }
    }
    match find_pos(7) {
        Some(v) => {
            if v != 7 { return 5 }
        }
        None => { return 6 }
    }
    match find_pos(-3) {
        Some(_v) => { return 7 }
        None => {}
    }
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn extern_c_calls_compiled_c_object() {
    use std::fs;
    use std::process::Command;

    let pid = std::process::id();
    let c_src = std::env::temp_dir().join(format!("zev_ffi_test_{}.c", pid));
    let c_obj = std::env::temp_dir().join(format!("zev_ffi_c_{}.o", pid));
    let z_obj = std::env::temp_dir().join(format!("zev_ffi_z_{}.o", pid));
    let out_bin = std::env::temp_dir().join(format!("zev_ffi_bin_{}", pid));

    fs::write(
        &c_src,
        "long c_add_mul(long a, long b, long c) { return (a + b) * c; }\n",
    )
    .unwrap();
    let cc_c = Command::new("cc")
        .args(["-c", "-O2"])
        .arg(&c_src)
        .arg("-o")
        .arg(&c_obj)
        .status()
        .expect("cc must be available");
    assert!(cc_c.success());

    let src = r#"
extern "C" fn c_add_mul(a: i64, b: i64, c: i64) -> i64

fn main() -> i64 {
    return c_add_mul(10, 11, 2)
}
"#;
    let bin = zev::compile_source(src, zev::CompileOptions::default()).unwrap();
    assert!(bin.is_object);
    fs::write(&z_obj, &bin.bytes).unwrap();

    let link = Command::new("cc")
        .arg("-no-pie")
        .arg(&z_obj)
        .arg(&c_obj)
        .arg("-o")
        .arg(&out_bin)
        .status()
        .expect("cc linker must succeed");
    assert!(link.success());

    let run = Command::new(&out_bin).status().unwrap();
    let _ = fs::remove_file(&c_src);
    let _ = fs::remove_file(&c_obj);
    let _ = fs::remove_file(&z_obj);
    let _ = fs::remove_file(&out_bin);
    assert_eq!(run.code(), Some(42));
}

#[test]
fn option_str_and_unwrap_or_e2e() {
    let src = r#"
fn maybe_name(flag: bool) -> Option[str] {
    if flag {
        return Some("zev")
    }
    return None
}

fn len_of_opt(o: Option[str]) -> i64 {
    match o {
        Option.Some(s) => {
            return str_len(s)
        }
        Option.None => {
            return 0
        }
    }
}

fn main() -> i64 {
    let a = maybe_name(true)
    let b = maybe_name(false)
    let s1 = unwrap_or(a, "fallback")
    let s2 = unwrap_or(b, "fallback")
    var score = 0
    if is_some(a) {
        score = score + 10
    }
    if !is_some(b) {
        score = score + 10
    }
    if str_eq(s1, "zev") {
        score = score + 10
    }
    if str_eq(s2, "fallback") {
        score = score + 9
    }
    score = score + len_of_opt(a)
    score = score + len_of_opt(b)
    return score
}
"#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn result_str_both_directions_e2e() {
    let src = r#"
fn parse_ok(flag: bool) -> Result[str, i64] {
    if flag {
        return Ok("hello")
    }
    return Err(7)
}

fn parse_err_str(flag: bool) -> Result[i64, str] {
    if flag {
        return Ok(20)
    }
    return Err("boom")
}

fn main() -> i64 {
    var total = 0
    let r1 = parse_ok(true)
    match r1 {
        Result.Ok(s) => {
            total = total + str_len(s)
        }
        Result.Err(e) => {
            total = total + e
        }
    }
    let r2 = parse_ok(false)
    match r2 {
        Result.Ok(s) => {
            total = total + str_len(s)
        }
        Result.Err(e) => {
            total = total + e
        }
    }
    let r3 = parse_err_str(true)
    match r3 {
        Result.Ok(v) => {
            total = total + v
        }
        Result.Err(msg) => {
            total = total + str_len(msg)
        }
    }
    let r4 = parse_err_str(false)
    match r4 {
        Result.Ok(v) => {
            total = total + v
        }
        Result.Err(msg) => {
            if str_eq(msg, "boom") {
                total = total + 10
            }
        }
    }
    // 5 + 7 + 20 + 10 = 42
    return total
}
"#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn option_struct_sret_e2e() {
    let src = r#"
struct Point { x: i64, y: i64 }

fn make_point(flag: bool) -> Option[Point] {
    if flag {
        let p = Point { x: 18, y: 24 }
        return Some(p)
    }
    return None
}

fn main() -> i64 {
    let a = make_point(true)
    let b = make_point(false)
    if is_some(b) {
        return 1
    }
    if !is_some(a) {
        return 2
    }
    match a {
        Option.Some(p) => {
            return p.x + p.y
        }
        Option.None => {
            return 3
        }
    }
}
"#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn result_struct_sret_e2e() {
    let src = r#"
struct Pair { a: i64, b: i64 }

fn compute(flag: bool) -> Result[Pair, str] {
    if flag {
        let p = Pair { a: 19, b: 13 }
        return Ok(p)
    }
    return Err("failed")
}

fn main() -> i64 {
    var total = 0
    let r1 = compute(true)
    match r1 {
        Result.Ok(p) => {
            total = total + p.a + p.b
        }
        Result.Err(msg) => {
            total = total + str_len(msg)
        }
    }
    let r2 = compute(false)
    match r2 {
        Result.Ok(p) => {
            total = total + p.a + p.b
        }
        Result.Err(msg) => {
            if str_eq(msg, "failed") {
                total = total + 10
            }
        }
    }
    // 19 + 13 + 10 = 42
    return total
}
"#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn sys_spawn_e2e() {
    let src = r#"
fn main() -> i64 {
    let r = sys_spawn("exit 42")
    if !is_ok(r) {
        return 1
    }
    return unwrap_or(r, 2)
}
"#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn sys_env_get_e2e() {
    let src = r#"
fn main() -> i64 {
    let p = sys_env_get("PATH")
    if !is_some(p) {
        return 1
    }
    let pv = unwrap_or(p, "")
    if str_len(pv) == 0 {
        return 2
    }
    let miss = sys_env_get("ZEV_DEFINITELY_MISSING_ENV_VAR_999")
    if is_some(miss) {
        return 3
    }
    let mv = unwrap_or(miss, "default")
    if !str_eq(mv, "default") {
        return 4
    }
    return 42
}
"#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn str_reassign_in_branch_e2e() {
    let src = r#"
fn pick(flag: bool) -> str {
    var s = "short"
    if flag {
        s = "much longer replacement"
    }
    return s
}

fn main() -> i64 {
    let a = pick(true)
    let b = pick(false)
    if !str_eq(a, "much longer replacement") {
        return 1
    }
    if str_len(a) != 23 {
        return 2
    }
    if !str_eq(b, "short") {
        return 3
    }
    return 42
}
"#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn if_expression_scalar_and_str_e2e() {
    let src = r#"
fn classify(n: i64) -> i64 {
    return if n < 0 { 1 } else if n == 0 { 2 } else { 3 }
}

fn main() -> i64 {
    let x = if 5 > 3 { 40 } else { 0 }
    let bonus = if false { 100 } else { 2 }
    if classify(-1) != 1 {
        return 1
    }
    if classify(0) != 2 {
        return 2
    }
    if classify(9) != 3 {
        return 3
    }
    let label = if x > 10 { "big" } else { "small" }
    if !str_eq(label, "big") {
        return 4
    }
    let label2 = if x < 10 { "big" } else { "small" }
    if !str_eq(label2, "small") {
        return 5
    }
    return x + bonus
}
"#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn e2e_main_returning_result() {
    let ok_src = r#"
fn step(ok: bool) -> Result[i64, i64] {
    if ok { return Ok(42) }
    return Err(7)
}

fn main() -> Result[i64, i64] {
    let v = step(true)?
    return Ok(v)
}
"#;
    assert_eq!(run_zev(ok_src), 42);

    let err_src = r#"
fn step(ok: bool) -> Result[i64, i64] {
    if ok { return Ok(0) }
    return Err(7)
}

fn main() -> Result[i64, i64] {
    let _ = step(false)?
    return Ok(0)
}
"#;
    assert_eq!(run_zev(err_src), 7);

    let err_zero_src = r#"
fn main() -> Result[i64, i64] {
    return Err(0)
}
"#;
    assert_eq!(run_zev(err_zero_src), 1);
}

#[test]
fn e2e_char_literals_and_match() {
    let src = r#"
fn classify(b: i64) -> i64 {
    match b {
        'a' => { return 1 }
        '\n' => { return 2 }
        '\'' => { return 3 }
        '\x41' => { return 4 }
        _ => { return 0 }
    }
}

fn main() -> i64 {
    if classify('a') != 1 { return 10 }
    if classify('\n') != 2 { return 11 }
    if classify('\'') != 3 { return 12 }
    if classify('A') != 4 { return 13 }
    if "hi!".byte_at(2) != '!' { return 14 }
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn z1004_help_hints_for_renamed_helpers() {
    let src = r#"
fn main() -> i64 {
    let _ = str_trim(" hi ")
    return 0
}
"#;
    let err = compile_source(src, CompileOptions::default())
        .err()
        .unwrap();
    let d = err.iter().find(|d| d.code == "Z1004").expect("Z1004");
    assert_eq!(
        d.help.as_deref(),
        Some("use `s.trim()` from `std.str` instead")
    );
}
