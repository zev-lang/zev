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
fn bug_hunt_defer_runs_on_try_result_and_option_multi_frame() {
    let src = r#"
fn inner_err() -> Result[i64, i64] {
    defer { println("inner_err_defer") }
    return Err(9)
}

fn mid_try() -> Result[i64, i64] {
    defer { println("mid_outer") }
    region r {
        defer { println("mid_inner") }
        let v = inner_err()?
        return Ok(v)
    }
}

fn opt_none() -> Option[i64] {
    defer { println("opt_none_defer") }
    return None
}

fn opt_mid() -> Option[i64] {
    defer { println("opt_mid_defer") }
    let x = opt_none()?
    return Some(x)
}

fn main() -> i64 {
    match mid_try() {
        Ok(_) => { return 1 }
        Err(e) => { println("err=$e") }
    }
    match opt_mid() {
        Some(_) => { return 2 }
        None => { println("none") }
    }
    return 0
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "inner_err_defer\nmid_inner\nmid_outer\nerr=9\nopt_none_defer\nopt_mid_defer\nnone\n"
    );
}

#[test]
fn bug_hunt_nan_and_float_condbr_consistency() {
    let src = r#"
fn classify(x: f64) -> i64 {
    var mask: i64 = 0
    if x == x { mask += 1 }
    if x != x { mask += 2 }
    if x < 1.0 { mask += 4 }
    if x <= 1.0 { mask += 8 }
    if x > 1.0 { mask += 16 }
    if x >= 1.0 { mask += 32 }
    return mask
}

fn main() -> i64 {
    let z: f64 = 0.0
    let nan: f64 = z / z
    println("${classify(nan)},${classify(0.0)},${classify(1.0)},${classify(2.0)}")
    return 0
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    // NaN: only != (2)
    // 0.0: ==(1) + <(4) + <=(8) = 13
    // 1.0: ==(1) + <=(8) + >=(32) = 41
    // 2.0: ==(1) + >(16) + >=(32) = 49
    assert_eq!(stdout, "2,13,41,49\n");
}

#[test]
fn bug_hunt_safety_rejects_escape_and_aliasing_variants() {
    // Escaping a Slice[T] via function return from a region.
    assert_rejected(
        "return_slice_from_region",
        r#"
fn bad() -> Slice[i64] {
    region r {
        var v = Vec[i64].with_cap(r, 4)
        v.push(1)
        return v.slice(0, 1)
    }
}
fn main() -> i64 { return 0 }
"#,
        "Z2006",
    );

    // Escaping a Vec[T] via Option::Some return from a region.
    assert_rejected(
        "return_option_vec_from_region",
        r#"
fn bad() -> Option[Vec[i64]] {
    region r {
        var v = Vec[i64].with_cap(r, 4)
        v.push(1)
        return Some(v)
    }
}
fn main() -> i64 { return 0 }
"#,
        "Z2006",
    );

    // Passing vec_push(mut v, ...) while a slice of v is live (function-call form).
    assert_rejected(
        "vec_push_fn_while_slice_live",
        r#"
fn main() -> i64 {
    region r {
        var v = Vec[i64].with_cap(r, 2)
        v.push(1)
        let s = v.slice(0, 1)
        vec_push(mut v, 2)
        return s[0]
    }
}
"#,
        "Z2004",
    );

    // Rebinding a Vec via another variable alias is still caught via slice_source.
    assert_rejected(
        "subslice_blocks_vec_push",
        r#"
fn main() -> i64 {
    region r {
        var v = Vec[i64].with_cap(r, 4)
        v.push(1)
        v.push(2)
        let a = v.slice(0, 2)
        let b = a.slice(0, 1)
        v.push(3)
        return b[0]
    }
}
"#,
        "Z2004",
    );
}

#[test]
fn bug_hunt_pure_leaf_r11_not_double_allocated() {
    // Regression test from scripts/diff_fuzz.py (seed=47936369):
    // In a pure leaf function, linear_scan_vregs could assign VReg(61) to r11,
    // and linear_scan_caller_saved_blocks reused r11 for overlapping VReg(64).
    let src = r#"
fn run_case() -> i64 {
    var a: i64 = 104
    var b: i64 = -118
    var c: i64 = -176
    var d: i64 = 163
    var i: i64 = 0
    if (((c) % -25)) < (-781) {
        c = ((((a) - (d))) - ((if (a) <= (c) { 1 } else { 0 })))
    } else {
        a = (((if (-671) == (-723) { 1 } else { 0 })) - ((if (a) <= (957) { 1 } else { 0 })))
    }
    i = 0
    while i < 6 {
        c = ((a) * 86)
        i = i + 1
    }
    i = 0
    while i < 5 {
        d = c
        i = i + 1
    }
    c = ((((d) % 32)) - (a))
    return (a ^ b) + (c ^ d)
}
fn main() -> i64 {
    println(run_case())
    return 0
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "182\n");
}

#[test]
fn bug_hunt_load_slot_before_store_same_slot() {
    // Regression test from scripts/diff_fuzz.py (seed=723173661):
    // LoadSlot(d) aliased slot_reg(d) in val_cache even though a subsequent
    // StoreSlot(d) in the same block overwrote it before the loaded value was used.
    let src = r#"
fn run_case() -> i64 {
    var a: i64 = -8
    var b: i64 = 161
    var c: i64 = 123
    var d: i64 = 62
    var i: i64 = 0
    c = d
    b = ((((c) ^ (-406))) + (((((a) >> 11)) + (((-689) / 49)))))
    c = ((((862) + (b))) + (b))
    if (d) >= (((-207) + ((((a) & 65535) << 4)))) {
        b = ((((c) + (a))) + ((if (c) >= (805) { 1 } else { 0 })))
    } else {
        d = c
    }
    if (((((b) * -37)) & (((b) >> 10)))) != (((a) - (b))) {
        d = 451
    } else {
        b = d
    }
    if (((((d) * -91)) / -1)) != (((((313) * -30)) >> 10)) {
        b = b
    } else {
        a = ((((500) * -54)) - (((a) * 30)))
    }
    i = 0
    while i < 1 {
        b = ((((d) % -36)) + (-116))
        i = i + 1
    }
    b = ((((78) + (a))) | (a))
    if (630) >= ((if (-556) < (-322) { 1 } else { 0 })) {
        c = d
    } else {
        b = ((-710) * -36)
    }
    d = a
    return (a ^ b) + (c ^ d)
}
fn main() -> i64 {
    println(run_case())
    return 0
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "-447\n");
}

#[test]
fn bug_hunt_try_preserves_str_and_struct_payloads() {
    // Regression test for GitHub issue #3:
    // `?` previously called lower_pair_expr for all payloads, dropping str length
    // and crashing on sret struct payloads.
    let src = r#"
struct Point { x: i64, y: i64 }

fn get_opt_str(ok: bool) -> Option[str] {
    if ok { return Some("hello") }
    return None
}

fn run_opt_str(ok: bool) -> Option[str] {
    defer { println("cleanup") }
    let s = get_opt_str(ok)?
    return Some(s)
}

fn get_res_str(ok: bool) -> Result[str, i64] {
    if ok { return Ok("zev") }
    return Err(9)
}

fn run_res_str(ok: bool) -> Result[str, i64] {
    let s = get_res_str(ok)?
    return Ok(s)
}

fn get_res_pt(ok: bool) -> Result[Point, i64] {
    if ok { return Ok(Point { x: 19, y: 23 }) }
    return Err(7)
}

fn run_res_pt(ok: bool) -> Result[i64, i64] {
    let p = get_res_pt(ok)?
    return Ok(p.x + p.y)
}

fn get_opt_pt(ok: bool) -> Option[Point] {
    if ok { return Some(Point { x: 10, y: 32 }) }
    return None
}

fn run_opt_pt(ok: bool) -> Option[i64] {
    let p = get_opt_pt(ok)?
    return Some(p.x + p.y)
}

fn prop_opt_pt(ok: bool) -> Option[Point] {
    let p = get_opt_pt(ok)?
    return Some(p)
}

fn direct_try_opt_str(ok: bool) -> Option[str] {
    return Some(get_opt_str(ok)?)
}

fn direct_try_len(ok: bool) -> Result[i64, i64] {
    return Ok(get_res_str(ok)?.len())
}

fn main() -> i64 {
    match run_opt_str(true) {
        Some(s) => { println("os:$s") }
        None => { println("bad") }
    }
    match run_opt_str(false) {
        Some(_) => { println("bad") }
        None => { println("os:none") }
    }
    match run_res_str(true) {
        Ok(s) => { println("rs:$s") }
        Err(_) => { println("bad") }
    }
    match run_res_str(false) {
        Ok(_) => { println("bad") }
        Err(e) => { println("rs:err:$e") }
    }
    println("rp:${unwrap_or(run_res_pt(true), -1)},${unwrap_or(run_res_pt(false), -1)}")
    println("op:${unwrap_or(run_opt_pt(true), -1)},${unwrap_or(run_opt_pt(false), -1)}")
    match prop_opt_pt(true) {
        Some(p) => { println("pp:${p.x},${p.y}") }
        None => { println("bad") }
    }
    match direct_try_opt_str(true) {
        Some(s) => { println("ds:$s") }
        None => { println("bad") }
    }
    println("dl:${unwrap_or(direct_try_len(true), -1)},${unwrap_or(direct_try_len(false), -1)}")
    return 0
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "cleanup\nos:hello\ncleanup\nos:none\nrs:zev\nrs:err:9\nrp:42,-1\nop:42,-1\npp:10,32\nds:hello\ndl:3,-1\n"
    );
}

#[test]
fn bug_hunt_norm_ty_enum_in_compound_types() {
    let src = r#"
pub enum VmOp {
    Push,
    Add,
}

fn eval_ops(ops: ref Vec[VmOp]) -> i64 {
    var acc = 0
    for i in 0..ops.len() {
        let op = ops[i]
        match op {
            VmOp.Push => { acc = acc + 1 }
            VmOp.Add => { acc = acc + 10 }
        }
    }
    return acc
}

fn push_op(ops: mut Vec[VmOp], op: VmOp) {
    ops.push(op)
}

fn eval_opt_enum(o: Option[VmOp]) -> i64 {
    match o {
        Some(op) => {
            match op {
                VmOp.Push => { return 100 }
                VmOp.Add => { return 200 }
            }
        }
        None => { return -1 }
    }
}

fn eval_res_enum(r: Result[VmOp, i64]) -> i64 {
    match r {
        Ok(op) => {
            match op {
                VmOp.Push => { return 1 }
                VmOp.Add => { return 2 }
            }
        }
        Err(e) => { return e }
    }
}

fn main() -> i64 {
    region r {
        var ops = Vec[VmOp].with_cap(r, 4)
        push_op(mut ops, VmOp.Push)
        push_op(mut ops, VmOp.Add)
        let a = eval_ops(ref ops)
        let b = eval_opt_enum(Some(ops[0]))
        let c = eval_res_enum(Ok(ops[1]))
        let d = eval_opt_enum(None)
        println("${a},${b},${c},${d}")
    }
    return 0
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "11,100,2,-1\n");
}

#[test]
fn bug_hunt_str_and_sbuf_dot_methods() {
    let src = r#"
pub const BASE_OFFSET: i64 = 1

fn main() -> i64 {
    region r {
        var b = StrBuf.with_cap(r, 32)
        let e1 = b.is_empty()
        b.push_str("hello")
        let e2 = b.is_empty()
        let l1 = b.as_str().len()
        let l2 = sbuf_as_str(ref b).len()
        let sub = sbuf_as_str(ref b).slice(BASE_OFFSET, 4)
        let l3 = sub.len()
        let eq = sub.eq("ell")
        let ch = sub.slice(0, 2).byte_at(0)
        println("${e1},${e2},${l1},${l2},${l3},${eq},${sub},${ch}")
    }
    return 0
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "1,0,5,5,3,1,ell,101\n");
}

#[test]
fn bug_hunt_slice_enum_and_str() {
    let src = r#"
pub enum Op {
    A,
    B,
    C(i64),
}

fn sum_ops(s: Slice[Op]) -> i64 {
    var acc = 0
    for i in 0..s.len() {
        match s[i] {
            Op.A => { acc += 1 }
            Op.B => { acc += 10 }
            Op.C(v) => { acc += v }
        }
    }
    return acc
}

fn check_strs(s: Slice[str]) -> i64 {
    if s.len() != 2 { return 1 }
    if !s[0].eq("beta") { return 2 }
    if !s[1].eq("gamma") { return 3 }
    return 0
}

fn main() -> i64 {
    region r {
        var ops = Vec[Op].with_cap(r, 4)
        ops.push(Op.A)
        ops.push(Op.B)
        ops.push(Op.C(100))
        let all = ops.slice(0, 3)
        let tail = all.slice(1, 3)
        var words = Vec[str].with_cap(r, 4)
        words.push("alpha")
        words.push("beta")
        words.push("gamma")
        let ws = words.slice(1, 3)
        println("${sum_ops(all)},${sum_ops(tail)},${check_strs(ws)}")
    }
    return 0
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "111,110,0\n");
}

#[test]
fn bug_hunt_vec_struct() {
    let src = r#"
pub struct Item {
    pub id: i64,
    pub name: str,
}

fn item_score(it: Item) -> i64 {
    return it.id + it.name.len()
}

fn sum_items(xs: Slice[Item]) -> i64 {
    var acc = 0
    for i in 0..xs.len() {
        acc += item_score(xs[i])
    }
    return acc
}

fn main() -> i64 {
    region r {
        var items = Vec[Item].with_cap(r, 4)
        let e0 = items.is_empty()
        items.push(Item { id: 10, name: "alpha" })
        items.push(Item { id: 20, name: "be" })
        let l1 = items.len()
        items[1] = Item { id: 30, name: "gamma" }
        let s0 = item_score(items[0])
        let s1 = item_score(items[1])
        var sum = 0
        var tail_sum = 0
        if true {
            let sl = items.slice(0, 2)
            sum = sum_items(sl)
            tail_sum = sum_items(sl.slice(1, 2))
        }
        let p = items[0]
        let popped = items.pop()
        let l2 = items.len()
        let lit = Vec[Item].from(r, [Item { id: 1, name: "x" }, Item { id: 2, name: "yz" }])
        let lit_sum = item_score(lit[0]) + item_score(lit[1])
        println("${e0},${l1},${s0},${s1},${sum},${tail_sum},${p.name},${popped.id},${popped.name},${l2},${lit_sum}")
    }
    return 0
}
"#;
    let (code, stdout) = run_zev_output(src);
    assert_eq!(code, 0);
    assert_eq!(stdout, "true,2,15,35,50,35,alpha,30,gamma,1,6\n");
}
