use crate::check_program;
use zev_syntax::{Lexer, Parser};

fn check_src(src: &str) -> Vec<zev_diag::Diagnostic> {
    let (tokens, lex_diags) = Lexer::new("test.zev", src).tokenize();
    assert!(lex_diags.is_empty(), "lex errors: {lex_diags:?}");
    let (prog, parse_diags) = Parser::new("test.zev", &tokens).parse_program();
    assert!(parse_diags.is_empty(), "parse errors: {parse_diags:?}");
    check_program("test.zev", &prog)
}

#[test]
fn binding_non_copy_struct_moves_source() {
    let src = r#"
struct Buf { ptr_val: i64 }
fn main() {
    let a = Buf { ptr_val: 1 }
    let b = a
    let c = a
}
"#;
    let diags = check_src(src);
    assert!(
        !diags.is_empty(),
        "expected USE_AFTER_MOVE when reusing `a` after `let b = a`"
    );
}

#[test]
fn borrow_and_move_same_var_in_single_call_rejected() {
    let src = r#"
struct Buf { v: i32 }
fn take2(a: Buf, move b: Buf) -> i32 { return a.v + b.v }
fn main() {
    let x = Buf { v: 1 }
    let _ = take2(x, move x)
}
"#;
    let diags = check_src(src);
    assert!(
        !diags.is_empty(),
        "expected aliasing/move error for `take2(x, move x)`"
    );
}

#[test]
fn immutable_struct_field_assign_and_type_mismatch_rejected() {
    let src = r#"
struct Foo { x: i32 }
fn main() {
    let f = Foo { x: 1 }
    f.x = "not an int"
}
"#;
    let diags = check_src(src);
    assert!(
        !diags.is_empty(),
        "expected mutation + type mismatch errors for `f.x = \"not an int\"` on `let f`"
    );
}

#[test]
fn method_call_checks_receiver_use_after_move_and_undefined() {
    let src = r#"
struct Boxed { v: i32 }
fn consume(move b: Boxed) -> i32 { return b.v }
fn main() {
    let b = Boxed { v: 1 }
    let _ = consume(move b)
    let _ = b.nonexistent()
}
"#;
    let diags = check_src(src);
    assert!(
        !diags.is_empty(),
        "expected error calling method on moved variable"
    );
}

#[test]
fn region_view_cannot_escape_via_tuple_or_struct_return() {
    let src = r#"
struct Wrapper { s: Slice<u8> }
fn bad(buf: Slice<u8>) -> (Slice<u8>, i32) {
    region r = Arena.new(1024)? {
        let v = r.alloc<u8>(2)
        return (v, 1)
    }
}
"#;
    let diags = check_src(src);
    assert!(
        !diags.is_empty(),
        "expected MEMORY_ESCAPE when returning `(v, 1)` from region `r`"
    );
}

#[test]
fn unsafe_closure_cannot_escape_unsafe_block() {
    let src = r#"
extern "c" {
    fn puts(s: ptr) -> i32
}
fn make_caller() -> fn() -> i32 {
    unsafe {
        return || -> i32 { return puts(0) }
    }
}
"#;
    let diags = check_src(src);
    assert!(
        !diags.is_empty(),
        "expected unsafe error for extern call inside closure returned from unsafe block"
    );
}

#[test]
fn rejects_mismatched_binary_and_array_and_index_types() {
    let cases = [
        "fn f() -> bool { return \"a\" < 1 }",
        "fn f() -> bool { return 1 and \"b\" }",
        "fn f() { let a = [1, \"bad\"] }",
        "fn f() { let a = [1, 2]; let _ = a[\"bad\"] }",
        "fn f() -> bool { return not 1 }",
    ];
    for src in cases {
        let diags = check_src(src);
        assert!(!diags.is_empty(), "expected type error for `{src}`");
    }
}

#[test]
fn rejects_try_in_non_error_union_fn() {
    let src = r#"
fn may_fail() -> i32 ! i32 { return err(1) }
fn main() {
    let _ = may_fail()?
}
"#;
    let diags = check_src(src);
    assert!(
        !diags.is_empty(),
        "expected error using `?` inside function returning `()`"
    );
}

#[test]
fn accepts_generic_trait_bound_on_second_param_and_nested_generic() {
    let src = r#"
trait Show {
    fn show(self) -> i32
}
struct Header { id: i32 }
struct Item { val: i32 }
impl Show for Item {
    fn show(self) -> i32 { return self.val }
}
fn render<T: Show>(h: Header, item: T) -> i32 {
    return h.id + item.show()
}
fn main() -> i32 {
    return render(Header { id: 1 }, Item { val: 2 })
}
"#;
    let diags = check_src(src);
    assert!(
        diags.is_empty(),
        "valid bounded generic with leading non-generic param was falsely rejected: {diags:?}"
    );
}

