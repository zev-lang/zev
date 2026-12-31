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
fn e2e_multifile_import_and_diamond_dedup() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = env::temp_dir().join(format!("zev_mod_{}_{}", std::process::id(), id));
    fs::create_dir_all(dir.join("math")).unwrap();
    fs::write(
        dir.join("math/base.zev"),
        "pub fn base_val() -> i64 { return 10 }\n",
    )
    .unwrap();
    fs::write(
        dir.join("math/left.zev"),
        "import base\npub fn left_val() -> i64 { return base_val() + 5 }\n",
    )
    .unwrap();
    fs::write(
        dir.join("math/right.zev"),
        "import base\npub fn right_val() -> i64 { return base_val() * 2 }\n",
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
    write_executable(&exe, &bin.bytes).unwrap();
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
    write_executable(&bin0, &tests[0].bytes).unwrap();
    write_executable(&bin1, &tests[1].bytes).unwrap();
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
    write_executable(&path, &bin.bytes).unwrap();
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
    write_executable(&path, &bin.bytes).unwrap();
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
    write_executable(&path, &bin.bytes).unwrap();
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
    write_executable(&path, &bin.bytes).unwrap();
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
    write_executable(&path, &bin.bytes).unwrap();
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
    write_executable(&path, &bin.bytes).unwrap();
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
        std::path::Path::new("examples/cat/src/main.zev"),
        CompileOptions::default(),
    )
    .unwrap();
    let exe = dir.join("cat");
    write_executable(&exe, &bin.bytes).unwrap();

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
    write_executable(&path, &bin.bytes).unwrap();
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
fn e2e_tcp_loopback_http_response() {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();

    let src = format!(
        r#"
    fn main() -> i64 {{
        let lres = sys_tcp_listen({port})
        if is_ok(lres) == false {{ return 1 }}
        let lfd = unwrap_or(lres, -1)
        let cres = sys_tcp_accept(lfd)
        if is_ok(cres) == false {{ let _ = sys_close(lfd) return 2 }}
        let cfd = unwrap_or(cres, -1)
        region req_arena {{
            var req = sbuf_new(req_arena, 1024)
            let _ = sys_read_fd(cfd, mut req)
            let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{{\"runtime\":\"kova\",\"ok\":true}}"
            let _ = sys_write_fd(cfd, resp)
        }}
        let _ = sys_close(cfd)
        let _ = sys_close(lfd)
        return 0
    }}
    "#
    );

    let bin = compile_source(&src, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile failed: {:?}", diags));
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_tcp_http_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).expect("failed to write executable");

    let mut child = {
        let mut last_err = None;
        let mut spawned = None;
        for _ in 0..5 {
            match Command::new(&path).spawn() {
                Ok(c) => {
                    spawned = Some(c);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    last_err = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => panic!("failed to spawn server: {}", e),
            }
        }
        spawned.unwrap_or_else(|| panic!("failed to spawn server: {:?}", last_err))
    };
    let mut stream = None;
    for _ in 0..50 {
        if let Ok(s) = TcpStream::connect(("127.0.0.1", port)) {
            stream = Some(s);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut stream = stream.expect("failed to connect to Zev TCP server");
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();

    let status = child.wait().unwrap();
    let _ = fs::remove_file(&path);
    assert_eq!(status.code(), Some(0));
    assert!(
        response.starts_with("HTTP/1.1 200 OK\r\n"),
        "got: {response:?}"
    );
    assert!(
        response.ends_with(r#"{"runtime":"kova","ok":true}"#),
        "got: {response:?}"
    );
}

#[test]
fn e2e_vec_str_and_option_elements() {
    let src = r#"
    fn main() -> i64 {
        region r {
            var words = vec_new[str](r, 2)
            vec_push(mut words, "hello")
            vec_push(mut words, "world")
            vec_push(mut words, "zev")
            vec_set(mut words, 1, "fast")
            if vec_len(ref words) != 3 {
                return 1
            }
            let w0 = vec_get(ref words, 0)
            let w1 = vec_get(ref words, 1)
            let w2 = vec_pop(mut words)
            if !str_eq(w0, "hello") {
                return 2
            }
            if !str_eq(w1, "fast") {
                return 3
            }
            if !str_eq(w2, "zev") {
                return 4
            }
            if vec_len(ref words) != 2 {
                return 5
            }

            var opts = vec_new[Option[i64]](r, 2)
            vec_push(mut opts, Some(10))
            vec_push(mut opts, None)
            vec_push(mut opts, Some(32))
            let o0 = unwrap_or(vec_get(ref opts, 0), 0)
            let o1 = unwrap_or(vec_get(ref opts, 1), 0)
            let o2 = unwrap_or(vec_pop(mut opts), 0)
            return o0 + o1 + o2
        }
        return 0
    }
    "#;
    // 10 + 0 + 32 = 42
    assert_eq!(run_zev(src), 42);
}

#[test]
fn test_bare_struct_sret_return() {
    let src = r#"
    struct LowerMeta {
        uses_serve: bool
        uses_resp_dyn: bool
        fetch_tok: i64
    }
    fn make_meta() -> LowerMeta {
        return LowerMeta { uses_serve: true, uses_resp_dyn: false, fetch_tok: 42 }
    }
    fn main() -> i64 {
        let m = make_meta()
        if !m.uses_serve { return 1 }
        if m.uses_resp_dyn { return 2 }
        return m.fetch_tok
    }
    "#;
    assert_eq!(run_zev(src), 42);
}

#[test]
fn test_string_hex_escape() {
    let src = r#"
    fn main() -> i64 {
        let s = "\x1b[31mhi\x1b[0m"
        if str_len(s) != 11 { return 1 }
        if str_byte_at(s, 0) != 27 { return 2 }
        if str_byte_at(s, 7) != 27 { return 3 }
        return 0
    }
    "#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn test_sbuf_len() {
    let src = r#"
    fn main() -> i64 {
        region r {
            var b = sbuf_new(r, 32)
            if sbuf_len(ref b) != 0 { return 1 }
            sbuf_push_str(mut b, "kax")
            if sbuf_len(ref b) != 3 { return 2 }
            sbuf_clear(mut b)
            if sbuf_len(ref b) != 0 { return 3 }
        }
        return 0
    }
    "#;
    assert_eq!(run_zev(src), 0);
}
