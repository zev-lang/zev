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

#[test]
fn negative_pub_private_items_fields_and_methods_rejected() {
    use std::env;
    use std::fs;
    use std::sync::atomic::Ordering;
    let id = common::COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = env::temp_dir().join(format!("zev_vis_{}_{}", std::process::id(), id));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("secret.zev"),
        r#"
fn hidden_fn() -> i64 { return 7 }
struct HiddenStruct { x: i64 }
pub struct Vault {
    secret: i64
    pub open: i64
}
impl Vault {
    fn hidden_method(self: ref Vault) -> i64 { return self.secret }
    pub fn reveal(self: ref Vault) -> i64 { return self.secret }
}
pub fn make_vault(s: i64, o: i64) -> Vault {
    return Vault { secret: s, open: o }
}
"#,
    )
    .unwrap();
    let main_path = dir.join("main.zev");
    fs::write(
        &main_path,
        r#"
import secret
fn main() -> i64 {
    let _a = hidden_fn()
    let _b = HiddenStruct { x: 1 }
    let v = make_vault(10, 20)
    let _c = v.secret
    let _d = v.hidden_method()
    return v.open + v.reveal()
}
"#,
    )
    .unwrap();
    let errs = zev::check_file(&main_path).unwrap_err();
    let _ = fs::remove_dir_all(&dir);
    let z1013_count = errs.iter().filter(|d| d.code == "Z1013").count();
    assert!(
        z1013_count >= 4,
        "expected >=4 Z1013 errors for hidden fn/struct/field/method, got {}: {:?}",
        z1013_count,
        errs
    );
}

#[test]
fn e2e_generic_impl_multiple_instantiations() {
    let src = r#"
pub struct Holder[T] {
    pub val: T
}

impl[T] Holder[T] {
    pub fn get(self: ref Holder[T]) -> T {
        return self.val
    }
    pub fn set(self: mut Holder[T], v: T) {
        self.val = v
    }
}

fn main() -> i64 {
    var hi = Holder[i64] { val: 10 }
    var hb = Holder[bool] { val: false }
    if hi.get() != 10 { return 1 }
    hi.set(42)
    if hi.get() != 42 { return 2 }
    if hb.get() { return 3 }
    hb.set(true)
    if !hb.get() { return 4 }
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn e2e_vec_from_and_helpers_on_u8_and_clear_reuse() {
    let src = r#"
fn main() -> i64 {
    region r {
        var b = Vec[u8].from(r, [65 as u8, 66 as u8, 67 as u8])
        if b.is_empty() { return 1 }
        if b.len() != 3 { return 2 }
        if (unwrap_or(b.first(), 0 as u8) as i64) != 65 { return 3 }
        if (unwrap_or(b.last(), 0 as u8) as i64) != 67 { return 4 }
        if (unwrap_or(b.get(1), 0 as u8) as i64) != 66 { return 5 }
        if is_some(b.get(-1)) { return 6 }
        if is_some(b.get(3)) { return 7 }

        b.clear()
        if !b.is_empty() { return 8 }
        if is_some(b.first()) { return 9 }
        if is_some(b.last()) { return 10 }

        b.push(90 as u8)
        if b.len() != 1 { return 11 }
        if (unwrap_or(b.first(), 0 as u8) as i64) != 90 { return 12 }
        if (unwrap_or(b.last(), 0 as u8) as i64) != 90 { return 13 }
        return 0
    }
    return 99
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn e2e_derive_bool_and_single_field_struct() {
    let src = r#"
trait Eq { fn eq(self: Self, other: Self) -> bool }
trait Hash { fn hash(self: Self) -> i64 }
impl Eq for i64 { fn eq(self: i64, other: i64) -> bool { return self == other } }
impl Eq for bool { fn eq(self: bool, other: bool) -> bool { return self == other } }
impl Hash for i64 { fn hash(self: i64) -> i64 { return self } }
impl Hash for bool { fn hash(self: bool) -> i64 { return if self { 1 } else { 0 } } }

@derive(Eq, Hash)
struct Flag {
    on: bool
    id: i64
}

@derive(Eq, Hash)
struct Single {
    n: i64
}

fn main() -> i64 {
    let f1 = Flag { on: true, id: 7 }
    let f2 = Flag { on: true, id: 7 }
    let f3 = Flag { on: false, id: 7 }
    if !f1.eq(f2) { return 1 }
    if f1.eq(f3) { return 2 }
    if f1.hash() != f2.hash() { return 3 }
    if f1.hash() == f3.hash() { return 4 }

    let s1 = Single { n: 99 }
    let s2 = Single { n: 99 }
    let s3 = Single { n: 100 }
    if !s1.eq(s2) { return 5 }
    if s1.eq(s3) { return 6 }
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn e2e_str_dot_methods_edge_cases() {
    let src = r#"
fn main() -> i64 {
    let empty = ""
    if !empty.is_empty() { return 1 }
    if empty.len() != 0 { return 2 }
    let s = "zev!"
    if s.is_empty() { return 3 }
    if s.len() != 4 { return 4 }
    if s.byte_at(0) != 122 { return 5 }
    if s.byte_at(3) != 33 { return 6 }
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn e2e_impl_self_shorthand_and_associated_constructors() {
    let src = r#"
pub struct Point {
    pub x: i64
    pub y: i64
}

impl Point {
    pub fn origin() -> Self {
        return Point { x: 0, y: 0 }
    }
    pub fn new(x: i64, y: i64) -> Self {
        return Point { x: x, y: y }
    }
    pub fn manhattan(ref self) -> i64 {
        let ax = if self.x < 0 { -self.x } else { self.x }
        let ay = if self.y < 0 { -self.y } else { self.y }
        return ax + ay
    }
    pub fn shift(mut self, dx: i64, dy: i64) {
        self.x += dx
        self.y += dy
    }
    pub fn sum(self) -> i64 {
        return self.x + self.y
    }
}

fn main() -> i64 {
    let o = Point.origin()
    if o.manhattan() != 0 { return 1 }
    var p = Point.new(3, -4)
    if p.manhattan() != 7 { return 2 }
    p.shift(-5, 10)
    if p.x != -2 || p.y != 6 { return 3 }
    if p.manhattan() != 8 { return 4 }
    if p.sum() != 4 { return 5 }
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}

#[test]
fn test_index_method_call() {
    let src = r#"
pub struct Item {
    pub id: i64,
    pub label: str,
    pub bonus: i64,
}

impl Item {
    pub fn total(self) -> i64 {
        return self.id * 10 + self.bonus
    }
}

fn sum_slice(xs: Slice[Item]) -> i64 {
    var acc = 0
    for i in 0..xs.len() {
        acc += xs[i].total()
    }
    if xs[1].id != 2 { return -1 }
    if !xs[1].label.eq("two") { return -2 }
    return acc
}

fn main() -> i64 {
    region r {
        var items = Vec[Item].from(r, [
            Item { id: 1, label: "one", bonus: 2 },
            Item { id: 2, label: "two", bonus: 3 },
            Item { id: 3, label: "three", bonus: 4 },
        ])
        if items[0].total() != 12 { return 1 }
        if items[2].total() != 34 { return 2 }
        if items[1].id != 2 { return 4 }
        if !items[1].label.eq("two") { return 5 }
        if sum_slice(items.slice(0, 3)) != 69 { return 3 }
    }
    return 0
}
"#;
    assert_eq!(run_zev(src), 0);
}