#[test]
fn accepts_top_level_const_and_type_alias() {
    let src = r#"
const LIMIT: i32 = 100
type Count = i32
fn main() -> Count {
    return LIMIT
}
"#;
    let diags = check_src(src);
    assert!(
        diags.is_empty(),
        "top-level const/type alias falsely rejected: {diags:?}"
    );
}

#[test]
fn slice_is_read_only_and_mut_slice_is_writable() {
    let bad = r#"
fn write_ro(s: Slice<u8>) {
    s[0] = 1_u8
}
"#;
    let diags = check_src(bad);
    assert!(
        diags.iter().any(|d| d.code == "E0203"),
        "expected E0203 when mutating Slice<u8>: {diags:?}"
    );

    let ok = r#"
fn read_only(s: Slice<u8>) -> u8 { return s[0] }
fn pass_mut_as_ro(mut m: MutSlice<u8>) -> u8 {
    m[0] = 7_u8
    return read_only(m)
}
"#;
    let ok_diags = check_src(ok);
    assert!(ok_diags.is_empty(), "unexpected diags: {ok_diags:?}");
}

#[test]
fn raw_pointer_ops_require_unsafe() {
    let bad = r#"
fn bad(p: *mut u8) -> u8 {
    return p[0]
}
"#;
    let diags = check_src(bad);
    assert!(
        diags.iter().any(|d| d.code == "E0303"),
        "expected E0303 for raw pointer index outside unsafe: {diags:?}"
    );
}

#[test]
fn defer_checked_at_scope_exit_catches_use_after_move() {
    let bad = r#"
struct Buf { v: i32 }
fn read(b: Buf) -> i32 { return b.v }
fn consume(move b: Buf) {}
fn main() {
    let b = Buf { v: 1 }
    defer read(b)
    consume(move b)
}
"#;
    let diags = check_src(bad);
    assert!(
        diags.iter().any(|d| d.code == "E0205"),
        "expected E0205 for defer using variable moved later in block: {diags:?}"
    );
}

#[test]
fn formal_drop_trait_requires_drop_method() {
    let bad = r#"
struct Resource { id: i32 }
impl Drop for Resource {}
fn main() {}
"#;
    let diags = check_src(bad);
    assert!(
        diags.iter().any(|d| d.code == "E0402"),
        "expected E0402 for missing drop method in impl Drop: {diags:?}"
    );

    let ok = r#"
struct Resource { id: i32 }
impl Drop for Resource {
    pub fn drop(mut self) {}
}
fn main() {
    let r = Resource { id: 1 }
}
"#;
    let ok_diags = check_src(ok);
    assert!(ok_diags.is_empty(), "expected no diags: {ok_diags:?}");
}

#[test]
fn unmasks_self_methods_arg_counts_and_field_accesses() {
    let bad_self = r#"
struct Counter { val: i32 }
impl Counter {
    pub fn bad(self) -> i32 {
        return self.missing
    }
}
fn main() {}
"#;
    let d1 = check_src(bad_self);
    assert!(
        d1.iter().any(|d| d.code == "E0201"),
        "expected E0201 for self.missing: {d1:?}"
    );

    let bad_args = r#"
fn add(a: i32, b: i32) -> i32 { return a + b }
fn main() {
    let _x = add(1)
}
"#;
    let d2 = check_src(bad_args);
    assert!(
        d2.iter().any(|d| d.code == "E0202"),
        "expected E0202 for arity mismatch: {d2:?}"
    );

    let bad_places = r#"
enum Color { Red, Blue }
fn main() {
    let _s = MissingStruct { x: 1 }
    let _e = Color.Green
    let t = (1, 2)
    let _o = t.5
    let _f = "hi".nope
}
"#;
    let d3 = check_src(bad_places);
    assert_eq!(
        d3.iter().filter(|d| d.code == "E0201").count(),
        4,
        "expected 4 E0201 diagnostics: {d3:?}"
    );

    let bad_try = r#"
fn fail() -> i32 ! str { return ok(1) }
fn main() -> i32 ! str {
    defer fail()?
    let _f = || { let _x = fail()? }
    return ok(0)
}
"#;
    let d4 = check_src(bad_try);
    assert_eq!(
        d4.iter().filter(|d| d.code == "E0206").count(),
        2,
        "expected 2 E0206 diagnostics for ? in defer/closure: {d4:?}"
    );
}

