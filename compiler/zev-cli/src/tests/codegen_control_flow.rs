use super::*;

#[test]
fn llvm_ir_trims_unused_runtime_decls() {
    let prog = parse_ok("fn main() -> i32 { return 42 }\n");
    let ll_src = zev_codegen::emit_llvm_ir(&prog).expect("emit_llvm_ir failed");
    assert!(!ll_src.contains("@zev_tcp_bind"));
    assert!(!ll_src.contains("@zev_scope_new"));
    assert!(!ll_src.contains("@zev_file_open"));
}

#[test]
fn llvm_slice_bounds_check_aborts_on_oob() {
    let src = r#"
    fn main() {
        region r = Arena.new(1024) {
            var s = r.alloc<i32>(3)
            s[0] = 1
            let _ = s[5]
        }
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_oob_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("oob build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(!out.status.success(), "expected OOB slice access to abort");
}

#[test]
fn llvm_tuple_match_patterns() {
    let src = r#"
    use std.io
use std.vec

    enum Flag {
        On
        Off
    }

    fn main() {
        let pair = (Flag.On, (10, 32))
        let res = match pair {
            (Flag.Off, (a, b)) => a - b,
            (Flag.On, (a, b)) => a + b,
        }
        io.println(res)
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_tuple_match_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("tuple match build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
}

#[test]
fn llvm_debug_overflow_aborts() {
    let src = r#"
    fn bump(x: i32) -> i32 {
        return x + 1
    }
    fn main() {
        let _ = bump(2147483647)
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_ov_{}", std::process::id()));
    let opts = zev_codegen::BuildOptions {
        debug: true,
        ..Default::default()
    };
    zev_codegen::compile_with_options(&prog, &bin, &opts).expect("debug overflow build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(!out.status.success(), "expected i32 overflow in --debug to abort");
}

#[test]
fn llvm_as_bytes_subslice_and_range_oob_aborts() {
    let ok_src = r#"
    use std.io
use std.vec

    fn main() {
        let s = "hello-zev".as_bytes()
        let sub = s[6..9]
        if sub == "zev" {
            io.println("slice_ok")
        }
    }
    "#;
    let prog = parse_ok(ok_src);
    let diags = check_program("as_bytes_ok.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");
    let bin = std::env::temp_dir().join(format!("zev_as_bytes_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("as_bytes build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "slice_ok");

    let oob_src = r#"
    fn main() {
        let s = "abc".as_bytes()
        let _ = s[1..10]
    }
    "#;
    let oob_prog = parse_ok(oob_src);
    let oob_bin = std::env::temp_dir().join(format!("zev_range_oob_{}", std::process::id()));
    compile_to_native(&oob_prog, &oob_bin, false).expect("range oob build failed");
    let oob_out = Command::new(&oob_bin).output().unwrap();
    let _ = fs::remove_file(&oob_bin);
    assert!(!oob_out.status.success(), "expected OOB range slice to abort");
}

#[test]
fn llvm_defer_lifo_and_try_cleanup() {
    let src = r#"
    use std.io
use std.vec

    fn step(fail_it: bool) -> i32 ! i32 {
        defer io.println("d1")
        defer io.println("d2")
        if fail_it {
            return err(99)
        }
        return ok(1)
    }

    fn main() {
        defer io.println("main_done")
        match step(true) {
            ok(v) => io.println(v),
            err(e) => io.println(e),
        }
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_defer_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("defer build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(
        super::norm_stdout(&out.stdout),
        "d2\nd1\n99\nmain_done"
    );
}

#[test]
fn llvm_big_struct_in_error_union_and_enum_and_closure() {
    let src = r#"
    use std.io
use std.vec

    struct Big { a: i64, b: i64, c: i64, d: i64 }

    fn make_big() -> Big ! i32 {
        return ok(Big { a: 10, b: 20, c: 30, d: 40 })
    }

    fn main() {
        let b = make_big()
        match b {
            ok(v) => {
                let f = || -> i64 { return v.a + v.b + v.c + v.d }
                io.println(f())
            }
            err(e) => io.println(e),
        }
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_big_struct_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("big struct build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success(), "process exited with {:?}", out.status);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "100");
}

#[test]
fn llvm_defer_runs_on_try_propagation_and_break() {
    let src = r#"
    use std.io
use std.vec

    fn inner_fail() -> i32 ! i32 {
        return err(7)
    }

    fn outer() -> i32 ! i32 {
        defer io.println("outer_defer")
        let v = inner_fail()?
        return ok(v)
    }

    fn main() {
        var i = 0
        while i < 1 {
            defer io.println("loop_defer")
            i += 1
            break
        }
        match outer() {
            ok(v) => io.println(v),
            err(e) => io.println(e),
        }
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_try_defer_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("try/defer build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(
        super::norm_stdout(&out.stdout),
        "loop_defer\nouter_defer\n7"
    );
}

#[test]
fn llvm_logical_and_or_short_circuits() {
    let src = r#"
    use std.io
use std.vec

    fn boom() -> bool {
        io.println("BOOM")
        return true
    }

    fn main() {
        let a = false and boom()
        let b = true or boom()
        if a or not b {
            io.println("BAD")
        } else {
            io.println("OK")
        }
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_short_circuit_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("short circuit build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "OK");
}

#[test]
fn builds_and_runs_checked_saturating_try_cast_and_channel_iter() {
    let src = r#"
    use std.io
use std.vec
    use std.sync.Channel

    fn main() -> () ! CastError {
        let big: u8 = 250_u8
        assert(big.saturating_add(20_u8) == 255_u8)
        match big.checked_add(20_u8) {
            Some(_) => assert(false)
            None => {}
        }
        match big.checked_add(1_u8) {
            Some(v) => assert(v == 251)
            None => assert(false)
        }
        let ok_u8 = try_cast<u8>(42)?
        assert(ok_u8 == 42_u8)
        let ch = Channel<i32>.new(4)
        assert(ch.try_send(10))
        assert(ch.try_send(20))
        ch.close()
        var sum: i32 = 0
        for msg in ch {
            sum += msg
        }
        assert(sum == 30)
        io.println("ALL_OK")
    }
    "#;
    let prog = parse_ok(src);
    let diags = zev_sema::check_program("checked_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {:?}", diags);
    let bin = std::env::temp_dir().join(format!("zev_checked_test_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("checked_test build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ALL_OK");
}

#[test]
fn drop_move_elision_avoids_double_drop() {
    let src = r#"
    struct ErrVal {
        code: i32
    }

    struct Tracked {
        id: i32
    }

    impl Tracked {
        pub fn drop(mut self) {
            if self.id == 1 {
                io.println("DROP1")
            } else if self.id == 2 {
                io.println("DROP2")
            } else {
                io.println("DROP3")
            }
        }
    }

    struct Wrapper {
        inner: Tracked
    }

    fn make_ok(flag: bool) -> Tracked ! ErrVal {
        let t1 = Tracked { id: 1 }
        if flag {
            return ok(t1)
        }
        let t2 = Tracked { id: 2 }
        return ok(t2)
    }

    fn make_wrapped() -> Wrapper {
        let t3 = Tracked { id: 3 }
        return Wrapper { inner: t3 }
    }

    fn main() -> () ! ErrVal {
        let a = make_ok(true)?
        let b = make_ok(false)?
        let w = make_wrapped()
        io.println("DONE")
    }
    "#;
    let prog = parse_ok(src);
    let diags = zev_sema::check_program("drop_move_elision_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {:?}", diags);
    let bin = std::env::temp_dir().join(format!("zev_drop_elision_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("drop move elision build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    // make_ok(false) drops t1 (DROP1) before returning t2; then DONE; then w (DROP3), b (DROP2), and a (DROP1) in reverse order.
    // Crucially, neither t1 (when flag=true), t2, nor t3 is double-dropped inside make_ok / make_wrapped.
    assert_eq!(lines, vec!["DROP1", "DONE", "DROP3", "DROP2", "DROP1"]);
}

#[test]
fn builds_and_runs_if_and_block_expressions() {
    let src = r#"
    struct ErrVal {
        code: i32
    }

    fn classify(n: i32) -> i32 {
        let res = if n < 0 {
            -1
        } else if n == 0 {
            0
        } else {
            let doubled = n * 2
            doubled + 1
        }
        return res
    }

    fn check_early(flag: bool) -> i32 ! ErrVal {
        let v = if flag {
            return ok(99)
        } else {
            7
        }
        return ok(v + 1)
    }

    fn main() -> () ! ErrVal {
        let a = classify(-5)
        let b = classify(0)
        let c = classify(4)
        let d = {
            let base = 10
            base * 3 + 2
        }
        let e = check_early(true)?
        let f = check_early(false)?
        assert(a == -1)
        assert(b == 0)
        assert(c == 9)
        assert(d == 32)
        assert(e == 99)
        assert(f == 8)
        io.println("IF_BLOCK_OK")
    }
    "#;
    let prog = parse_ok(src);
    let formatted = zev_syntax::fmt::format_program(&prog);
    let _reparsed = parse_ok(&formatted);
    let diags = zev_sema::check_program("if_block_expr_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {:?}", diags);
    let bin = std::env::temp_dir().join(format!("zev_if_block_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("if/block expr build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "IF_BLOCK_OK");
}

#[test]
fn builds_and_runs_formal_impl_drop_for_type() {
    let src = r#"
    struct Guard {
        tag: str
    }

    impl Drop for Guard {
        pub fn drop(mut self) {
            io.println(self.tag)
        }
    }

    fn main() {
        let g = Guard { tag: "GUARD_DROPPED" }
        io.println("BODY")
    }
    "#;
    let prog = parse_ok(src);
    let diags = zev_sema::check_program("formal_drop_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {:?}", diags);
    let bin = std::env::temp_dir().join(format!("zev_formal_drop_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("formal drop build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines, vec!["BODY", "GUARD_DROPPED"]);
}

#[test]
fn builds_and_runs_fstring_interpolation() {
    let src = r#"
    fn main() {
        let name = "Zev"
        let age: i32 = 2
        let u: u64 = 42_u64
        let ok_flag = true
        let ratio = 1.5
        let msg = f"hi {name}, v={age}, u={u}, ok={ok_flag}, r={ratio}, {{raw}}"
        io.println(msg)
    }
    "#;
    let prog = parse_ok(src);
    let formatted = zev_syntax::fmt::format_program(&prog);
    let _reparsed = parse_ok(&formatted);
    let diags = zev_sema::check_program("fstring_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {:?}", diags);
    let bin = std::env::temp_dir().join(format!("zev_fstring_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("fstring build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(
        super::norm_stdout(&out.stdout),
        "hi Zev, v=2, u=42, ok=true, r=1.5, {raw}"
    );
}

#[test]
fn builds_and_runs_const_fn_ctfe() {
    let src = r#"
    const fn factorial(n: i64) -> i64 {
        var acc: i64 = 1
        var i: i64 = 2
        while i <= n {
            acc *= i
            i += 1
        }
        return acc
    }

    const fn double(x: i64) -> i64 {
        return x * 2
    }

    const FACT5: i64 = factorial(5)
    const SIZE = double(2)

    fn main() {
        let arr: [i64; double(2)] = [10, 20, 30, 40]
        assert(FACT5 == 120)
        assert(SIZE == 4)
        assert(arr[3] == 40)
        io.println(FACT5 + arr[2])
    }
    "#;
    let prog = parse_ok(src);
    let formatted = zev_syntax::fmt::format_program(&prog);
    assert!(formatted.contains("const fn factorial"));
    let _reparsed = parse_ok(&formatted);
    let diags = zev_sema::check_program("ctfe_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {:?}", diags);
    let bin = std::env::temp_dir().join(format!("zev_ctfe_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("ctfe build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "150");
}

#[test]
fn builds_and_runs_nested_generics() {
    let src = r#"
    struct Pair<T> {
        first: T
        second: T
    }

    struct Wrapper<T> {
        item: T
    }

    impl Wrapper<T> {
        pub fn new(val: T) -> Self {
            return Wrapper<T> { item: val }
        }
        pub fn get(self) -> T {
            return self.item
        }
    }

    fn wrap_opt(flag: bool, p: Pair<i32>) -> Option<Pair<i32>> {
        if flag {
            return Some(p)
        }
        return None
    }

    fn main() {
        let p = Pair<i32> { first: 11, second: 31 }
        let w = Wrapper<Pair<i32>>.new(p)
        let got = w.get()
        assert(got.first + got.second == 42)

        let p2 = Pair<i32> { first: 5, second: 7 }
        match wrap_opt(true, p2) {
            Some(v) => { assert(v.first + v.second == 12) },
            None => { assert(false) },
        }
        io.println("NESTED_GEN_OK")
    }
    "#;
    let prog = parse_ok(src);
    let diags = zev_sema::check_program("nested_gen_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {:?}", diags);
    let bin = std::env::temp_dir().join(format!("zev_nested_gen_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("nested generics build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "NESTED_GEN_OK");
}

#[test]
fn unchecked_fn_omits_slice_oob_traps_in_ir() {
    let src = r#"
    @unchecked
    fn sum_unchecked(s: Slice<i32>) -> i32 {
        return s[0] + s[1]
    }

    fn main() {
        io.println(0)
    }
    "#;
    let prog = parse_ok(src);
    let ir = zev_codegen::emit_llvm_ir_for_target(&prog, "unchecked.zev", false, None)
        .expect("emit ir failed");
    assert!(!ir.contains("slice_oob"), "expected no slice_oob in @unchecked fn:\n{ir}");
}

#[test]
fn release_wrapping_float_neg_u32_zext_u64_lit_try_cast_and_inclusive_max_loop() {
    let src = r#"
    fn add_one(x: i32) -> i32 {
        return x + 1
    }
    fn neg_i32(x: i32) -> i32 {
        return -x
    }
    fn neg_f64(x: f64) -> f64 {
        return -x
    }
    fn widen_u32(x: u32) -> u64 {
        return x as u64
    }
    fn cast_u8_or(x: f64, fallback: i32) -> i32 {
        match try_cast<u8>(x) {
            ok(v) => return v as i32
            err(_) => return fallback
        }
    }
    fn main() {
        io.println(add_one(2147483647))
        io.println(neg_i32(-2147483647 - 1))
        io.println(neg_f64(3.5))
        let max_u32: u32 = 4294967295
        io.println(widen_u32(max_u32))
        let big_u64: u64 = 10000000000000000000
        io.println(big_u64)

        let a = cast_u8_or(42.9, -1)
        let b = cast_u8_or(300.0, -2)
        let c = cast_u8_or(-1.0, -3)
        let nan = 0.0 / 0.0
        let d = cast_u8_or(nan, -4)
        io.println(a)
        io.println(b)
        io.println(c)
        io.println(d)

        var count: i32 = 0
        for i in 2147483647..=2147483647 {
            let _ = i
            count = count + 1
        }
        io.println(count)
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_rel_arith_{}", std::process::id()));
    let opts = zev_codegen::BuildOptions {
        release: true,
        ..Default::default()
    };
    zev_codegen::compile_with_options(&prog, &bin, &opts).expect("release build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(
        out.status.success(),
        "binary failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        vec![
            "-2147483648",
            "-2147483648",
            "-3.5",
            "4294967295",
            "10000000000000000000",
            "42",
            "-2",
            "-3",
            "-4",
            "1",
        ]
    );
}

#[test]
fn loop_break_continue_region_defer_drop_reassign_and_shadowing() {
    let src = r#"
    use std.io
use std.vec

    struct Tag { id: i32 }
    impl Drop for Tag {
        fn drop(mut self) {
            io.println(f"drop:{self.id}")
        }
    }

    fn main() {
        let outer = Tag { id: 100 }
        var step: i32 = 0
        loop {
            step += 1
            defer io.println(f"loop_defer:{step}")
            let inner = Tag { id: step }
            if step == 1 {
                let outer = Tag { id: 200 }
                region r = Arena.new(1024) {
                    let buf = r.alloc<i32>(4)
                    buf[0] = 7
                    continue
                }
            }
            if step == 2 {
                break
            }
        }

        var reassigned = Tag { id: 10 }
        reassigned = Tag { id: 20 }
        io.println(f"after:{outer.id}")
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_cf_cleanup_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("control-flow cleanup build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(
        out.status.success(),
        "binary failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        vec![
            "drop:200",
            "loop_defer:1",
            "drop:1",
            "loop_defer:2",
            "drop:2",
            "drop:10",
            "after:100",
            "drop:20",
            "drop:100",
        ]
    );
}

#[test]
fn forward_struct_type_alias_call_coercion_compound_mut_receiver_and_monomorph_self() {
    let src = r#"
    use std.io
use std.vec

    type BigInt = i64

    struct Outer {
        inner: Inner
    }
    struct Inner {
        val: BigInt
    }

    struct Counter {
        n: i32
    }
    impl Counter {
        fn bump(mut self, delta: i64) {
            self.n = self.n + (delta as i32)
        }
    }
    struct Holder {
        c: Counter
    }
    impl Holder {
        fn bump_inner(mut self) {
            self.c.bump(5)
        }
    }

    struct PairBox<T> {
        a: T,
        b: T
    }
    impl PairBox<T> {
        fn clone_first(self) -> Self {
            return PairBox<T> { a: self.a, b: self.a }
        }
    }

    fn take_i64_and_f32(x: i64, y: f32) -> i64 {
        return x + (y as i64)
    }

    fn main() {
        let o = Outer { inner: Inner { val: 40 } }
        io.println(o.inner.val)

        var h = Holder { c: Counter { n: 10 } }
        h.bump_inner()
        io.println(h.c.n)

        var arr = [Counter { n: 1 }, Counter { n: 2 }]
        arr[1].bump(8)
        io.println(arr[1].n)

        io.println(take_i64_and_f32(30, 2.5))

        let p = PairBox<i32> { a: 7, b: 9 }
        let p2 = p.clone_first()
        io.println(p2.b)
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_layout_mono_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("layout/monomorph build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(
        out.status.success(),
        "binary failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines, vec!["40", "15", "10", "32", "7"]);
}

#[test]
fn match_expr_block_diverging_shadow_and_phi_coercion() {
    let src = r#"
    use std.io
use std.vec

    enum Choice {
        Small(i32),
        Big(i64),
        Fail,
    }

    fn eval_choice(c: Choice) -> i64 {
        let v: i64 = 100
        let out = match c {
            Choice.Small(x) => {
                let v: i32 = x + 1
                v as i64
            },
            Choice.Big(v) => v + 2,
            Choice.Fail => panic("unexpected fail"),
        }
        return out + v
    }

    fn mix_widths(flag: bool) -> i32 {
        let c = if flag { Choice.Small(5) } else { Choice.Big(20) }
        return match c {
            Choice.Small(x) => x,
            Choice.Big(y) => y as i32,
            Choice.Fail => 0,
        }
    }

    fn main() {
        io.println(eval_choice(Choice.Small(9)))
        io.println(eval_choice(Choice.Big(50)))
        io.println(mix_widths(true))
        io.println(mix_widths(false))
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("match_fix.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");
    let bin = std::env::temp_dir().join(format!("zev_match_fix_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("match_fix build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(
        out.status.success(),
        "binary failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        super::norm_stdout(&out.stdout),
        "110\n152\n5\n20"
    );
}

#[test]
fn char_i32_unicode_and_scientific_float_literals() {
    let src = r#"
    use std.io
use std.vec

    fn main() {
        let ch: char = 'λ'
        let cp = ch as i32
        let f1: f64 = 1e5
        let f2: f64 = 2.5e-2
        io.println(cp)
        io.println(f1 as i64)
        io.println((f2 * 100.0) as i64)
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("char_float.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");
    let bin = std::env::temp_dir().join(format!("zev_char_float_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("char_float build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        super::norm_stdout(&out.stdout),
        "955\n100000\n2"
    );
}

#[test]
fn closure_mut_capture_pattern_bindings_and_env_drop() {
    let src = r#"
    use std.io
use std.vec

    enum BoxVal {
        Some(i64),
        Empty,
    }

    fn make_adder(base: i64) -> fn(i64) -> i64 {
        let f = |x: i64| -> i64 { return base + x }
        return f
    }

    fn main() {
        var count: i64 = 10
        let bump = || -> i64 {
            let (a, b) = (2, 3)
            let bv = BoxVal.Some(4)
            let extra = match bv {
                BoxVal.Some(v) => v,
                BoxVal.Empty => 0,
            }
            count += a + b + extra
            return count
        }
        io.println(bump())
        io.println(bump())
        io.println(count)

        let add5 = make_adder(5)
        io.println(add5(7))
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("closure_mut_drop.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");
    let bin = std::env::temp_dir().join(format!("zev_closure_mut_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("closure_mut build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        super::norm_stdout(&out.stdout),
        "19\n28\n28\n12"
    );
}

#[test]
fn tuple_drop_if_move_and_shadowed_region_restore() {
    let src = r#"
    use std.io
use std.vec

    struct Guard {
        id: i64
    }

    impl Drop for Guard {
        fn drop(mut self) {
            io.println(self.id)
        }
    }

    fn run_guards(flag: bool) {
        let (a, b) = (Guard { id: 10 }, Guard { id: 20 })
        let moved = if flag { a } else { b }
        io.println(moved.id)
    }

    fn main() {
        run_guards(true)
        region r = Arena.new(1024) {
            region r = Arena.new(512) {
                var inner = r.alloc<i32>(2)
                inner[0] = 7
                io.println(inner[0])
            }
            var outer = r.alloc<i32>(2)
            outer[1] = 99
            io.println(outer[1])
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("tuple_drop_region.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");
    let bin = std::env::temp_dir().join(format!("zev_tuple_drop_reg_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("tuple_drop_region build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        super::norm_stdout(&out.stdout),
        "10\n10\n20\n7\n99"
    );
}

#[test]
fn iterator_protocol_custom_and_std_collections() {
    let dir = std::env::temp_dir().join(format!("zev_iter_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("main.zev");
    fs::write(
        &entry,
        r#"
use std.io
use std.vec
use std.option
use std.vec
use std.vecdeque
use std.hashmap
use std.hashset

struct StepIter {
    cur: i64,
    end: i64,
    step: i64,
}

impl StepIter {
    fn next(mut self) -> Option<i64> {
        if self.cur >= self.end {
            return None
        }
        let v = self.cur
        self.cur += self.step
        return Some(v)
    }
}

fn main() {
    var sum_custom: i64 = 0
    let it = StepIter { cur: 0, end: 10, step: 2 }
    for x in it {
        if x == 4 {
            continue
        }
        if x == 8 {
            break
        }
        sum_custom += x
    }
    io.println(sum_custom)

    var v = Vec<i64>.new()
    v.push(10)
    v.push(20)
    v.push(30)
    var sum_vec: i64 = 0
    for x in v {
        sum_vec += x
    }
    io.println(sum_vec)

    var dq = VecDeque<i64>.new()
    dq.push_back(2)
    dq.push_front(1)
    dq.push_back(3)
    var sum_dq: i64 = 0
    for x in dq {
        sum_dq += x
    }
    io.println(sum_dq)

    var hm = HashMap<str, i64>.new()
    hm.insert("a", 5)
    hm.insert("b", 7)
    var sum_hm: i64 = 0
    for kv in hm {
        sum_hm += kv.value
    }
    io.println(sum_hm)

    var hs = HashSet<i64>.new()
    hs.insert(11)
    hs.insert(13)
    var sum_hs: i64 = 0
    for item in hs {
        sum_hs += item
    }
    io.println(sum_hs)
}
"#,
    )
    .unwrap();
    let (prog, load_diags) = load_program_with_imports(&entry).unwrap();
    assert!(load_diags.is_empty(), "load diags: {load_diags:?}");
    let diags = check_program("iter_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");
    let bin = dir.join("iter_bin");
    compile_to_native(&prog, &bin, false).expect("iter build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        super::norm_stdout(&out.stdout),
        "8\n60\n6\n12\n24"
    );
}

#[test]
fn compound_index_nested_field_widening_i128_and_unsigned_simd() {
    let src = r#"
use std.io
use std.vec

struct Inner {
    val: u32,
}

struct Outer {
    inner: Inner,
}

fn main() {
    var arr: [u32; 3] = [10_u32, 20_u32, 30_u32]
    arr[1] += 5_u32
    arr[2] /= 2_u32
    io.println(arr[1])
    io.println(arr[2])

    var slice_vec = Vec<i32>.new()
    slice_vec.push(3)
    slice_vec.push(7)
    var ms = slice_vec.as_mut_slice()
    ms[1] += 13
    io.println(ms[1])

    var o = Outer { inner: Inner { val: 4000000000_u32 } }
    o.inner.val /= 2_u32
    io.println(o.inner.val)

    let a_u32: u32 = 4000000000_u32
    io.println((a_u32 as i64) + 10_i64)

    let s_i8: i8 = -5_i8
    io.println(s_i8 + 100)

    let x128: i128 = 100_i128
    let y128: i128 = 23_i128
    io.println((x128 + y128) as i64)

    let va = Simd<4, u32>.splat(4000000000_u32)
    let vb = Simd<4, u32>.splat(2_u32)
    let vd = va / vb
    io.println(vd.reduce_min())
    io.println(vd.reduce_max())
}
"#;
    let dir = std::env::temp_dir().join(format!("zev_compound_assign_simd_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("main.zev");
    fs::write(&entry, src).unwrap();
    let (prog, load_diags) = load_program_with_imports(&entry).unwrap();
    assert!(load_diags.is_empty(), "load diags: {load_diags:?}");
    let diags = check_program("compound_assign_simd.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");
    let bin = dir.join("bin");
    compile_to_native(&prog, &bin, false).expect("build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success(), "run failed: {}", out.status);
    assert_eq!(
        super::norm_stdout(&out.stdout),
        "25\n15\n20\n2000000000\n4000000010\n95\n123\n2000000000\n2000000000"
    );
}


