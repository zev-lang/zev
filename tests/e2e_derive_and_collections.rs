#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod common;

use common::run_zev;
use zev::check_source;

#[test]
fn e2e_vec_helpers_is_empty_first_last_get() {
    let src = r#"
fn main() -> i64 {
    region r {
        var v = Vec[i64].with_cap(r, 8)
        if !v.is_empty() { return 1 }
        if is_some(v.first()) { return 2 }
        if is_some(v.last()) { return 3 }
        if is_some(v.get(0)) { return 4 }

        v.push(10)
        v.push(20)
        v.push(30)

        if v.is_empty() { return 5 }
        if unwrap_or(v.first(), -1) != 10 { return 6 }
        if unwrap_or(v.last(), -1) != 30 { return 7 }
        if unwrap_or(v.get(1), -1) != 20 { return 8 }
        if is_some(v.get(-1)) { return 9 }
        if is_some(v.get(3)) { return 10 }
        return 0
    }
    return 99
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn e2e_derive_eq_hash_show_on_struct() {
    let src = r#"
trait Eq {
    fn eq(self: Self, other: Self) -> bool
}
trait Hash {
    fn hash(self: Self) -> i64
}
trait Show {
    fn show(self: Self, out: mut StrBuf)
}
impl Eq for i64 {
    fn eq(self: i64, other: i64) -> bool { return self == other }
}
impl Hash for i64 {
    fn hash(self: i64) -> i64 { return self }
}
impl Show for i64 {
    fn show(self: i64, out: mut StrBuf) {
        if self == 3 {
            sbuf_push_str(out, "3")
        } else if self == 4 {
            sbuf_push_str(out, "4")
        } else {
            sbuf_push_str(out, "?")
        }
    }
}
impl Eq for str {
    fn eq(self: str, other: str) -> bool { return str_eq(self, other) }
}
impl Hash for str {
    fn hash(self: str) -> i64 { return str_len(self) }
}
impl Show for str {
    fn show(self: str, out: mut StrBuf) { sbuf_push_str(out, self) }
}

@derive(Eq, Hash, Show)
pub struct Point {
    pub x: i64
    pub y: i64
    pub label: str
}

fn main() -> i64 {
    let a = Point { x: 3, y: 4, label: "ok" }
    let b = Point { x: 3, y: 4, label: "ok" }
    let c = Point { x: 3, y: 4, label: "nope" }
    if !a.eq(b) { return 1 }
    if a.eq(c) { return 2 }
    if a.hash() != b.hash() { return 3 }
    if a.hash() == c.hash() { return 4 }

    region r {
        var sb = StrBuf.with_cap(r, 64)
        a.show(mut sb)
        let s = sb.as_str()
        if !str_eq(s, "Point { x: 3, y: 4, label: ok }") {
            return 5
        }
        return 0
    }
    return 99
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn negative_derive_unknown_trait_rejected() {
    let src = r#"
@derive(Bogus)
struct S { x: i64 }
fn main() -> i64 { return 0 }
"#;
    let errs = check_source(src).unwrap_err();
    assert!(errs.iter().any(|d| d.code == "Z0106"));
}

#[test]
fn negative_region_escape_and_interp_outside_region() {
    let escape_src = r#"
fn main() -> i64 {
    var out = 0
    region outer {
        var v = Vec[i64].with_cap(outer, 4)
        region inner {
            var tmp = Vec[i64].with_cap(inner, 4)
            v = tmp
        }
        out = v.len()
    }
    return out
}
"#;
    let errs = check_source(escape_src).unwrap_err();
    assert!(errs.iter().any(|d| d.code == "Z2006"));

    let interp_src = r#"
fn main() -> i64 {
    let x = 42
    let s = "val=$x"
    return str_len(s)
}
"#;
    let errs2 = check_source(interp_src).unwrap_err();
    assert!(errs2.iter().any(|d| d.code == "Z2003"));
}