#[test]
fn checks_receiver_self_hierarchical_place_and_assign_moves() {
    let bad_recv = r#"
struct Boxed { v: i32 }
impl Boxed {
    pub fn bump(mut self, other: Boxed) {
        self.v = self.v + other.v
    }
}
fn main() {
    let imm = Boxed { v: 1 }
    imm.bump(imm)
    var m = Boxed { v: 2 }
    m.bump(m)
}
"#;
    let d1 = check_src(bad_recv);
    assert!(
        d1.iter().filter(|d| d.code == "E0203").count() >= 2,
        "expected E0203 for immutable receiver and self-aliasing: {d1:?}"
    );

    let place_aliasing = r#"
struct Pair { a: i32, b: i32 }
fn take_two(mut x: i32, mut y: i32) {}
fn take_pair(mut p: Pair, mut f: i32) {}
fn main() {
    var arr = [1, 2]
    take_two(mut arr[0], mut arr[1])
    var p = Pair { a: 1, b: 2 }
    take_pair(mut p, mut p.a)
}
"#;
    let d2 = check_src(place_aliasing);
    assert_eq!(
        d2.iter().filter(|d| d.code == "E0203").count(),
        1,
        "expected exactly 1 E0203 for (mut p, mut p.a) while arr[0]/arr[1] succeeds: {d2:?}"
    );

    let partial_and_reinit = r#"
struct Buf { id: i32 }
struct Two { a: Buf, b: Buf }
fn take(move x: Buf) {}
fn read(x: Buf) {}
fn main() -> Buf {
    var t = Two { a: Buf { id: 1 }, b: Buf { id: 2 } }
    take(move t.a)
    read(t.b)
    read(t.a)
    var b1 = Buf { id: 3 }
    var b2 = Buf { id: 4 }
    b2 = b1
    read(b1)
    b1 = Buf { id: 5 }
    defer read(b1)
    return b1
}
"#;
    let d3 = check_src(partial_and_reinit);
    assert_eq!(
        d3.iter().filter(|d| d.code == "E0205").count(),
        3,
        "expected 3 E0205 (t.a, b1 after assign, b1 in defer after return): {d3:?}"
    );

    let bad_break = r#"
fn main() {
    break
}
"#;
    let d4 = check_src(bad_break);
    assert!(
        !d4.is_empty(),
        "expected error for break outside loop: {d4:?}"
    );
}

#[test]
fn closes_region_escapes_and_enforces_structural_send() {
    let region_escapes = r#"
fn esc_block() -> MutSlice<u8> {
    region r = Arena.new(1024) {
        let v = r.alloc<u8>(16)
        return { v }
    }
}
fn esc_if() -> MutSlice<u8> {
    region r = Arena.new(1024) {
        let v = r.alloc<u8>(16)
        let w = if true { v } else { v }
        return w
    }
}
fn esc_assign() -> MutSlice<u8> {
    var out = Slice<u8>.from_raw(0 as *u8, 0)
    region r = Arena.new(1024) {
        out = r.alloc<u8>(16)
    }
    return out
}
fn esc_match() -> MutSlice<u8> {
    region r = Arena.new(1024) {
        match Some(r.alloc<u8>(8)) {
            Some(v) => return v,
            None => return Slice<u8>.from_raw(0 as *u8, 0),
        }
    }
}
fn esc_closure() -> fn() -> u8 {
    region r = Arena.new(1024) {
        let v = r.alloc<u8>(8)
        return || -> u8 { return v[0] }
    }
}
fn main() {}
"#;
    let d1 = check_src(region_escapes);
    assert!(
        d1.iter().filter(|d| d.code == "E0301").count() >= 5,
        "expected at least 5 E0301 region escape diagnostics: {d1:?}"
    );

    let send_checks = r#"
struct PtrBox { p: *mut u8 }
fn main() {
    let _ch = Channel<PtrBox>.new(4)
    let pb = PtrBox { p: 0 as *mut u8 }
    task.scope(|s| {
        s.spawn(|| {
            if true {
                let _x = pb.p
            }
        })
    })
}
"#;
    let d2 = check_src(send_checks);
    assert_eq!(
        d2.iter().filter(|d| d.code == "E0301").count(),
        2,
        "expected 2 E0301 Send diagnostics (Channel<PtrBox> and s.spawn nested if): {d2:?}"
    );
}

