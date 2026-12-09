use std::fs;
use std::process::Command;

use super::*;
use zev_codegen::{
    compile_benches_to_native, compile_lib_with_options, compile_to_native, compile_with_options,
    BuildOptions,
};
use zev_sema::check_program;
use zev_syntax::{
    ast, format_program, load_program_with_deps, load_program_with_imports, Lexer, Parser,
};

fn parse_ok(src: &str) -> ast::Program {
    let (tokens, lex_diags) = Lexer::new("test.zev", src).tokenize();
    assert!(lex_diags.is_empty(), "lex errors: {lex_diags:?}");
    let (prog, parse_diags) = Parser::new("test.zev", &tokens).parse_program();
    assert!(parse_diags.is_empty(), "parse errors: {parse_diags:?}");
    prog
}

#[test]
fn parses_basic_function_and_intents() {
    let prog = parse_ok(
        r#"
        module app
        use std.io

        fn damage(mut hp: u32, amount: u32) -> u32 {
            return hp - amount
        }

        fn main() {
            var hp: u32 = 100
            let next = damage(mut hp, 25)
            io.println(next)
        }
        "#,
    );
    assert_eq!(prog.items.len(), 2);
}

#[test]
fn parses_region_struct_and_error_union() {
    let prog = parse_ok(
        r#"
        struct HttpRequest<region R> {
            path: view<R> Slice<u8>
        }

        fn parse_req(buf: Slice<u8>) -> u64 ! HttpError
            requires buf.len() > 0
        {
            region scratch = Arena.new(64 * 1024)? {
                let x = buf[0] as u64
                return x
            }
        }
        "#,
    );
    assert_eq!(prog.items.len(), 2);
}

#[test]
fn formats_and_is_idempotent() {
    let messy = r#"module app
use std.io
fn add(a:i32,b:i32)->i32{return a+b}
fn main(){let x=add(1,2)
io.println(x)}
"#;
    let prog1 = parse_ok(messy);
    let fmt1 = format_program(&prog1);
    let prog2 = parse_ok(&fmt1);
    let fmt2 = format_program(&prog2);
    assert_eq!(fmt1, fmt2);
    assert!(fmt1.contains("fn add(a: i32, b: i32) -> i32 {"));
}

#[test]
fn fmt_roundtrip_examples() {
    let vision_sample = r#"module vision.pipeline

use std.gpu

@gpu
fn normalize(rgba: DeviceSlice<u8>, mut out: DeviceSlice<f16>, n: usize) {
let i = gpu.global_id()
if i < n {
    out[i] = (rgba[i] as f16) / 255.0_f16
}
}
"#;
    let server_sample = r#"module app.server

struct HttpRequest<region R> {
path: view<R> Slice<u8>
}

fn handle(raw: Slice<u8>) -> u64 ! HttpError {
region scratch = Arena.new(64 * 1024)? {
    return raw.len() as u64
}
}
"#;
    for src in [vision_sample, server_sample] {
        let p1 = parse_ok(src);
        let f1 = format_program(&p1);
        let p2 = parse_ok(&f1);
        let f2 = format_program(&p2);
        assert_eq!(f1, f2);
    }
}

