use super::*;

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
fn docgen_dedups_imported_items() {
    let mut prog1 = parse_ok("pub struct Shared { x: i32 }\npub fn local_a() {}\n");
    if let Some(ast::Item::Fn(mut imp)) = parse_ok("pub fn imported_helper() {}").items.pop() {
        imp.module_name = Some("math".to_string());
        prog1.items.push(ast::Item::Fn(imp));
    }
    let prog2 = parse_ok("pub struct Shared { x: i32 }\npub fn local_b() {}\n");

    let mut seen = std::collections::HashSet::new();
    let md1 = docgen::render_markdown_docs_dedup("a.zev", &prog1, &mut seen);
    let md2 = docgen::render_markdown_docs_dedup("b.zev", &prog2, &mut seen);

    assert!(md1.contains("## `struct Shared`"));
    assert!(md1.contains("local_a"));
    assert!(!md1.contains("imported_helper"));
    assert!(!md2.contains("## `struct Shared`"));
    assert!(md2.contains("local_b"));
}