#[test]
fn enforces_capability_traits_explicit_drop_and_generic_substitution() {
    let copy_and_drop = r#"
struct Handle { id: i32 }
impl Copy for Handle {}
impl Drop for Handle {
    pub fn drop(mut self) {}
}
fn main() {
    var h = Handle { id: 1 }
    h.drop()
}
"#;
    let d1 = check_src(copy_and_drop);
    assert!(
        d1.iter().any(|d| d.code == "E0403"),
        "expected E0403 for Copy + Drop mutual exclusion: {d1:?}"
    );
    assert!(
        d1.iter().any(|d| d.code == "E0203"),
        "expected E0203 for explicit .drop() call: {d1:?}"
    );

    let generic_mismatch = r#"
fn id<T>(x: T) -> T { return x }
fn pair<T>(a: T, b: T) {}
fn bad_ret() -> str {
    return id(42_i32)
}
fn main() {
    pair(1_i32, "hello")
}
"#;
    let d2 = check_src(generic_mismatch);
    assert_eq!(
        d2.iter().filter(|d| d.code == "E0202").count(),
        2,
        "expected 2 E0202 diagnostics for generic type substitution: {d2:?}"
    );

    let bound_on_prim = r#"
trait Eq { fn eq(self, other: Self) -> bool }
impl Eq for i32 { pub fn eq(self, other: Self) -> bool { return self == other } }
struct Uncomparable { v: i32 }
fn check_eq<T: Eq>(x: T) {}
fn main() {
    check_eq(10_i32)
    check_eq(Uncomparable { v: 1 })
}
"#;
    let d3 = check_src(bound_on_prim);
    assert_eq!(
        d3.iter().filter(|d| d.code == "E0404").count(),
        1,
        "expected 1 E0404 for Uncomparable missing Eq while i32 passes: {d3:?}"
    );
}

#[test]
fn enforces_never_return_completeness_unsafe_bitcast_and_contracts() {
    let missing_ret = r#"
fn no_ret() -> i32 {
    let x = 1
}
fn bad_never() -> ! {
    let x = 1
}
fn ok_panic(o: Option<i32>) -> i32 {
    match o {
        Some(v) => return v,
        None => panic("missing"),
    }
}
fn main() {}
"#;
    let d1 = check_src(missing_ret);
    assert_eq!(
        d1.iter().filter(|d| d.code == "E0202").count(),
        2,
        "expected 2 E0202 for missing return in no_ret and bad_never: {d1:?}"
    );

    let unsafe_and_target = r#"
extern "c" {
    fn free(p: *mut u8)
}
@gpu
fn kern() {}
fn bad_ops(p: *i32) {
    unsafe {
        *p = 1
        let _x = bitcast<i64>(1_i32)
    }
    let _f = free
    kern()
}
fn main() {}
"#;
    let d2 = check_src(unsafe_and_target);
    assert!(
        d2.iter().any(|d| d.code == "E0203"),
        "expected E0203 for write through *i32: {d2:?}"
    );
    assert!(
        d2.iter().any(|d| d.code == "E0202"),
        "expected E0202 for bitcast<i64>(i32): {d2:?}"
    );
    assert!(
        d2.iter().any(|d| d.code == "E0303"),
        "expected E0303 for extern fn value outside unsafe: {d2:?}"
    );
    assert!(
        d2.iter().any(|d| d.code == "E0302"),
        "expected E0302 for @cpu calling @gpu directly: {d2:?}"
    );

    let contract_move = r#"
struct Buf { id: i32 }
fn take(move b: Buf) -> i32 { return b.id }
fn bad_ensures(move b: Buf) -> i32
    ensures result == b.id
{
    return take(move b)
}
fn main() {}
"#;
    let d3 = check_src(contract_move);
    assert!(
        d3.iter().any(|d| d.code == "E0205"),
        "expected E0205 when ensures accesses variable moved in body: {d3:?}"
    );
}

#[test]
fn rejects_collection_get_on_non_copy_types() {
    let bad = r#"
struct Vec<T> { len: usize }
impl Vec<T> {
    pub fn new() -> Self { return Vec<T> { len: 0 } }
    pub fn get(self, idx: usize) -> T { panic("x") }
}
struct Owned { x: i32 }
impl Drop for Owned {
    pub fn drop(mut self) {}
}
fn bad(v: Vec<Owned>, vi: Vec<i32>) {
    let _o = v.get(0)
    let _ok = vi.get(0)
}
"#;
    let diags = check_src(bad);
    assert!(
        diags
            .iter()
            .any(|d| d.code == "E0202" && d.message.contains("Copy")),
        "expected E0202 requiring Copy for Vec.get on Drop type: {diags:?}"
    );
    assert_eq!(
        diags.iter().filter(|d| d.code == "E0202").count(),
        1,
        "Vec<i32>.get should be allowed: {diags:?}"
    );
}

