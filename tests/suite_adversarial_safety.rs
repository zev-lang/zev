#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod common;

use common::run_zev_output;
use zev::check_source;

fn assert_rejected(name: &str, src: &str, expected_code: &str) {
    match check_source(src) {
        Ok(_) => panic!(
            "[{}] expected rejection ({}), but check_source succeeded!",
            name, expected_code
        ),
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

    // Reverse order: ref + mut borrow of same struct
    assert_rejected(
        "ref_and_mut_same_struct_reverse",
        r#"
struct S { x: i64 }
fn f(a: ref S, b: mut S) -> i64 { return a.x }
fn main() -> i64 {
    var s = S { x: 1 }
    return f(ref s, mut s)
}
"#,
        "Z2004",
    );

    // Auto-mut method receiver overlapping with explicit ref arg of same struct
    assert_rejected(
        "method_mut_self_and_ref_same_struct",
        r#"
struct S { x: i64 }
impl S {
    fn copy_from(self: mut S, other: ref S) { self.x = other.x }
}
fn main() -> i64 {
    var s = S { x: 1 }
    s.copy_from(ref s)
    return s.x
}
"#,
        "Z2004",
    );

    // Auto-mut method receiver overlapping with implicit read-only ref arg of same struct
    assert_rejected(
        "method_mut_self_and_implicit_ref_same_struct",
        r#"
struct S { x: i64 }
impl S {
    fn copy_from(self: mut S, other: ref S) { self.x = other.x }
}
fn main() -> i64 {
    var s = S { x: 1 }
    s.copy_from(s)
    return s.x
}
"#,
        "Z2004",
    );

    // Auto-mut method receiver overlapping with explicit mut arg of same struct
    assert_rejected(
        "method_mut_self_and_mut_same_struct",
        r#"
struct S { x: i64 }
impl S {
    fn swap(self: mut S, other: mut S) {
        let t = self.x
        self.x = other.x
        other.x = t
    }
}
fn main() -> i64 {
    var s = S { x: 1 }
    s.swap(mut s)
    return s.x
}
"#,
        "Z2004",
    );

    // Two disjoint structs with mut + ref MUST succeed
    let ok_src = r#"
struct S { x: i64 }
impl S {
    fn add_from(self: mut S, other: ref S) { self.x += other.x }
}
fn main() -> i64 {
    var a = S { x: 10 }
    let b = S { x: 32 }
    a.add_from(b)
    return a.x
}
"#;
    assert!(
        check_source(ok_src).is_ok(),
        "disjoint struct mut + ref should be allowed"
    );
}

#[test]
fn adversarial_nested_region_escapes_if_match_return() {
    // Nested region escape into outer var inside an `if` branch
    assert_rejected(
        "nested_region_escape_in_if",
        r#"
fn main() -> i64 {
    region outer {
        var v = Vec[i64].new(outer)
        region inner {
            if true {
                v = Vec[i64].new(inner)
            }
        }
        return vec_len(v)
    }
    return 0
}
"#,
        "Z2006",
    );

    // Nested region escape into outer var inside a `match` arm
    assert_rejected(
        "nested_region_escape_in_match",
        r#"
enum Mode { A, B }
fn main() -> i64 {
    region outer {
        var v = Vec[i64].new(outer)
        let m = Mode.A
        region inner {
            match m {
                Mode.A => { v = Vec[i64].new(inner) }
                Mode.B => {}
            }
        }
        return vec_len(v)
    }
    return 0
}
"#,
        "Z2006",
    );

    // Direct return of `Vec.filled` from region inside `if`
    assert_rejected(
        "return_vec_filled_in_if",
        r#"
fn bad(flag: bool) -> Vec[i64] {
    region r {
        if flag {
            return Vec[i64].filled(r, 4, 0)
        }
    }
    region r2 {
        return Vec[i64].new(r2)
    }
}
fn main() -> i64 { return 0 }
"#,
        "Z2006",
    );

    // Nested region escape via `Vec.from`
    assert_rejected(
        "nested_region_escape_vec_from",
        r#"
fn main() -> i64 {
    region outer {
        var v = Vec[i64].new(outer)
        region inner {
            v = Vec[i64].from(inner, [1, 2, 3])
        }
        return vec_len(v)
    }
    return 0
}
"#,
        "Z2006",
    );

    // Region-allocated Vec escaping into an outer struct field
    assert_rejected(
        "nested_region_escape_into_struct_field",
        r#"
struct Box { v: Vec[i64] }
fn main() -> i64 {
    region outer {
        var b = Box { v: Vec[i64].new(outer) }
        region inner {
            b.v = Vec[i64].new(inner)
        }
        return vec_len(b.v)
    }
    return 0
}
"#,
        "Z2006",
    );

    // Struct literal wrapping a region-allocated Vec escaping via return
    assert_rejected(
        "return_struct_wrapping_region_vec",
        r#"
struct Box { v: Vec[i64] }
fn bad() -> Box {
    region r {
        return Box { v: Vec[i64].new(r) }
    }
}
fn main() -> i64 { return 0 }
"#,
        "Z2006",
    );

    // Struct literal wrapping an inner-region Vec escaping into outer var
    assert_rejected(
        "nested_region_escape_struct_literal",
        r#"
struct Box { v: Vec[i64] }
fn main() -> i64 {
    region outer {
        var b = Box { v: Vec[i64].new(outer) }
        region inner {
            b = Box { v: Vec[i64].filled(inner, 2, 7) }
        }
        return vec_len(b.v)
    }
    return 0
}
"#,
        "Z2006",
    );

    // Positive: nested regions with early returns and scalar extraction MUST work cleanly
    // (also exercises arena cleanup without double-free on repeated region exit/early return).
    let src = r#"
enum Pick { First, Second }

fn compute(p: Pick, n: i64) -> i64 {
    var acc = 0
    for i in 0..n {
        region outer {
            var a = Vec[i64].from(outer, [1, 2, 3, i])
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
    println("${compute(Pick.First, 5)},${compute(Pick.First, 10)},${compute(Pick.Second, 5)}")
    return 0
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    // First, 5: sum_{i=0..4} (2*(i+1) + 1) = (3 + 5 + 7 + 9 + 11) = 35
    // First, 10: stops at i=7 => sum_{i=0..6} (2i+3) + (2*8 + 7) = 63 + 23 = 86
    // Second, 5: sum_{i=0..4} ((i+1) + 1) = 2+3+4+5+6 = 20
    assert_eq!(stdout, "35,86,20\n");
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

#[test]
fn adversarial_slice_borrow_prevents_vec_mutation_and_rebind() {
    // v.push while a Slice[T] derived from v is still live must be rejected.
    assert_rejected(
        "vec_push_while_slice_live",
        r#"
fn main() -> i64 {
    region r {
        var v = Vec[i64].with_cap(r, 2)
        v.push(1)
        v.push(2)
        let s = v.slice(0, 2)
        v.push(3)
        return s[0]
    }
}
"#,
        "Z2004",
    );

    // Transitive sub-slice must still block v.pop and v.clear.
    assert_rejected(
        "vec_pop_while_subslice_live",
        r#"
fn main() -> i64 {
    region r {
        var v = Vec[i64].with_cap(r, 4)
        v.push(10)
        v.push(20)
        let s = v.slice(0, 2)
        let sub = s.slice(0, 1)
        let _ = v.pop()
        return sub[0]
    }
}
"#,
        "Z2004",
    );

    assert_rejected(
        "vec_clear_while_slice_live",
        r#"
fn main() -> i64 {
    region r {
        var v = Vec[i64].with_cap(r, 4)
        v.push(10)
        let s = v.slice(0, 1)
        v.clear()
        return s[0]
    }
}
"#,
        "Z2004",
    );

    // Rebinding v while a Slice[T] derived from v is still live must be rejected.
    assert_rejected(
        "vec_rebind_while_slice_live",
        r#"
fn main() -> i64 {
    region r {
        var v = Vec[i64].with_cap(r, 2)
        v.push(10)
        let s = v.slice(0, 1)
        v = Vec[i64].with_cap(r, 2)
        return s[0]
    }
}
"#,
        "Z2004",
    );

    // Positive case: once the inner block holding the slice ends, mutating v is allowed.
    let ok_src = r#"
fn main() -> i64 {
    region r {
        var v = Vec[i64].with_cap(r, 2)
        v.push(10)
        var first: i64 = 0
        if true {
            let s = v.slice(0, 1)
            first = s[0]
        }
        v.push(20)
        return first + v[1]
    }
}
"#;
    assert!(
        check_source(ok_src).is_ok(),
        "mutating Vec after slice scope ends must succeed"
    );
}

#[test]
fn adversarial_nested_region_escapes() {
    // Escaping Vec from inner region into outer Vec via Option
    assert_rejected(
        "nested_region_escape_via_option",
        r#"
fn main() -> i64 {
    region outer {
        var holder: Option[Vec[i64]] = None
        region inner {
            var v = Vec[i64].with_cap(inner, 4)
            v.push(42)
            holder = Some(v)
        }
        match holder {
            Some(x) => { return x[0] }
            None => { return 0 }
        }
    }
    return 0
}
"#,
        "Z2006",
    );

    // Escaping StrBuf.as_str() from inner region via Result
    assert_rejected(
        "nested_region_escape_sbuf_str_via_result",
        r#"
fn main() -> i64 {
    var out: Result[str, i64] = Err(1)
    region r {
        var sb = StrBuf.with_cap(r, 16)
        sb.push_str("secret")
        out = Ok(sb.as_str())
    }
    match out {
        Ok(s) => { return s.len() }
        Err(e) => { return e }
    }
}
"#,
        "Z2006",
    );

    // Escaping Slice[i64] from inner region to outer scope
    assert_rejected(
        "nested_region_escape_slice",
        r#"
fn main() -> i64 {
    var leaked: Slice[i64] = Slice { ptr: 0, len: 0 }
    region r {
        var v = Vec[i64].with_cap(r, 4)
        v.push(99)
        leaked = v.slice(0, 1)
    }
    return leaked[0]
}
"#,
        "Z2006",
    );

    // Escaping inner region StrBuf via returning from inside nested region
    assert_rejected(
        "nested_region_return_inner_strbuf_str",
        r#"
fn leak() -> str {
    region r {
        var sb = StrBuf.with_cap(r, 16)
        sb.push_str("oops")
        return sb.as_str()
    }
}
fn main() -> i64 { return leak().len() }
"#,
        "Z2006",
    );
}
