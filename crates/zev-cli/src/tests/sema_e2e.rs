use super::*;

#[test]
fn rejects_use_after_move_and_intent_mismatch() {
    let diags = check_diags(
        r#"
        struct Packet {
            id: u32
        }
        fn consume(move p: Packet) {}
        fn main() {
            let p = Packet { id: 1 }
            consume(move p)
            let x = p
        }
        "#,
    );
    assert!(diags.iter().any(|d| d.code == "E0205"), "{diags:?}");

    let intent_diags = check_diags(
        r#"
        fn bump(mut x: u32) {}
        fn main() {
            var n: u32 = 1
            bump(n)
        }
        "#,
    );
    assert!(
        intent_diags.iter().any(|d| d.code == "E0204"),
        "{intent_diags:?}"
    );
}

#[test]
fn rejects_escaping_view_and_gpu_host_call() {
    let view_diags = check_diags(
        r#"
        struct BadHeader {
            path: view Slice<u8>
        }
        "#,
    );
    assert!(
        view_diags.iter().any(|d| d.code == "E0301"),
        "{view_diags:?}"
    );

    let gpu_diags = check_diags(
        r#"
        use std.io
        @gpu
        fn bad_kernel() {
            io.println("hi")
        }
        "#,
    );
    assert!(gpu_diags.iter().any(|d| d.code == "E0302"), "{gpu_diags:?}");
}

#[test]
fn rejects_region_escape() {
    let diags = check_diags(
        r#"
        fn bad() -> u32 {
            region scratch = Arena.new(1024) {
                let buf = scratch.alloc<u32>(4)
                return buf
            }
        }
        "#,
    );
    assert!(diags.iter().any(|d| d.code == "E0301"), "{diags:?}");
}

#[test]
fn rejects_extern_call_outside_unsafe() {
    let diags = check_diags(
        r#"
        extern "c" {
            fn abs(x: i32) -> i32
        }
        fn main() {
            let y = abs(-42)
        }
        "#,
    );
    assert!(diags.iter().any(|d| d.code == "E0303"), "{diags:?}");
}

#[test]
fn rejects_incomplete_trait_impl() {
    let src = r#"
    trait Area {
        fn area(self) -> i32
        fn perimeter(self) -> i32
    }

    struct Rect {
        w: i32
        h: i32
    }

    impl Area for Rect {
        pub fn area(self) -> i32 {
            return self.w * self.h
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("trait_err.zev", &prog);
    assert!(
        diags.iter().any(|d| d.code == "E0402"),
        "expected E0402 missing_trait_method, got {diags:?}"
    );
}

#[test]
fn rejects_unsatisfied_trait_bound() {
    let src = r#"
    trait Area {
        fn area(self) -> i32
    }

    struct Point {
        x: i32
        y: i32
    }

    fn double_area<T: Area>(shape: T) -> i32 {
        return shape.area() * 2
    }

    fn main() {
        let p = Point { x: 1, y: 2 }
        let _ = double_area<Point>(p)
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("trait_bound_err.zev", &prog);
    assert!(
        diags.iter().any(|d| d.code == "E0404"),
        "expected E0404 trait_bound_not_satisfied, got {diags:?}"
    );
}

#[test]
fn rejects_trait_method_type_mismatch() {
    let src = r#"
    trait Scale {
        fn scale(self, factor: i32) -> i32
    }

    struct Boxed {
        v: i32
    }

    impl Scale for Boxed {
        pub fn scale(self, factor: bool) -> i32 {
            return self.v
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("trait_sig_err.zev", &prog);
    assert!(
        diags.iter().any(|d| d.code == "E0403"),
        "expected E0403 trait_signature_mismatch, got {diags:?}"
    );
}

#[test]
fn sema_rejects_call_aliasing_and_loop_move() {
    let alias_src = r#"
    fn swap_add(mut a: i32, b: i32) -> i32 {
        a = a + b
        return a
    }
    fn main() {
        var x: i32 = 10
        let _ = swap_add(mut x, x)
    }
    "#;
    let alias_diags = check_program("alias.zev", &parse_ok(alias_src));
    assert!(
        alias_diags.iter().any(|d| d.message.contains("mutably borrowed")),
        "expected aliasing error, got {alias_diags:?}"
    );

    let loop_move_src = r#"
    struct Boxed { v: i32 }
    fn take(move b: Boxed) -> i32 { return b.v }
    fn main() {
        let b = Boxed { v: 1 }
        for _ in 0..3 {
            let _ = take(move b)
        }
    }
    "#;
    let loop_diags = check_program("loop_move.zev", &parse_ok(loop_move_src));
    assert!(
        loop_diags.iter().any(|d| d.message.contains("inside a loop")),
        "expected loop move error, got {loop_diags:?}"
    );
}

#[test]
fn sema_allows_disjoint_branch_moves() {
    let ok_src = r#"
    struct Boxed { v: i32 }
    fn take(move b: Boxed) -> i32 { return b.v }
    fn main() {
        let b = Boxed { v: 7 }
        if true {
            let _ = take(move b)
        } else {
            let _ = take(move b)
        }
    }
    "#;
    let ok_diags = check_program("branch_ok.zev", &parse_ok(ok_src));
    assert!(ok_diags.is_empty(), "expected no errors on disjoint branch moves, got {ok_diags:?}");

    let err_src = r#"
    struct Boxed { v: i32 }
    fn take(move b: Boxed) -> i32 { return b.v }
    fn main() {
        let b = Boxed { v: 7 }
        if true {
            let _ = take(move b)
        }
        let _ = take(move b)
    }
    "#;
    let err_diags = check_program("branch_err.zev", &parse_ok(err_src));
    assert!(
        err_diags.iter().any(|d| d.code == "E0205"),
        "expected USE_AFTER_MOVE after conditional move, got {err_diags:?}"
    );
}

#[test]
fn sema_match_branch_move_merging() {
    let ok_src = r#"
    enum Choice { A, B }
    struct Boxed { v: i32 }
    fn take(move b: Boxed) -> i32 { return b.v }
    fn run(c: Choice) -> i32 {
        let b = Boxed { v: 5 }
        return match c {
            Choice.A => take(move b),
            Choice.B => take(move b),
        }
    }
    "#;
    let ok_diags = check_program("match_ok.zev", &parse_ok(ok_src));
    assert!(ok_diags.is_empty(), "expected no errors on disjoint match moves, got {ok_diags:?}");

    let err_src = r#"
    enum Choice { A, B }
    struct Boxed { v: i32 }
    fn take(move b: Boxed) -> i32 { return b.v }
    fn run(c: Choice) -> i32 {
        let b = Boxed { v: 5 }
        let _ = match c {
            Choice.A => take(move b),
            Choice.B => 0,
        }
        return take(move b)
    }
    "#;
    let err_diags = check_program("match_err.zev", &parse_ok(err_src));
    assert!(
        err_diags.iter().any(|d| d.code == "E0205"),
        "expected USE_AFTER_MOVE after partial match move, got {err_diags:?}"
    );
}