#[test]
fn closes_block_multi_region_and_generic_struct_view_escapes() {
    let block_escape = r#"
fn main() {
    region outer = Arena.new(1024) {
        var out = outer.alloc<u8>(8)
        region inner = Arena.new(1024) {
            out = {
                let tmp = inner.alloc<u8>(8)
                tmp
            }
        }
    }
}
"#;
    let d1 = check_src(block_escape);
    assert!(
        d1.iter().any(|d| d.code == "E0301"),
        "expected E0301 when region view escapes via block tail: {d1:?}"
    );

    let multi_region = r#"
fn main() {
    region r1 = Arena.new(1024) {
        var outer = r1.alloc<u8>(4)
        var pair = (outer, outer)
        region r2 = Arena.new(1024) {
            let a = r1.alloc<u8>(4)
            let b = r2.alloc<u8>(4)
            let both = (a, b)
            pair = both
        }
    }
}
"#;
    let d2 = check_src(multi_region);
    assert!(
        d2.iter().any(|d| d.code == "E0301"),
        "expected E0301 when secondary region in tuple escapes: {d2:?}"
    );

    let generic_struct_view = r#"
struct Box<T> { val: T }
struct Bad { b: Box<view<r> u8> }
fn main() {}
"#;
    let d3 = check_src(generic_struct_view);
    assert!(
        d3.iter().any(|d| d.code == "E0301"),
        "expected E0301 for generic struct wrapping view<r> without <region R>: {d3:?}"
    );
}

#[test]
fn tracks_moves_in_calls_try_match_composite_move_and_skips_copy_fields() {
    let some_move = r#"
struct Buf { x: i32 }
fn main() {
    let b = Buf { x: 1 }
    let _o1 = Some(b)
    let _o2 = Some(b)
}
"#;
    let d1 = check_src(some_move);
    assert!(
        d1.iter().any(|d| d.code == "E0205"),
        "expected E0205 when moving Buf into Some twice: {d1:?}"
    );

    let try_move = r#"
struct Buf { x: i32 }
fn make() -> Buf ! i32 { return ok(Buf { x: 1 }) }
fn main() -> () ! i32 {
    let r = make()
    let _a = r?
    let _b = r?
    return ok(())
}
"#;
    let d2 = check_src(try_move);
    assert!(
        d2.iter().any(|d| d.code == "E0205"),
        "expected E0205 when moving non-Copy ErrorUnion via `?` twice: {d2:?}"
    );

    let composite_move = r#"
struct Buf { x: i32 }
fn take_pair(move p: (Buf, Buf)) {}
fn main() {
    let a = Buf { x: 1 }
    let b = Buf { x: 2 }
    take_pair(move (a, b))
    let _x = a.x
}
"#;
    let d3 = check_src(composite_move);
    assert!(
        d3.iter().any(|d| d.code == "E0205"),
        "expected E0205 after `move (a, b)`: {d3:?}"
    );

    let copy_fields_ok = r#"
struct Point { x: i32, y: i32 }
fn main() {
    let p = Point { x: 1, y: 2 }
    let _t = (p.x, p.y)
    let _sum = p.x + p.y
}
"#;
    let d4 = check_src(copy_fields_ok);
    assert!(
        d4.is_empty(),
        "copying i32 fields from non-Copy struct must not move them: {d4:?}"
    );

    let match_move = r#"
struct Buf { x: i32 }
fn main() {
    let opt = Some(Buf { x: 1 })
    match opt {
        Some(v) => {}
        None => {}
    }
    match opt {
        Some(v2) => {}
        None => {}
    }
}
"#;
    let d5 = check_src(match_move);
    assert!(
        d5.iter().any(|d| d.code == "E0205"),
        "expected E0205 when matching non-Copy Option twice by value: {d5:?}"
    );
}

