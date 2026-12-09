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
        String::from_utf8_lossy(&out.stdout).trim(),
        "d2\nd1\n99\nmain_done"
    );
}

#[test]
fn llvm_big_struct_in_error_union_and_enum_and_closure() {
    let src = r#"
    use std.io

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
        String::from_utf8_lossy(&out.stdout).trim(),
        "loop_defer\nouter_defer\n7"
    );
}

#[test]
fn llvm_logical_and_or_short_circuits() {
    let src = r#"
    use std.io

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
        String::from_utf8_lossy(&out.stdout).trim(),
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

