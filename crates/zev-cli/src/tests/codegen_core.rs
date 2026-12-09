use super::*;

#[test]
fn builds_and_runs_native_binary() {
    let src = r#"module app.hello

use std.io

@align(64)
struct Player {
hp: u32
score: u32
}

fn take_damage(mut p: Player, amount: u32) {
if p.hp > amount {
    p.hp -= amount
} else {
    p.hp = 0
}
}

fn main() {
defer io.println("cleanup complete (defer)")

var hero = Player {
    hp: 100,
    score: 0,
}

for round in 1..=3 {
    take_damage(mut hero, 25)
    hero.score += (round as u32) * 10
}

io.println(hero.hp)
io.println(hero.score)
}
"#;
    let prog = parse_ok(src);
    let diags = check_program("hello.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = std::env::temp_dir().join(format!("zev_test_bin_{}", std::process::id()));
    compile_to_native(&prog, &out_bin, false).expect("native build failed");
    let output = Command::new(&out_bin)
        .output()
        .expect("failed to run built binary");
    let _ = fs::remove_file(&out_bin);

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("25\n"), "unexpected stdout: {stdout}");
    assert!(stdout.contains("60\n"), "unexpected stdout: {stdout}");
    assert!(
        stdout.contains("cleanup complete (defer)"),
        "unexpected stdout: {stdout}"
    );
}