#[test]
fn checks_closure_captures_destructured_borrows_shadowing_reslice_and_copy_send_impls() {
    let closure_moved = r#"
struct Buf { x: i32 }
fn take(move b: Buf) {}
fn main() {
    let b = Buf { x: 1 }
    take(move b)
    let _f = || { let _y = b.x }
}
"#;
    let d1 = check_src(closure_moved);
    assert!(
        d1.iter().any(|d| d.code == "E0205"),
        "expected E0205 when capturing moved var in closure: {d1:?}"
    );

    let destructured_borrow = r#"
fn bad(mut arr: Slice<i32>, other: Slice<i32>) {
    let (s, _) = (arr[0..2], 1)
    arr = other
    let _x = s[0]
}
fn main() {}
"#;
    let d2 = check_src(destructured_borrow);
    assert!(
        d2.iter().any(|d| d.code == "E0203"),
        "expected E0203 when mutating arr borrowed via destructured tuple: {d2:?}"
    );

    let shadow_ok = r#"
fn main(arr: Slice<i32>, other: Slice<i32>) {
    let _s = arr[0..2]
    if true {
        var arr = other
        arr = other
    }
}
"#;
    let d3 = check_src(shadow_ok);
    assert!(
        d3.is_empty(),
        "inner shadowed `arr` must not inherit outer borrow: {d3:?}"
    );

    let reslice_borrow = r#"
fn bad(mut arr: Slice<i32>, other: Slice<i32>) {
    var s = arr[0..4]
    s = s[1..3]
    arr = other
    let _x = s[0]
}
fn main() {}
"#;
    let d4 = check_src(reslice_borrow);
    assert!(
        d4.iter().any(|d| d.code == "E0203"),
        "expected E0203 when mutating arr after `s = s[1..3]`: {d4:?}"
    );

    let bad_copy_send = r#"
struct NonCopy { a: i32 }
struct BadCopy { inner: NonCopy }
impl Copy for BadCopy {}
struct BadSend { ptr: *mut u8 }
impl Send for BadSend {}
fn main() {}
"#;
    let d5 = check_src(bad_copy_send);
    assert_eq!(
        d5.iter().filter(|d| d.code == "E0403").count(),
        2,
        "expected two E0403 diagnostics for invalid impl Copy and impl Send: {d5:?}"
    );
}

#[test]
fn closes_unsafe_fn_pointer_and_if_mutability_upgrade_leaks() {
    let extern_fn_escape = r#"
extern "c" {
    fn c_free(p: *mut u8)
}
fn main() {
    var f = c_free
    unsafe { f = c_free }
    f(0 as *mut u8)
}
"#;
    let d1 = check_src(extern_fn_escape);
    assert!(
        d1.iter().filter(|d| d.code == "E0303").count() >= 2,
        "expected E0303 when calling extern fn pointer outside unsafe: {d1:?}"
    );

    let if_slice_upgrade = r#"
fn bad(cond: bool, mut a: MutSlice<u8>, b: Slice<u8>) {
    let _s: MutSlice<u8> = if cond { a } else { b }
}
fn bad_ptr(cond: bool, a: *mut u8, b: *u8) {
    let _p: *mut u8 = if cond { a } else { b }
}
fn main() {}
"#;
    let d2 = check_src(if_slice_upgrade);
    assert_eq!(
        d2.iter().filter(|d| d.code == "E0202").count(),
        2,
        "expected E0202 when assigning joined Slice/*u8 to MutSlice/*mut u8: {d2:?}"
    );
}

#[test]
fn preserves_impl_generics_self_type_args_and_qualified_generic_method_bounds() {
    let inferred_self_targs = r#"
struct Vec<T> { len: usize }
impl Vec<T> {
    pub fn new() -> Self { return Vec<T> { len: 0 } }
    pub fn get(self, idx: usize) -> T { panic("x") }
}
struct Owned { x: i32 }
impl Drop for Owned {
    pub fn drop(mut self) {}
}
fn main() {
    let v = Vec<Owned>.new()
    let _o = v.get(0)
}
"#;
    let d1 = check_src(inferred_self_targs);
    assert!(
        d1.iter()
            .any(|d| d.code == "E0202" && d.message.contains("Copy")),
        "expected E0202 from inferred Vec<Owned>.new() Self type args: {d1:?}"
    );

    let qualified_bounds = r#"
trait Marker {}
struct Good {}
impl Marker for Good {}
struct Bad {}

struct A {}
impl A {
    pub fn run<T: Marker>(x: T) {}
}
struct B {}
impl B {
    pub fn run<U>(x: U) {}
}
fn main() {
    A.run<Bad>(Bad {})
    B.run<Bad>(Bad {})
}
"#;
    let d2 = check_src(qualified_bounds);
    assert_eq!(
        d2.iter().filter(|d| d.code == "E0404").count(),
        1,
        "expected exactly one E0404 for A.run<Bad> (not overwritten by B.run): {d2:?}"
    );
}

