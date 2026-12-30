#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod common;

use common::run_zev_output;
use zev::check_source;

fn assert_rejected(name: &str, src: &str, expected_code: &str) {
    match check_source(src) {
        Ok(_) => panic!("[{}] expected rejection ({}), but check_source succeeded!", name, expected_code),
        Err(diags) => {
            assert!(
                diags.iter().any(|d| d.code == expected_code),
                "[{}] expected diagnostic '{}', got: {:?}",
                name,
                expected_code,
                diags
            );
        }
    }
}

#[test]
fn adversarial_aliasing_mut_and_ref_same_call() {
    // Explicit mut + ref on same Vec
    assert_rejected(
        "mut_and_ref_same_vec",
        r#"
fn f(a: mut Vec[i64], b: ref Vec[i64]) -> i64 { return vec_len(b) }
fn main() -> i64 {
    region r {
        var v = Vec[i64].new(r)
        return f(mut v, ref v)
    }
    return 0
}
"#,
        "Z2004",
    );

    // Explicit mut + implicit read-only ref on same Vec
    assert_rejected(
        "mut_and_implicit_ref_same_vec",
        r#"
fn f(a: mut Vec[i64], b: ref Vec[i64]) -> i64 { return vec_len(b) }
fn main() -> i64 {
    region r {
        var v = Vec[i64].new(r)
        return f(mut v, v)
    }
    return 0
}
"#,
        "Z2004",
    );

    // Double mut borrow of same struct
    assert_rejected(
        "double_mut_same_struct",
        r#"
struct S { x: i64 }
fn f(a: mut S, b: mut S) {}
fn main() -> i64 {
    var s = S { x: 1 }
    f(mut s, mut s)
    return 0
}
"#,
        "Z2004",
    );

    // mut + ref borrow of same struct
    assert_rejected(
        "mut_and_ref_same_struct",
        r#"
struct S { x: i64 }
fn f(a: mut S, b: ref S) -> i64 { return b.x }
fn main() -> i64 {
    var s = S { x: 1 }
    return f(mut s, ref s)
}
"#,
        "Z2004",
    );
}

#[test]
fn adversarial_immutability_and_borrow_checks() {
    // Indexing write into immutable `let` Vec
    assert_rejected(
        "index_write_let_vec",
        r#"
fn main() -> i64 {
    region r {
        let v = Vec[i64].filled(r, 4, 0)
        v[0] = 42
        return v[0]
    }
    return 0
}
"#,
        "Z2005",
    );

    // Compound assign on immutable `let` scalar
    assert_rejected(
        "compound_assign_let_scalar",
        r#"
fn main() -> i64 {
    let x = 10
    x += 5
    return x
}
"#,
        "Z2001",
    );

    // Mutating `for` loop variable via compound assign
    assert_rejected(
        "compound_assign_for_var",
        r#"
fn main() -> i64 {
    for i in 0..5 {
        i += 1
    }
    return 0
}
"#,
        "Z2001",
    );

    // Calling `mut self` method on immutable `let` struct
    assert_rejected(
        "auto_mut_method_on_let",
        r#"
struct Counter { n: i64 }
impl Counter {
    fn inc(self: mut Counter) { self.n += 1 }
}
fn main() -> i64 {
    let c = Counter { n: 0 }
    c.inc()
    return c.n
}
"#,
        "Z2005",
    );

    // Passing `let` variable to `mut` parameter
    assert_rejected(
        "mut_borrow_of_let",
        r#"
fn bump(v: mut Vec[i64]) { vec_push(v, 1) }
fn main() -> i64 {
    region r {
        let v = Vec[i64].new(r)
        bump(mut v)
    }
    return 0
}
"#,
        "Z2005",
    );
}

#[test]
fn adversarial_region_and_interpolation_safety() {
    // Unknown region name in Vec constructor
    assert_rejected(
        "unknown_region_vec_new",
        r#"
fn main() -> i64 {
    region r {
        var v = Vec[i64].new(missing_r)
        return vec_len(v)
    }
    return 0
}
"#,
        "Z2006",
    );

    // Unknown region name in Vec.filled
    assert_rejected(
        "unknown_region_vec_filled",
        r#"
fn main() -> i64 {
    var v = Vec[i64].filled(nope, 4, 0)
    return vec_len(v)
}
"#,
        "Z2006",
    );

    // Binding interpolated string to variable outside region must still require region
    assert_rejected(
        "interp_let_outside_region",
        r#"
fn main() -> i64 {
    let x = 42
    let s = "val=$x"
    println(s)
    return 0
}
"#,
        "Z2003",
    );
}

#[test]
fn adversarial_optimizer_soundness_abs_and_cmov() {
    // Verify branchless `abs` handles 0, positive, negative, and large values accurately
    // AND region-free `println`/`eprintln` work with zero region blocks.
    let src = r#"
fn my_abs(x: i64) -> i64 {
    var h = x
    if h < 0 {
        h = -h
    }
    return h
}

fn collatz_len(start: i64) -> i64 {
    var n = start
    var steps = 0
    while n != 1 {
        if n % 2 == 0 {
            n = n / 2
        } else {
            n = n * 3 + 1
        }
        steps += 1
    }
    return steps
}

fn main() -> i64 {
    println("${my_abs(0)},${my_abs(42)},${my_abs(-1)},${my_abs(-123456789)}")
    println("${collatz_len(1)},${collatz_len(6)},${collatz_len(27)}")
    return 0
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "0,42,1,123456789\n0,8,111\n");
}