#[test]
fn builds_and_runs_region_arena() {
    let src = r#"
    use std.io

    fn sum_in_region() -> u32 {
        var total: u32 = 0
        region scratch = Arena.new(4096) {
            var buf = scratch.alloc<u32>(5)
            for i in 0..5 {
                buf[i] = (i as u32) * 10
            }
            for i in 0..5 {
                total += buf[i]
            }
        }
        return total
    }

    fn main() {
        let res = sum_in_region()
        io.println(res)
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("region_test.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = std::env::temp_dir().join(format!("zev_region_bin_{}", std::process::id()));
    compile_to_native(&prog, &out_bin, false).expect("region build failed");
    let output = Command::new(&out_bin)
        .output()
        .expect("failed to run region binary");
    let _ = fs::remove_file(&out_bin);

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.trim(), "100");
}

#[test]
fn builds_and_runs_error_union_try_and_match() {
    let src = r#"
    use std.io

    enum MathError {
        DivByZero
        NegativeInput
    }

    fn safe_div(a: i32, b: i32) -> i32 ! MathError {
        if b == 0 {
            return MathError.DivByZero
        }
        return a / b
    }

    fn compute(x: i32, y: i32) -> i32 ! MathError {
        if x < 0 {
            return MathError.NegativeInput
        }
        let q = safe_div(x, y)?
        return q + 10
    }

    enum Packet {
        Ping
        Move(x: i32, y: i32)
    }

    fn main() {
        match compute(100, 4) {
            ok(v) => io.println(v)
            err(_) => io.println(-1)
        }
        match compute(100, 0) {
            ok(v) => io.println(v)
            err(_) => io.println(-99)
        }
        let p = Packet.Move(7, 8)
        match p {
            Packet.Ping => io.println(0)
            Packet.Move(x, y) => io.println(x + y)
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("err_test.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = std::env::temp_dir().join(format!("zev_err_bin_{}", std::process::id()));
    compile_to_native(&prog, &out_bin, false).expect("error-union build failed");
    let output = Command::new(&out_bin).output().expect("failed to run error-union binary");
    let _ = fs::remove_file(&out_bin);

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.trim(), "35\n-99\n15");
}

#[test]
fn builds_and_runs_slice_subslices_and_iteration() {
    let src = r#"
    use std.io

    fn sum_slice(s: Slice<u32>) -> u32 {
        var acc: u32 = 0
        for v in s {
            acc += v
        }
        return acc
    }

    fn main() {
        region r = Arena.new(4096) {
            var buf = r.alloc<u32>(5)
            for i in 0..5 {
                buf[i] = (i as u32) + 1
            }
            let sub = buf[1..4]
            io.println(sub.len())
            io.println(sum_slice(sub))
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("slice_test.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = std::env::temp_dir().join(format!("zev_slice_bin_{}", std::process::id()));
    compile_to_native(&prog, &out_bin, false).expect("slice build failed");
    let output = Command::new(&out_bin).output().expect("failed to run slice binary");
    let _ = fs::remove_file(&out_bin);

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.trim(), "3\n9");
}

#[test]
fn builds_and_runs_impl_methods_and_self() {
    let src = r#"
    use std.io

    struct Counter {
        value: u32
    }

    impl Counter {
        pub fn new(start: u32) -> Self {
            return Counter { value: start }
        }

        pub fn add(mut self, delta: u32) {
            self.value += delta
        }

        pub fn get(self) -> u32 {
            return self.value
        }
    }

    fn main() {
        var c = Counter.new(10)
        c.add(32)
        io.println(c.get())
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("impl_test.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = std::env::temp_dir().join(format!("zev_impl_bin_{}", std::process::id()));
    compile_to_native(&prog, &out_bin, false).expect("impl build failed");
    let output = Command::new(&out_bin).output().unwrap();
    let _ = fs::remove_file(&out_bin);

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
}

#[test]
fn builds_and_runs_extern_c_ffi() {
    let src = r#"
    use std.io

    extern "c" {
        fn abs(x: i32) -> i32
        fn strlen(s: str) -> usize
    }

    @repr("c")
    struct CPoint {
        x: i32
        y: i32
    }

    fn main() {
        let p = CPoint { x: 1, y: 2 }
        var a: i32 = 0
        var n: usize = 0
        unsafe {
            a = abs(-42)
            n = strlen("hello Zev")
        }
        io.println(a + p.x)
        io.println(n)
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("ffi_test.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = std::env::temp_dir().join(format!("zev_ffi_bin_{}", std::process::id()));
    compile_to_native(&prog, &out_bin, false).expect("ffi build failed");
    let output = Command::new(&out_bin).output().unwrap();
    let _ = fs::remove_file(&out_bin);

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "43\n9");
}

#[test]
fn builds_and_runs_contracts_requires_and_ensures() {
    let ok_src = r#"
    use std.io

    fn withdraw(balance: u64, amount: u64) -> u64
        requires amount <= balance
        ensures result <= balance
    {
        return balance - amount
    }

    fn main() {
        io.println(withdraw(100, 35))
    }
    "#;
    let prog = parse_ok(ok_src);
    let diags = check_program("contract_ok.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = std::env::temp_dir().join(format!("zev_contract_ok_{}", std::process::id()));
    compile_to_native(&prog, &out_bin, false).expect("contract build failed");
    let output = Command::new(&out_bin).output().unwrap();
    let _ = fs::remove_file(&out_bin);
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "65");

    let bad_src = r#"
    fn withdraw(balance: u64, amount: u64) -> u64
        requires amount <= balance
    {
        return balance - amount
    }
    fn main() {
        let _ = withdraw(10, 50)
    }
    "#;
    let bad_prog = parse_ok(bad_src);
    let bad_bin = std::env::temp_dir().join(format!("zev_contract_bad_{}", std::process::id()));
    compile_to_native(&bad_prog, &bad_bin, false).expect("contract bad build failed");
    let bad_out = Command::new(&bad_bin).output().unwrap();
    let _ = fs::remove_file(&bad_bin);
    assert!(!bad_out.status.success());
    let stderr = String::from_utf8_lossy(&bad_out.stderr);
    assert!(stderr.contains("contract `requires` failed"), "{stderr}");
}

#[test]
fn builds_and_runs_generics_monomorphization() {
    let src = r#"
    use std.io

    struct Box<T> {
        val: T
    }

    impl Box<T> {
        pub fn new(v: T) -> Self {
            return Box<T> { val: v }
        }

        pub fn get(self) -> T {
            return self.val
        }
    }

    struct Pair<A, B> {
        first: A
        second: B
    }

    fn pick_max<T>(a: T, b: T) -> T {
        if a > b {
            return a
        }
        return b
    }

    fn wrap_max<T>(a: T, b: T) -> Box<T> {
        let m = pick_max<T>(a, b)
        return Box<T>.new(m)
    }

    fn main() {
        let m1 = pick_max(12, 42)
        let m2 = pick_max<u64>(100, 77)
        let b = wrap_max<i32>(5, 19)
        let p = Pair<i32, bool> { first: b.get(), second: true }
        io.println(m1)
        io.println(m2)
        io.println(p.first)
        if p.second {
            io.println(1)
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("generics.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_generics_bin_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("generics build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "42\n100\n19\n1"
    );
}

#[test]
fn builds_and_runs_trait_impl() {
    let src = r#"
    use std.io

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

        pub fn perimeter(self) -> i32 {
            return 2 * (self.w + self.h)
        }
    }

    fn main() {
        let r = Rect { w: 4, h: 7 }
        io.println(r.area())
        io.println(r.perimeter())
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("trait_ok.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_trait_bin_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("trait build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "28\n22");
}

#[test]
fn builds_and_runs_generic_trait_bound() {
    let src = r#"
    use std.io

    trait Area {
        fn area(self) -> i32
    }

    struct Square {
        side: i32
    }

    impl Area for Square {
        pub fn area(self) -> i32 {
            return self.side * self.side
        }
    }

    fn double_area<T: Area>(shape: T) -> i32 {
        return shape.area() * 2
    }

    fn main() {
        let s = Square { side: 5 }
        io.println(double_area(s))
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("trait_bound_ok.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_tbound_bin_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("trait bound build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "50");
}

#[test]
fn builds_and_runs_closures_with_captures() {
    let src = r#"
    use std.io

    fn main() {
        let factor = 3
        let offset = 7
        let transform = |x: i32| -> i32 {
            return x * factor + offset
        }
        let a = transform(10)
        let b = transform(4)
        io.println(a)
        io.println(b)
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("closure_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_closure_bin_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("closure build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "37\n19");
}

#[test]
fn builds_and_runs_direct_llvm_ir_backend() {
    let src = r#"
    use std.io

    fn fib(n: i32) -> i32 {
        if n <= 1 {
            return n
        }
        var a = 0
        var b = 1
        var i = 2
        while i <= n {
            let next = a + b
            a = b
            b = next
            i = i + 1
        }
        return b
    }

    fn main() {
        io.println(fib(10))
        io.println("llvm_ok")
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("llvm_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let dir = std::env::temp_dir().join(format!("zev_llvm_test_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let ll_path = dir.join("out.ll");
    let bin_path = dir.join("out_bin");

    compile_with_options(
        &prog,
        &ll_path,
        &BuildOptions {
            emit_llvm_only: true,
            ..Default::default()
        },
    )
    .expect("emit-llvm failed");

    let status = Command::new("clang")
        .arg("-O3")
        .arg("-x")
        .arg("ir")
        .arg(&ll_path)
        .arg("-o")
        .arg(&bin_path)
        .status()
        .unwrap();
    assert!(status.success(), "clang failed to compile .ll");

    let out = Command::new(&bin_path).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "55\nllvm_ok");
}

#[test]
fn builds_and_runs_llvm_unsigned_and_float() {
    let src = r#"
    use std.io

    fn main() {
        let x: u64 = 0x9e3779b97f4a7c15
        let shifted = x >> 12
        let f = 3.5 * 2.0 + 1.5
        io.println(shifted)
        io.println(f)
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("llvm_uf.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_llvm_uf_{}", std::process::id()));
    compile_with_options(
        &prog,
        &bin,
        &BuildOptions {
            use_llvm: true,
            release: true,
            ..Default::default()
        },
    )
    .expect("llvm build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "2783377641436327\n8.5"
    );
}

#[test]
fn builds_and_runs_tuples_and_destructuring() {
    let src = r#"
    use std.io

    fn swap_pair(a: i32, b: i32) -> (i32, i32) {
        return (b, a)
    }

    fn main() {
        let (x, y) = swap_pair(10, 20)
        let ((nested, _), flag) = ((x + 1, 999), true)
        io.println(x)
        io.println(y)
        io.println(nested)
        if flag {
            io.println(99)
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("tuple_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_tuple_bin_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("tuple build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "20\n10\n21\n99"
    );
}

#[test]
fn builds_and_runs_llvm_structs() {
    let src = r#"
    use std.io

    struct Vec2 {
        x: i32
        y: i32
    }

    fn dot(a: Vec2, b: Vec2) -> i32 {
        return a.x * b.x + a.y * b.y
    }

    fn main() {
        let a = Vec2 { x: 3, y: 4 }
        let b = Vec2 { x: 5, y: 6 }
        io.println(dot(a, b))
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("llvm_struct.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_llvm_struct_{}", std::process::id()));
    compile_with_options(
        &prog,
        &bin,
        &BuildOptions {
            use_llvm: true,
            release: true,
            ..Default::default()
        },
    )
    .expect("llvm struct build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "39");
}

#[test]
fn builds_and_runs_higher_order_fn_params() {
    let src = r#"
    use std.io

    fn apply_twice(x: i32, f: fn(i32) -> i32) -> i32 {
        return f(f(x))
    }

    fn main() {
        let offset = 3
        let add_off = |v: i32| -> i32 {
            return v + offset
        }
        let r1 = apply_twice(10, add_off)
        let r2 = apply_twice(5, |v: i32| -> i32 { return v * 2 })
        io.println(r1)
        io.println(r2)
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("hof_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_hof_bin_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("hof build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "16\n20");
}

#[test]
fn builds_and_runs_returning_closure_and_struct_fn_field() {
    let src = r#"
    use std.io

    struct Handler {
        cb: fn(i32) -> i32
    }

    fn make_adder(k: i32) -> fn(i32) -> i32 {
        return |x: i32| -> i32 {
            return x + k
        }
    }

    fn main() {
        let add5 = make_adder(5)
        let h = Handler { cb: make_adder(10) }
        io.println(add5(7))
        io.println(h.cb(7))
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("ret_closure.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_ret_closure_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("ret closure build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "12\n17");
}

#[test]
fn builds_and_runs_llvm_region_slice_and_impl() {
    let src = r#"
    use std.io

    struct Counter {
        val: i32
    }

    impl Counter {
        pub fn new(v: i32) -> Self {
            return Counter { val: v }
        }

        pub fn add(mut self, d: i32) {
            self.val += d
        }

        pub fn get(self) -> i32 {
            return self.val
        }
    }

    fn sum_slice(s: Slice<i32>) -> i32 {
        var acc = 0
        var i: usize = 0
        while i < s.len() {
            acc += s[i]
            i = i + 1
        }
        return acc
    }

    fn main() {
        var c = Counter.new(10)
        c.add(5)
        io.println(c.get())

        region r = Arena.new(4096) {
            var nums = r.alloc<i32>(3)
            nums[0] = 10
            nums[1] = 20
            nums[2] = 30
            io.println(sum_slice(nums))
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("llvm_full.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_llvm_full_{}", std::process::id()));
    compile_with_options(
        &prog,
        &bin,
        &BuildOptions {
            use_llvm: true,
            release: true,
            ..Default::default()
        },
    )
    .expect("llvm full build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "15\n60");
}

#[test]
fn llvm_ir_compiles_and_runs_enum_match_and_error_unions() {
    let src = r#"
    use std.io

    enum Shape {
        Point
        Square(i32)
        Rect(i32, i32)
    }

    fn area(s: Shape) -> i32 {
        return match s {
            Shape.Point => 0,
            Shape.Square(side) => side * side,
            Shape.Rect(w, h) => w * h,
        }
    }

    fn div_safe(a: i32, b: i32) -> i32 ! i32 {
        if b == 0 {
            return err(1)
        }
        return ok(a / b)
    }

    fn double_div(a: i32, b: i32) -> i32 ! i32 {
        let q = div_safe(a, b)?
        return ok(q * 2)
    }

    fn main() {
        let p = Shape.Point
        let sq = Shape.Square(5)
        let rc = Shape.Rect(3, 4)
        io.println(area(p))
        io.println(area(sq))
        io.println(area(rc))

        let r1 = double_div(20, 2)
        match r1 {
            ok(v) => io.println(v),
            err(e) => io.println(-e),
        }

        let r2 = double_div(20, 0)
        match r2 {
            ok(v) => io.println(v),
            err(e) => io.println(-e),
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("llvm_enum.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_llvm_enum_{}", std::process::id()));
    compile_with_options(
        &prog,
        &bin,
        &BuildOptions {
            use_llvm: true,
            release: true,
            ..Default::default()
        },
    )
    .expect("llvm enum/match build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "0\n25\n12\n20\n-1");
}

#[test]
fn llvm_ir_compiles_and_runs_closures() {
    let src = r#"
    use std.io

    fn apply(f: fn(i32) -> i32, x: i32) -> i32 {
        return f(x)
    }

    fn make_mul(m: i32) -> fn(i32) -> i32 {
        return |x: i32| -> i32 {
            return x * m
        }
    }

    fn main() {
        let k = 10
        let add_k = |x: i32| -> i32 {
            return x + k
        }
        io.println(add_k(5))
        io.println(apply(add_k, 32))

        let times3 = make_mul(3)
        io.println(times3(7))
        io.println(apply(times3, 9))
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("llvm_closure.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_llvm_closure_{}", std::process::id()));
    compile_with_options(
        &prog,
        &bin,
        &BuildOptions {
            use_llvm: true,
            release: true,
            ..Default::default()
        },
    )
    .expect("llvm closure build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "15\n42\n21\n27");
}