#[test]
fn checks_error_union_context_loop_break_closure_ret_bitwise_and_casts() {
    let ok_local_ctx = r#"
fn main() {
    let _a: bool ! u8 = ok(true)
    let _b: bool ! u8 = err(1_u8)
    let _c: i32 = (|x: i32| -> i32 { x + 1 })(41)
}
"#;
    let d1 = check_src(ok_local_ctx);
    assert!(
        d1.is_empty(),
        "expected valid local ok/err and tail closure: {d1:?}"
    );

    let bad_cases = r#"
fn ambig() -> i32 ! i32 {
    return 1
}
fn loop_breaks() -> i32 {
    loop {
        break
    }
}
fn main() {
    let _bad_ok: bool ! u8 = ok(99)
    let _bad_cl = |x: i32| -> i32 { let _y = x }
    let _bad_bit = 1.0 & 2.0
    let _bad_cast = "hi" as i32
}
"#;
    let d2 = check_src(bad_cases);
    assert_eq!(
        d2.iter().filter(|d| d.code == "E0202").count(),
        6,
        "expected 6 E0202 diagnostics for ambig return, loop break, bad ok, bad closure, float bitwise, invalid cast: {d2:?}"
    );
}

#[test]
fn generic_trait_impl_checks_substituted_signatures() {
    let ok_src = r#"
trait Transform<T, U> {
    fn apply(self, x: T) -> U
}

struct Scale {
    factor: i32,
}

impl Transform<i32, i32> for Scale {
    pub fn apply(self, x: i32) -> i32 {
        return x * self.factor
    }
}
"#;
    let d_ok = check_src(ok_src);
    assert!(
        d_ok.is_empty(),
        "expected valid generic trait impl: {d_ok:?}"
    );

    let bad_src = r#"
trait Transform<T, U> {
    fn apply(self, x: T) -> U
}

struct BadScale {}

impl Transform<i32, str> for BadScale {
    pub fn apply(self, x: bool) -> i32 {
        return 0
    }
}
"#;
    let d_bad = check_src(bad_src);
    assert_eq!(
        d_bad.iter().filter(|d| d.code == "E0403").count(),
        2,
        "expected 2 E0403 diagnostics for param and return type mismatch: {d_bad:?}"
    );
}

#[test]
fn try_operator_auto_converts_via_from_trait() {
    let ok_src = r#"
enum DbError {
    Down
}
enum IoError {
    NotFound
}
enum AppError {
    Db(DbError),
    Io(IoError),
}

impl From<DbError> for AppError {
    fn from(val: DbError) -> AppError {
        return AppError.Db(val)
    }
}

impl From<IoError> for AppError {
    fn from(val: IoError) -> AppError {
        return AppError.Io(val)
    }
}

fn query() -> i32 ! DbError {
    return err(DbError.Down)
}

fn read_cfg() -> i32 ! IoError {
    return err(IoError.NotFound)
}

fn run() -> i32 ! AppError {
    let a = query()?
    let b = read_cfg()?
    return ok(a + b)
}
"#;
    let (tokens, lex_diags) = Lexer::new("test.zev", ok_src).tokenize();
    assert!(lex_diags.is_empty(), "lex errors: {lex_diags:?}");
    let (prog, parse_diags) = Parser::new("test.zev", &tokens).parse_program();
    assert!(parse_diags.is_empty(), "parse errors: {parse_diags:?}");
    let typed = crate::check_program_typed("test.zev", &prog);
    assert!(
        typed.diagnostics.is_empty(),
        "expected valid From<E> ? conversions: {:?}",
        typed.diagnostics
    );
    assert_eq!(
        typed.try_conversions.len(),
        2,
        "expected 2 recorded try_conversions"
    );

    let bad_src = r#"
enum NetError {
    Timeout
}
enum AppError {
    Other
}
fn ping() -> i32 ! NetError {
    return err(NetError.Timeout)
}
fn run() -> i32 ! AppError {
    let x = ping()?
    return ok(x)
}
"#;
    let d_bad = check_src(bad_src);
    assert_eq!(
        d_bad.iter().filter(|d| d.code == "E0206").count(),
        1,
        "expected 1 E0206 diagnostic when From<NetError> for AppError is missing: {d_bad:?}"
    );
}

#[test]
fn enum_match_bindings_are_typed_and_exhaustive() {
    let ok_src = r#"
enum Msg {
    Code(i32),
    Pair(i32, bool),
    Empty,
}

fn handle(m: Msg) -> i32 {
    match m {
        Msg.Code(c) => return c + 1,
        Msg.Pair(n, flag) => {
            if flag { return n }
            return 0
        },
        Msg.Empty => return -1,
    }
}
"#;
    let d_ok = check_src(ok_src);
    assert!(d_ok.is_empty(), "expected typed enum match to pass: {d_ok:?}");

    let bad_src = r#"
enum Msg {
    Code(i32),
    Empty,
}

fn handle(m: Msg) -> i32 {
    match m {
        Msg.Code(c) => {
            let bad: bool = c
            return 0
        },
    }
}
"#;
    let d_bad = check_src(bad_src);
    assert!(
        d_bad.iter().any(|d| d.code == "E0202" && d.message.contains("expected `bool`, found `i32`")),
        "expected typed payload mismatch on `c: i32`: {d_bad:?}"
    );
    assert!(
        d_bad.iter().any(|d| d.code == "E0202" && d.message.contains("missing variant `Empty`")),
        "expected non-exhaustive match diagnostic for `Empty`: {d_bad:?}"
    );
}