fn check_diags(src: &str) -> Vec<zev_diag::Diagnostic> {
    let prog = parse_ok(src);
    check_program("test.zev", &prog)
}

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
fn loads_and_runs_multi_file_imports() {
    let dir = std::env::temp_dir().join(format!("zev_multifile_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("math.zev"),
        "module math\npub fn square(n: i32) -> i32 { return n * n }\n",
    )
    .unwrap();
    let entry = dir.join("main.zev");
    fs::write(
        &entry,
        "module app\nuse std.io\nuse math\nfn main() { io.println(math.square(9)) }\n",
    )
    .unwrap();

    let (prog, diags) = load_program_with_imports(&entry).unwrap();
    assert!(diags.is_empty(), "load diags: {diags:?}");
    let sema_diags = check_program("main.zev", &prog);
    assert!(sema_diags.is_empty(), "sema diags: {sema_diags:?}");

    let out_bin = dir.join("app_bin");
    compile_to_native(&prog, &out_bin, false).expect("multi-file build failed");
    let output = Command::new(&out_bin).output().unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "81");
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
fn llvm_debug_info_emits_dwarf() {
    let src = r#"
    use std.io

    fn add(a: i32, b: i32) -> i32 {
        return a + b
    }

    fn main() {
        io.println(add(20, 22))
    }
    "#;
    let prog = parse_ok(src);
    let ll = zev_codegen::emit_llvm_ir_with_debug(&prog, "debug_demo.zev", true)
        .expect("emit_llvm_ir_with_debug failed");
    assert!(ll.contains("!DICompileUnit("), "missing DICompileUnit");
    assert!(ll.contains("!DISubprogram(name: \"add\""), "missing add DISubprogram");
    assert!(ll.contains("!DISubprogram(name: \"main\""), "missing main DISubprogram");
    assert!(ll.contains("!dbg !"), "missing !dbg attachment");

    let bin = std::env::temp_dir().join(format!("zev_dbg_{}", std::process::id()));
    let opts = zev_codegen::BuildOptions {
        debug: true,
        ..Default::default()
    };
    zev_codegen::compile_with_options(&prog, &bin, &opts).expect("debug build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
}

#[test]
fn builds_and_runs_task_scope_and_channel() {
    let src = r#"
    use std.io
    use std.sync.Channel
    use std.task

    fn main() {
        let ch = Channel<i32>.new(8)

        task.scope(|s| {
            for i in 1..=4 {
                s.spawn(|| {
                    let val = (i as i32) * 10
                    ch.send(move val)
                })
            }
        })

        var sum: i32 = 0
        for _ in 0..4 {
            match ch.recv() {
                Some(v) => { sum += v },
                None => {},
            }
        }
        ch.close()
        match ch.recv() {
            Some(_) => { assert(false) },
            None => {},
        }
        io.println(sum)
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("task_test.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = std::env::temp_dir().join(format!("zev_task_bin_{}", std::process::id()));
    compile_to_native(&prog, &out_bin, false).expect("task.scope build failed");
    let output = Command::new(&out_bin).output().unwrap();
    let _ = fs::remove_file(&out_bin);

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "100");
}

#[test]
fn builds_and_runs_simd_vectors() {
    let src = r#"
    use std.io

    fn main() {
        let a = Simd<4, i32>.from(1, 2, 3, 4)
        let b = Simd<4, i32>.splat(10)
        let c = a * b + Simd<4, i32>.splat(1)
        io.println(c.reduce_add())
        io.println(c.reduce_max())
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("simd_test.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = std::env::temp_dir().join(format!("zev_simd_bin_{}", std::process::id()));
    compile_to_native(&prog, &out_bin, false).expect("simd build failed");
    let output = Command::new(&out_bin).output().unwrap();
    let _ = fs::remove_file(&out_bin);

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "104\n41");
}

#[test]
fn preserves_doc_and_line_comments_in_fmt() {
    let src = r#"module app

use std.io

/// Adds two numbers
fn add(a: i32, b: i32) -> i32 {
// compute sum
let sum = a + b // inline note
return sum
}
"#;
    let p1 = parse_ok(src);
    let f1 = format_program(&p1);
    assert!(f1.contains("/// Adds two numbers"), "{f1}");
    assert!(f1.contains("// compute sum"), "{f1}");
    assert!(f1.contains("let sum = a + b // inline note"), "{f1}");

    let p2 = parse_ok(&f1);
    let f2 = format_program(&p2);
    assert_eq!(f1, f2);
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
fn emits_suggested_ast_patch_in_json() {
    let diags = check_diags(
        r#"
        struct BadHeader {
            path: view Slice<u8>
        }
        fn bump(mut x: u32) {}
        fn main() {
            let n: u32 = 1
            bump(n)
        }
        "#,
    );
    let e0301 = diags.iter().find(|d| d.code == "E0301").unwrap();
    assert!(e0301.to_json().contains("\"suggested_ast_patch\":{\"op\":\"replace_struct\""));
    let e0204 = diags.iter().find(|d| d.code == "E0204").unwrap();
    assert!(e0204.to_json().contains("\"suggested_ast_patch\":{\"op\":\"update_intent\",\"replacement_code\":\"mut n\"}"));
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
fn builds_and_runs_std_fs_file_io() {
    let tmp_file = std::env::temp_dir().join(format!("zev_fs_test_{}.txt", std::process::id()));
    let path_str = tmp_file.display().to_string();
    let src = format!(
        r#"
        use std.fs.File
        use std.io

        fn main() {{
            let w = File.create("{path_str}")
            w.write_str("Zev FS works!")
            w.close()

            region r = Arena.new(1024) {{
                let f = File.open("{path_str}")
                defer f.close()
                var buf = r.alloc<u8>(64)
                let n = f.read(mut buf)
                let view_slice = buf[0..n]
                if view_slice == "Zev FS works!" {{
                    io.println("fs_ok")
                }}
            }}
        }}
        "#
    );
    let prog = parse_ok(&src);
    let diags = check_program("fs_test.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = std::env::temp_dir().join(format!("zev_fs_bin_{}", std::process::id()));
    compile_to_native(&prog, &out_bin, false).expect("fs build failed");
    let output = Command::new(&out_bin).output().unwrap();
    let _ = fs::remove_file(&out_bin);
    let _ = fs::remove_file(&tmp_file);

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "fs_ok");
}

#[test]
fn builds_and_runs_live_http_server() {
    let src = r#"
    use std.bytes
    use std.io
    use std.net.{TcpListener, TcpStream}
    use std.task

    fn main() {
        let listener = TcpListener.bind(0)
        let port = listener.local_port()

        task.scope(|s| {
            s.spawn(|| {
                let client = TcpStream.connect("127.0.0.1", port)
                defer client.close()
                client.write_all("GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
                region resp_r = Arena.new(1024) {
                    var rbuf = resp_r.alloc<u8>(256)
                    let n = client.read(mut rbuf)
                    let resp = rbuf[0..n]
                    if resp == "HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\n{\"status\":\"ok\"}" {
                        io.println("http_ok")
                    }
                }
            })

            let conn = listener.accept()
            defer conn.close()
            region req_r = Arena.new(4096) {
                var buf = req_r.alloc<u8>(512)
                let n = conn.read(mut buf)
                let raw = buf[0..n]
                let (first_line, _) = bytes.split_once(raw, "\r\n")
                let (method, rest) = bytes.split_once(first_line, " ")
                let (path, _) = bytes.split_once(rest, " ")
                if method == "GET" and path == "/health" {
                    conn.write_all("HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\n{\"status\":\"ok\"}")
                } else {
                    conn.write_all("HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nNot Found")
                }
            }
        })

        listener.close()
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("http_live.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = std::env::temp_dir().join(format!("zev_http_bin_{}", std::process::id()));
    compile_to_native(&prog, &out_bin, false).expect("http build failed");
    let output = Command::new(&out_bin).output().unwrap();
    let _ = fs::remove_file(&out_bin);

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "http_ok");
}

#[test]
fn loads_and_runs_zev_stdlib_math_and_bytes() {
    let dir = std::env::temp_dir().join(format!("zev_std_test_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("app.zev");
    fs::write(
        &entry,
        r#"
        use std.io
        use std.math
        use std.bytes

        fn main() {
            let c = math.clamp_i32(150, 0, 100)
            let g = math.gcd_u64(48, 18)
            io.println(c)
            io.println(g)

            region r = Arena.new(1024) {
                var buf = r.alloc<u8>(4)
                buf[0] = 65
                buf[1] = 66
                buf[2] = 65
                buf[3] = 67
                let cnt = bytes.count_byte(buf, 65)
                io.println(cnt)
            }
        }
        "#,
    )
    .unwrap();

    let (prog, diags) = load_program_with_imports(&entry).unwrap();
    assert!(diags.is_empty(), "load diags: {diags:?}");
    let sema_diags = check_program("app.zev", &prog);
    assert!(sema_diags.is_empty(), "sema diags: {sema_diags:?}");

    let out_bin = dir.join("app_std_bin");
    compile_to_native(&prog, &out_bin, false).expect("std build failed");
    let output = Command::new(&out_bin).output().unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "100\n6\n2");
}

#[test]
fn builds_shared_static_lib_and_c_header() {
    let src = r#"
    @repr("c")
    pub struct Vec2 {
        pub x: i32
        pub y: i32
    }

    pub fn dot(a: Vec2, b: Vec2) -> i32 {
        return a.x * b.x + a.y * b.y
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("vecmath.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let dir = std::env::temp_dir().join(format!("zev_lib_test_{}", std::process::id()));
    let art = compile_lib_with_options(
        &prog,
        &dir,
        "vecmath",
        &BuildOptions {
            release: true,
            ..Default::default()
        },
    )
    .expect("lib build failed");

    assert!(art.shared_lib.exists());
    assert!(art.static_lib.exists());
    assert!(art.header.exists());

    let c_caller = dir.join("caller.c");
    fs::write(
        &c_caller,
        r#"#include <stdio.h>
#include "vecmath.h"
int main(void) {
Vec2 a = { .x = 3, .y = 4 };
Vec2 b = { .x = 5, .y = 6 };
printf("%d\n", dot(a, b));
return 0;
}
"#,
    )
    .unwrap();

    let caller_bin = dir.join("caller");
    let cc = if Command::new("clang").arg("--version").output().is_ok() {
        "clang"
    } else {
        "cc"
    };
    let status = Command::new(cc)
        .arg(&c_caller)
        .arg(&art.static_lib)
        .arg("-I")
        .arg(&dir)
        .arg("-o")
        .arg(&caller_bin)
        .status()
        .unwrap();
    assert!(status.success());

    let out = Command::new(&caller_bin).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "39");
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
fn parses_manifest_and_initializes_project() {
    let dir = std::env::temp_dir().join(format!("zev_init_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    manifest::init_project(&dir, "demo_app", false).expect("init failed");
    assert!(dir.join("zev.mod").is_file());
    assert!(dir.join("zev.lock").is_file());

    let found = manifest::discover_manifest(&dir.join("src"))
        .expect("discover failed")
        .expect("manifest should exist");
    assert_eq!(found.0, dir);
    assert_eq!(found.1.effective_name(), "demo_app");
    assert_eq!(found.1.effective_entry(None), "src/main.zev");
    assert!(!found.1.effective_is_lib(None));

    let parsed = manifest::parse_manifest(
        r#"
        // line comment
        module app.gateway

        package {
            name: "zev-gateway",
            version: "0.2.0",
        }

        targets {
            default: native,
            supported: [x86_64_v3, arm64_neon],
        }

        artifacts {
            lib "gateway_core" {
                entry: "src/lib.zev",
                kind: static,
                opt: speed,
            },
        }

        dependencies {
            "zlib": {
                system: "zlib",
                header: "zlib.h",
            },
        }
        "#,
    )
    .expect("parse_manifest failed");
    assert_eq!(parsed.module.as_deref(), Some("app.gateway"));
    assert_eq!(parsed.effective_name(), "zev-gateway");
    assert!(parsed.effective_is_lib(None));
    assert_eq!(parsed.effective_opt(None), manifest::OptLevel::Speed);
    assert_eq!(parsed.system_libs(), vec!["zlib"]);
    assert_eq!(
        parsed.targets.supported,
        vec![manifest::TargetPreset::X86_64V3, manifest::TargetPreset::Arm64Neon]
    );

    let err = manifest::parse_manifest(
        r#"
        artifacts {
            bin "app" {
                entry: "src/main.zev",
                opt: turbo,
            },
        }
        "#,
    )
    .expect_err("unknown opt level should fail");
    assert!(err.contains("unknown opt level `turbo`"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn builds_and_runs_gpu_kernel_cpu_fallback() {
    let src = r#"
    use std.io

    @gpu
    fn scale_add(inp: DeviceSlice<i32>, mut out: DeviceSlice<i32>, factor: i32, n: usize) {
        let i = gpu.global_id()
        if i < n {
            out[i] = inp[i] * factor + 1
        }
    }

    fn main() {
        let dev = gpu.default_device()
        region r = Arena.new(4096) {
            var host_in = r.alloc<i32>(4)
            host_in[0] = 2
            host_in[1] = 4
            host_in[2] = 6
            host_in[3] = 8

            let d_in = dev.upload(host_in)
            var d_out = dev.alloc<i32>(4)
            dev.launch(scale_add, 4, d_in, mut d_out, 3, 4)
            let host_out = d_out.download(r)

            io.println(host_out[0])
            io.println(host_out[1])
            io.println(host_out[2])
            io.println(host_out[3])
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("gpu_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let bin = std::env::temp_dir().join(format!("zev_gpu_bin_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("gpu build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "7\n13\n19\n25"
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
fn generates_markdown_docs_and_runs_bench() {
    let src = r#"
    /// Computes square of x.
    pub fn sq(x: i32) -> i32 {
        return x * x
    }

    @bench
    fn bench_sq() {
        let _ = sq(12)
    }
    "#;
    let prog = parse_ok(src);
    let md = docgen::render_markdown_docs("math_demo.zev", &prog);
    assert!(md.contains("## `fn sq(x: i32) -> i32`"));
    assert!(md.contains("Computes square of x."));

    let bin = std::env::temp_dir().join(format!("zev_bench_ut_{}", std::process::id()));
    let names = compile_benches_to_native(&prog, &bin).expect("bench compile failed");
    assert_eq!(names, vec!["bench_sq"]);
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("bench bench_sq ..."), "stdout: {stdout}");
}

#[test]
fn resolves_manifest_path_dependencies() {
    let base = std::env::temp_dir().join(format!("zev_deps_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let lib_dir = base.join("mylib");
    let app_dir = base.join("myapp");
    manifest::init_project(&lib_dir, "mylib", true).unwrap();
    manifest::init_project(&app_dir, "myapp", false).unwrap();

    fs::write(
        base.join("zev.mod"),
        r#"
workspace {
    members: ["mylib", "myapp"],
}
"#,
    )
    .unwrap();

    fs::write(
        app_dir.join("zev.mod"),
        r#"
module myapp

package {
    name: "myapp",
    version: "0.1.0",
}

artifacts {
    bin "myapp" {
        entry: "src/main.zev",
        opt: debug,
    },
}

dependencies {
    "mylib": { workspace: true },
}
"#,
    )
    .unwrap();
    fs::write(
        app_dir.join("src/main.zev"),
        r#"
use std.io
use mylib

fn main() {
let p = Pair { a: 20, b: 22 }
io.println(add_pair(p))
}
"#,
    )
    .unwrap();

    let (root, man) = manifest::discover_manifest(&app_dir).unwrap().unwrap();
    assert_eq!(
        man.workspace_root.as_deref(),
        Some(base.as_path()),
        "expected workspace root to be discovered"
    );
    let deps = manifest::resolve_dependencies(&root, &man).unwrap();
    let entry = man.effective_entry(None);
    let (prog, diags) = load_program_with_deps(&root.join(&entry), &deps).unwrap();
    assert!(diags.is_empty(), "load diags: {diags:?}");
    let sema_diags = check_program("main.zev", &prog);
    assert!(sema_diags.is_empty(), "sema diags: {sema_diags:?}");

    let bin = base.join("myapp_bin");
    compile_to_native(&prog, &bin, false).expect("dep build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_dir_all(&base);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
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
fn vulkan_spirv_supports_u8_f16_bool_shared() {
    let src = r#"
    use std.io

    @gpu
    fn byte_half_kernel(
        mut out_b: DeviceSlice<u8>,
        inp_h: DeviceSlice<f16>,
        enable: bool,
    ) {
        let gid = gpu.global_id()
        let lid = gpu.local_id()
        let tile = gpu.shared<f16, 64>()
        tile[lid] = inp_h[gid]
        gpu.barrier()
        if enable {
            out_b[gid] = (tile[lid] as u8)
        }
    }

    fn main() {
        region r = Arena.new(4096) {
            let a_s = r.alloc<f32>(4)
            io.println(a_s.len())
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("vk_expand.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let k = prog.items.iter().find_map(|i| match i {
        ast::Item::Fn(f) if f.name == "byte_half_kernel" => Some(f),
        _ => None,
    }).unwrap();
    assert!(zev_codegen::gpu_vk::compile_gpu_kernel_to_spirv(k).is_some());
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
fn incremental_cache_writes_and_reuses_artifacts() {
    let prog = parse_ok("use std.io\nfn main() {\n    io.println(77)\n}\n");
    let bin1 = std::env::temp_dir().join(format!("zev_cache_a_{}", std::process::id()));
    let bin2 = std::env::temp_dir().join(format!("zev_cache_b_{}", std::process::id()));
    compile_to_native(&prog, &bin1, false).expect("first build failed");
    assert!(zev_codegen::cache_dir().exists());
    compile_to_native(&prog, &bin2, false).expect("cached build failed");

    let out = Command::new(&bin2).output().unwrap();
    let _ = fs::remove_file(&bin1);
    let _ = fs::remove_file(&bin2);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "77");
}

#[test]
fn gpu_cpu_fallback_runs_multithreaded_for_large_dispatch() {
    let src = r#"
    use std.io

    @gpu
    fn fill_sq(mut out: DeviceSlice<i32>, scale: i32) {
        let idx = gpu.global_id()
        out[idx] = (idx as i32) * scale
    }

    fn main() {
        region r = Arena.new(16384) {
            var buf = r.alloc<i32>(1024)
            gpu.launch(fill_sq, 1024, mut buf, 2)
            io.println(buf[0])
            io.println(buf[512])
            io.println(buf[1023])
        }
    }
    "#;
    let prog = parse_ok(src);
    let diags = check_program("gpu_mt.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {diags:?}");

    let ll_src = zev_codegen::emit_llvm_ir(&prog).expect("emit_llvm_ir failed");
    assert!(ll_src.contains("@zev_gpu_parallel_for"), "expected pthread GPU worker in LLVM IR");

    let bin = std::env::temp_dir().join(format!("zev_gpu_mt_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("gpu mt build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "0\n1024\n2046");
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
fn llvm_target_triple_and_gpu_lowering() {
    let src = r#"
    use std.io

    @gpu
    fn scale_bias(inp: DeviceSlice<i32>, mut out: DeviceSlice<i32>, n: usize) {
        let i = gpu.global_id()
        if i < n {
            out[i] = inp[i] * 3 + 1
        }
    }

    fn main() {
        let dev = gpu.default_device()
        region r = Arena.new(1024) {
            var h_in = r.alloc<i32>(4)
            h_in[0] = 1
            h_in[1] = 2
            h_in[2] = 3
            h_in[3] = 4
            let d_in = dev.upload(h_in)
            var d_out = dev.alloc<i32>(4)
            gpu.launch(scale_bias, 4, d_in, mut d_out, 4)
            let h_out = d_out.download(r)
            io.println(h_out[3])
        }
    }
    "#;
    let prog = parse_ok(src);
    let cross_ll = zev_codegen::emit_llvm_ir_for_target(
        &prog,
        "gpu_test.zev",
        false,
        Some("aarch64-unknown-linux-gnu"),
    )
    .expect("emit_llvm_ir_for_target failed");
    assert!(cross_ll.contains("target triple = \"aarch64-unknown-linux-gnu\""));
    assert!(cross_ll.contains("define void @scale_bias(i64 %arg___zev_gid"));
    assert!(cross_ll.contains("@zev_gpu_parallel_for"));

    let bin = std::env::temp_dir().join(format!("zev_gpu_triple_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("gpu build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "13");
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
fn imported_modules_exclude_test_and_bench_fns() {
    let dir = std::env::temp_dir().join(format!("zev_mod_test_iso_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("helper.zev"),
        "pub fn double_it(x: i32) -> i32 { return x * 2 }\n@test\nfn test_helper_internal() { assert(double_it(2) == 4) }\n@bench\nfn bench_helper_internal() { let _ = double_it(2) }\n",
    )
    .unwrap();
    let main_path = dir.join("main.zev");
    fs::write(
        &main_path,
        "use helper\nfn main() {}\n@test\nfn test_main_only() { assert(helper.double_it(3) == 6) }\n",
    )
    .unwrap();

    let (prog, diags) = load_program_with_deps(&main_path, &std::collections::HashMap::new()).unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(diags.is_empty(), "loader diags: {diags:?}");
    let tests = zev_codegen::collect_test_names(&prog);
    assert_eq!(tests, vec!["test_main_only".to_string()]);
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
fn workspace_check_and_build_all_members() {
    let base = std::env::temp_dir().join(format!("zev_ws_build_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let lib_dir = base.join("core_lib");
    let app_dir = base.join("app_bin");
    manifest::init_project(&lib_dir, "core_lib", true).unwrap();
    manifest::init_project(&app_dir, "app_bin", false).unwrap();

    fs::write(
        base.join("zev.mod"),
        "workspace {\n    members: [\"core_lib\", \"app_bin\"],\n}\n",
    )
    .unwrap();
    fs::write(
        app_dir.join("zev.mod"),
        "module app_bin\n\npackage {\n    name: \"app_bin\",\n    version: \"0.1.0\",\n}\n\nartifacts {\n    bin \"app_bin\" {\n        entry: \"src/main.zev\",\n        opt: debug,\n    },\n}\n\ndependencies {\n    \"core_lib\": { workspace: true },\n}\n",
    )
    .unwrap();
    fs::write(
        app_dir.join("src/main.zev"),
        "use std.io\nuse core_lib\n\nfn main() {\n    let p = Pair { a: 10, b: 32 }\n    io.println(add_pair(p))\n}\n",
    )
    .unwrap();

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let cargo_toml = manifest_dir.parent().unwrap().parent().unwrap().join("Cargo.toml");
    let chk = Command::new("cargo")
        .args(["run", "--quiet", "--manifest-path"])
        .arg(&cargo_toml)
        .args(["-p", "zev-cli", "--", "check"])
        .current_dir(&base)
        .output()
        .unwrap();
    assert!(
        chk.status.success(),
        "workspace check failed: {}",
        String::from_utf8_lossy(&chk.stderr)
    );

    let bld = Command::new("cargo")
        .args(["run", "--quiet", "--manifest-path"])
        .arg(&cargo_toml)
        .args(["-p", "zev-cli", "--", "build"])
        .current_dir(&base)
        .output()
        .unwrap();
    assert!(
        bld.status.success(),
        "workspace build failed: {}",
        String::from_utf8_lossy(&bld.stderr)
    );
    assert!(base.join("target/app_bin").is_file());
    assert!(base.join("target/libcore_lib.a").is_file());

    let run = Command::new(base.join("target/app_bin")).output().unwrap();
    let _ = fs::remove_dir_all(&base);
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "42");
}

#[test]
fn builds_and_runs_task_scope_and_gpu_error_propagation() {
    let src = r#"
    use std.io
    use std.sync.Channel
    use std.task

    struct JobErr {
        code: i32
    }

    fn check_val(v: i32) -> i32 ! JobErr {
        if v < 0 {
            return err(JobErr { code: 1 })
        }
        return ok(v)
    }

    fn run_scope() -> () ! JobErr {
        let ch = Channel<i32>.new(4)
        task.scope(|s| {
            let x = check_val(21)?
            s.spawn(|| {
                ch.send(x * 2)
            })
        })?
        var out: i32 = -1
        match ch.recv() {
            Some(v) => { out = v },
            None => {},
        }
        ch.close()
        assert(out == 42)
        return ok(())
    }

    fn main() -> () ! JobErr {
        run_scope()?
        io.println("SCOPE_ERR_OK")
    }
    "#;
    let prog = parse_ok(src);
    let diags = zev_sema::check_program("scope_err_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {:?}", diags);
    let bin = std::env::temp_dir().join(format!("zev_scope_err_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("scope_err build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "SCOPE_ERR_OK");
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
    // make_ok(false) drops t1 (DROP1) before returning t2; then DONE; then b (DROP2) and a (DROP1) in reverse order.
    // Crucially, neither t1 (when flag=true), t2, nor t3 is double-dropped inside make_ok / make_wrapped.
    assert_eq!(lines, vec!["DROP1", "DONE", "DROP2", "DROP1"]);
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
fn builds_and_runs_gpu_upload_download_device_error() {
    let src = r#"
    struct DeviceError {
        code: i32
    }

    @gpu
    fn scale_i32(dst: MutSlice<i32>, src: Slice<i32>, factor: i32) {
        let i = gpu.global_id()
        if i < dst.len() {
            dst[i] = src[i] * factor
        }
    }

    fn run_gpu() -> i32 ! DeviceError {
        let dev = gpu.default_device()
        var out: i32 = 0
        region r = Arena.new(4096) {
            var h_in = r.alloc<i32>(4)
            h_in[0] = 3
            h_in[1] = 4
            let d_in = dev.upload(h_in)?
            let d_out = dev.alloc<i32>(4)
            gpu.launch(scale_i32, 4, d_out, d_in, 3)?
            let h_out = d_out.download(r)?
            out = h_out[1]
        }
        return ok(out)
    }

    fn main() -> () ! DeviceError {
        let v = run_gpu()?
        io.println(v)
    }
    "#;
    let prog = parse_ok(src);
    let diags = zev_sema::check_program("gpu_err_test.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {:?}", diags);
    let bin = std::env::temp_dir().join(format!("zev_gpu_err_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("gpu upload/download DeviceError build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "12");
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
fn builds_and_runs_release_thinlto_mode() {
    let src = r#"
    fn add_mul(a: i64, b: i64) -> i64 {
        return (a + b) * 3
    }

    fn main() {
        io.println(add_mul(4, 6))
    }
    "#;
    let prog = parse_ok(src);
    let diags = zev_sema::check_program("release_lto.zev", &prog);
    assert!(diags.is_empty(), "sema diags: {:?}", diags);
    let bin = std::env::temp_dir().join(format!("zev_rel_lto_{}", std::process::id()));
    let mut opts = zev_codegen::BuildOptions::default();
    opts.release = true;
    zev_codegen::compile_with_options(&prog, &bin, &opts).expect("release build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "30");
}

#[test]
fn zev_run_forwards_unknown_flags_without_double_dash() {
    let raw: Vec<String> = vec![
        "zev".into(),
        "run".into(),
        "--release".into(),
        "--name".into(),
        "aniket".into(),
        "--count=3".into(),
    ];
    let (zev_args, run_args) = crate::split_cli_and_run_args(&raw);
    assert_eq!(zev_args, vec!["zev", "run", "--release"]);
    assert_eq!(run_args, vec!["--name", "aniket", "--count=3"]);

    let with_dash: Vec<String> = vec![
        "zev".into(),
        "run".into(),
        "--".into(),
        "--release".into(),
    ];
    let (z2, r2) = crate::split_cli_and_run_args(&with_dash);
    assert_eq!(z2, vec!["zev", "run"]);
    assert_eq!(r2, vec!["--release"]);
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
fn lockfile_checksum_and_add_update_workflow() {
    let base = std::env::temp_dir().join(format!("zev_lock_pkg_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let pkg_dir = base.join("my_lib");
    let app_dir = base.join("my_app");
    fs::create_dir_all(pkg_dir.join("src")).unwrap();
    fs::create_dir_all(app_dir.join("src")).unwrap();

    fs::write(
        pkg_dir.join("zev.mod"),
        "module my_lib\npackage {\n    name: \"my_lib\",\n    version: \"0.1.0\",\n}\n",
    )
    .unwrap();
    fs::write(
        pkg_dir.join("src/lib.zev"),
        "module my_lib\npub fn answer() -> i32 { return 42 }\n",
    )
    .unwrap();
    fs::write(
        app_dir.join("zev.mod"),
        "module my_app\npackage {\n    name: \"my_app\",\n    version: \"0.1.0\",\n}\n",
    )
    .unwrap();
    fs::write(
        app_dir.join("src/main.zev"),
        "module my_app\nuse my_lib\nfn main() { io.println(my_lib.answer()) }\n",
    )
    .unwrap();

    let added = crate::manifest::add_dependency_to_manifest(&app_dir, "../my_lib")
        .expect("add_dependency_to_manifest failed");
    assert_eq!(added, "my_lib");
    let lock_txt = fs::read_to_string(app_dir.join("zev.lock")).unwrap();
    assert!(lock_txt.contains("hash: \""));

    let m = crate::manifest::parse_manifest(&fs::read_to_string(app_dir.join("zev.mod")).unwrap())
        .unwrap();
    // Locked verification succeeds when unchanged
    crate::manifest::resolve_dependencies_with_mode(&app_dir, &m, true, false)
        .expect("locked resolve should pass");

    // Mutate dependency -> locked verification must fail with checksum mismatch
    fs::write(
        pkg_dir.join("src/lib.zev"),
        "module my_lib\npub fn answer() -> i32 { return 99 }\n",
    )
    .unwrap();
    let err = crate::manifest::resolve_dependencies_with_mode(&app_dir, &m, true, false)
        .expect_err("locked resolve should detect checksum mismatch");
    assert!(err.contains("checksum mismatch"));

    // Update refreshes zev.lock and locked mode passes again
    crate::manifest::resolve_dependencies_with_mode(&app_dir, &m, false, true)
        .expect("update should refresh zev.lock");
    crate::manifest::resolve_dependencies_with_mode(&app_dir, &m, true, false)
        .expect("locked resolve should pass after update");

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn builds_wasm32_target_with_runtime_shims() {
    let src = r#"
    fn compute(n: i32) -> i32 {
        return n * n + 1
    }

    fn main() {
        io.println(compute(5))
    }
    "#;
    let prog = parse_ok(src);
    let ir = zev_codegen::emit_llvm_ir_for_target(
        &prog,
        "wasm_test.zev",
        false,
        Some("wasm32-unknown-unknown"),
    )
    .expect("wasm32 IR failed");
    assert!(ir.contains("target triple = \"wasm32-unknown-unknown\""));
    assert!(ir.contains("@__zev_wasm_heap"));
    assert!(ir.contains("define internal ptr @malloc("));

    let out_wasm = std::env::temp_dir().join(format!("zev_test_{}.wasm", std::process::id()));
    let mut opts = zev_codegen::BuildOptions::default();
    opts.target = Some("wasm32-unknown-unknown".to_string());
    zev_codegen::compile_with_options(&prog, &out_wasm, &opts).expect("wasm32 build failed");
    let bytes = fs::read(&out_wasm).unwrap();
    let _ = fs::remove_file(&out_wasm);
    assert!(bytes.starts_with(b"\0asm"), "expected valid WASM magic header");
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
fn compile_lib_with_options_propagates_release_flag() {
    let src = r#"
    pub fn wrap_add(x: i32, y: i32) -> i32 {
        return x + y
    }
    "#;
    let prog = parse_ok(src);
    let out_dir = std::env::temp_dir().join(format!("zev_lib_rel_{}", std::process::id()));
    let opts = zev_codegen::BuildOptions {
        release: true,
        pkg_name: Some("mylib".to_string()),
        pkg_version: Some("0.1.0".to_string()),
        pkg_module: Some("mylib".to_string()),
        ..Default::default()
    };
    zev_codegen::compile_lib_with_options(&prog, &out_dir, "mylib", &opts)
        .expect("compile_lib_with_options in release mode failed");
    let _ = fs::remove_dir_all(&out_dir);
}