#[test]
fn phase2_region_shadowing_drop_in_arena_and_escape_paths() {
    let shadowed_escape = r#"
fn f() {
    region r = Arena.new(1024) {
        var outer = r.alloc<u8>(4)
        region r = Arena.new(1024) {
            let inner = r.alloc<u8>(4)
            outer = inner
        }
    }
}
"#;
    let d1 = check_src(shadowed_escape);
    assert!(
        d1.iter().any(|d| d.code == "E0301"),
        "expected E0301 for shadowed region escape: {d1:?}"
    );

    let drop_in_arena = r#"
struct Owned {
    x: i32,
}
impl Drop for Owned {
    fn drop(mut self) {}
}
fn f() {
    region r = Arena.new(1024) {
        let items = r.alloc<Owned>(2)
    }
}
"#;
    let d2 = check_src(drop_in_arena);
    assert!(
        d2.iter().any(|d| d.code == "E0301" && d.message.contains("Drop")),
        "expected E0301 for Drop type in arena: {d2:?}"
    );

    let local_as_slice = r#"
struct Vec<T> { ptr: *mut T, len: usize, cap: usize }
impl Vec<T> {
    fn new() -> Vec<T> { unsafe { return Vec<T> { ptr: 0 as *mut T, len: 0, cap: 0 } } }
    fn as_slice(self) -> Slice<T> { unsafe { return Slice<T>.from_raw(self.ptr as *T, self.len) } }
}
fn bad() -> Slice<u8> {
    let v = Vec<u8>.new()
    return v.as_slice()
}
"#;
    let d3 = check_src(local_as_slice);
    assert!(
        d3.iter().any(|d| d.code == "E0301"),
        "expected E0301 for returning local Vec.as_slice(): {d3:?}"
    );
}

#[test]
fn phase2_closure_mut_capture_partial_move_and_unsafe_boundaries() {
    let esc_mut_closure = r#"
fn bad() -> fn() -> i32 {
    var x: i32 = 1
    return || {
        x += 1
        return x
    }
}
"#;
    let d1 = check_src(esc_mut_closure);
    assert!(
        d1.iter().any(|d| d.code == "E0301"),
        "expected E0301 for escaping mutable stack capture: {d1:?}"
    );

    let partial_drop = r#"
struct Inner { v: i32 }
struct Holder { a: Inner, b: i32 }
impl Drop for Holder {
    fn drop(mut self) {}
}
fn bad(move h: Holder) -> Inner {
    return h.a
}
"#;
    let d2 = check_src(partial_drop);
    assert!(
        d2.iter().any(|d| d.code == "E0205"),
        "expected E0205 for partial move out of Drop struct: {d2:?}"
    );

    let unsafe_bypass = r#"
fn bad(x: usize) -> str {
    let s = Slice<u8>.from_raw(0 as *u8, 0)
    return x as str
}
"#;
    let d3 = check_src(unsafe_bypass);
    assert!(
        d3.iter().filter(|d| d.code == "E0303").count() >= 2,
        "expected E0303 for Slice.from_raw and int as str outside unsafe: {d3:?}"
    );
}

#[test]
fn prelude_print_gpu_isolation_and_dx_ergonomics() {
    let ok_src = r#"
struct String { ptr: *mut u8, len: usize, cap: usize }
struct Vec<T> { ptr: *mut T, len: usize, cap: usize }
enum MyErr { Fail }

fn bare_ret(x: i32) -> i32 ! MyErr {
    if x < 0 {
        return MyErr.Fail
    }
    return x * 2
}

fn implicit_ok_unit() -> () ! MyErr {
    println("hi")
    print("there")
    eprintln("err")
}

fn cmp_strings(a: String, b: String) -> bool {
    let v = Vec.from([1, 2, 3])
    return a == "hello" and a == b
}
"#;
    let d_ok = check_src(ok_src);
    assert!(d_ok.is_empty(), "expected valid DX ergonomics: {d_ok:?}");

    let gpu_src = r#"
@gpu
fn kernel() {
    println("bad")
}
"#;
    let d_gpu = check_src(gpu_src);
    assert!(
        d_gpu.iter().any(|d| d.code == "E0302"),
        "expected E0302 for println in @gpu fn: {d_gpu:?}"
    );
}
