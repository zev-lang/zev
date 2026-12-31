use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use zev::target::Target;
use zev::{CompileOptions, ObjectOptions, compile_file_with_flags_and_mode, compile_source};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn find_node() -> Option<PathBuf> {
    if let Ok(out) = Command::new("node").arg("--version").output()
        && out.status.success()
    {
        return Some(PathBuf::from("node"));
    }
    if let Ok(home) = std::env::var("HOME") {
        let nvm_dir = PathBuf::from(home).join(".nvm/versions/node");
        if let Ok(entries) = fs::read_dir(nvm_dir) {
            let mut vers: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            vers.sort();
            if let Some(last) = vers.pop() {
                let cand = last.join("bin/node");
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

fn compile_and_eval_wasm(src: &str, optimize: bool, js_check: &str) {
    compile_and_eval_wasm_with_mode(src, optimize, ObjectOptions::default(), "{}", js_check);
}

fn compile_and_eval_wasm_with_mode(
    src: &str,
    optimize: bool,
    mode: ObjectOptions,
    imports_js: &str,
    js_check: &str,
) {
    let Some(node) = find_node() else {
        eprintln!("skipping wasm runtime check: node not found");
        return;
    };
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let zev_path = std::env::temp_dir().join(format!("zev_wasm_rt_{}_{}.zev", pid, id));
    let wasm_path = std::env::temp_dir().join(format!("zev_wasm_rt_{}_{}.wasm", pid, id));
    fs::write(&zev_path, src).expect("write temp zev");

    let opts = CompileOptions {
        check_overflow: !optimize,
        optimize,
        target: Target::Wasm32,
    };
    let bin = compile_file_with_flags_and_mode(&zev_path, opts, false, false, mode).unwrap_or_else(
        |diags| {
            let _ = fs::remove_file(&zev_path);
            panic!("wasm32 compile failed: {:?}", diags);
        },
    );
    assert!(!bin.is_object);
    assert!(bin.bytes.starts_with(b"\0asm\x01\0\0\0"));
    fs::write(&wasm_path, &bin.bytes).expect("write temp wasm");

    let script = format!(
        r#"const fs = require("fs");
const bytes = fs.readFileSync({:?});
const mod = new WebAssembly.Module(bytes);
const imports = {};
const instance = new WebAssembly.Instance(mod, imports);
const e = instance.exports;
{}"#,
        wasm_path, imports_js, js_check
    );
    let out = Command::new(node)
        .args(["-e", &script])
        .output()
        .expect("run node");
    let _ = fs::remove_file(&zev_path);
    let _ = fs::remove_file(&wasm_path);
    if !out.status.success() {
        panic!(
            "wasm runtime check failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn wasm32_scalars_vec_abi_and_defer() {
    let src = r#"
const BASE: i64 = 10

@repr(packed)
struct Pkt {
    tag: u8,
    val: i32,
}

@export("sum_vec")
fn sum_vec(n: i64) -> i64 {
    region r {
        var v: Vec[i64] = Vec[i64].with_cap(r, 2)
        var i: i64 = 1
        while i <= n {
            v.push(i)
            i = i + 1
        }
        let popped = v.pop()
        var s: i64 = popped
        var j: i64 = 0
        while j < v.len() {
            s = s + v[j]
            j = j + 1
        }
        return s
    }
}

@export("byte_sum")
fn byte_sum(n: i64) -> i64 {
    region r {
        var b: Vec[u8] = Vec[u8].with_cap(r, 2)
        var i: i64 = 0
        while i < n {
            b.push(i as u8)
            i = i + 1
        }
        var s: i64 = 0
        var j: i64 = 0
        while j < b.len() {
            s = s + (b[j] as i64)
            j = j + 1
        }
        return s
    }
}

@export("f64_and_f32")
fn f64_and_f32() -> i64 {
    let x: f32 = 1.5 as f32
    let y: f32 = 2.5 as f32
    region r {
        var v: Vec[f64] = Vec[f64].with_cap(r, 2)
        v.push(x as f64)
        v.push(y as f64)
        v.push(3.0)
        var s: f64 = 0.0
        var i: i64 = 0
        while i < v.len() {
            s = s + v[i]
            i = i + 1
        }
        return s as i64
    }
}

@export("pkt_val")
fn pkt_val() -> i64 {
    let p = Pkt { tag: 7 as u8, val: 35 as i32 }
    return (p.tag as i64) + (p.val as i64)
}

@export("defer_val")
fn defer_val() -> i64 {
    var x: i64 = 1
    if true {
        defer { x = x * 10 }
        defer { x = x + 3 }
        x = 2
    }
    return x + BASE
}

fn main() -> i64 {
    return sum_vec(20) + byte_sum(10) + f64_and_f32() + pkt_val() + defer_val()
}
"#;
    let check = r#"
if (e.sum_vec(20n) !== 210n) throw new Error("sum_vec=" + e.sum_vec(20n));
if (e.byte_sum(10n) !== 45n) throw new Error("byte_sum=" + e.byte_sum(10n));
if (e.f64_and_f32() !== 7n) throw new Error("f64_and_f32=" + e.f64_and_f32());
if (e.pkt_val() !== 42n) throw new Error("pkt_val=" + e.pkt_val());
if (e.defer_val() !== 60n) throw new Error("defer_val=" + e.defer_val());
if (e.main() !== 364n) throw new Error("main=" + e.main());
"#;
    compile_and_eval_wasm(src, false, check);
    compile_and_eval_wasm(src, true, check);
}

#[test]
fn wasm32_auto_grows_linear_memory_past_1mib() {
    let src = r#"
@export("grow_sum")
fn grow_sum(n: i64) -> i64 {
    region r {
        var v: Vec[i64] = Vec[i64].with_cap(r, 4)
        var i: i64 = 0
        while i < n {
            v.push(i)
            i = i + 1
        }
        var s: i64 = 0
        var j: i64 = 0
        while j < n {
            s = s + v[j]
            j = j + 1
        }
        return s
    }
}

fn main() -> i64 {
    return grow_sum(200000)
}
"#;
    let check = r#"
const got = e.main();
if (got !== 19999900000n) throw new Error("grow_sum=" + got);
if (e.memory.buffer.byteLength <= 1048576) {
  throw new Error("expected memory.grow beyond 1 MiB, got " + e.memory.buffer.byteLength);
}
"#;
    compile_and_eval_wasm(src, true, check);
}

#[test]
fn wasm32_vec_copy_and_sum_ops() {
    let src = r#"
fn copy_i64(src: ref Vec[i64], dst: mut Vec[i64], n: i64) -> i64 {
    if n < 0 { return 0 }
    if n > src.len() { return 0 }
    if n > dst.len() { return 0 }
    var i: i64 = 0
    while i < n {
        dst[i] = src[i]
        i = i + 1
    }
    var s: i64 = 0
    var j: i64 = 0
    while j < n {
        s = s + dst[j]
        j = j + 1
    }
    return s
}

@export("run_copy")
fn run_copy() -> i64 {
    region r {
        var a: Vec[i64] = Vec[i64].with_cap(r, 8)
        var b: Vec[i64] = Vec[i64].with_cap(r, 8)
        var i: i64 = 1
        while i <= 6 {
            a.push(i * 10)
            b.push(0)
            i = i + 1
        }
        return copy_i64(ref a, mut b, 6)
    }
}

@export("unsafe_read")
fn unsafe_read() -> i64 {
    let s = "Zev"
    var b: i64 = 0
    unsafe {
        let p = str_raw_ptr(s)
        b = ptr_read_u8(p)
    }
    return b
}

fn main() -> i64 {
    return run_copy() + unsafe_read()
}
"#;
    let check = r#"
if (e.run_copy() !== 210n) throw new Error("run_copy=" + e.run_copy());
if (e.unsafe_read() !== 90n) throw new Error("unsafe_read=" + e.unsafe_read());
if (e.main() !== 300n) throw new Error("main=" + e.main());
"#;
    compile_and_eval_wasm(src, true, check);
}

#[test]
fn wasm32_unsigned_ops_and_volatile() {
    let src = r#"
@export("u64_cmp_hi")
fn u64_cmp_hi(a: u64, b: u64) -> i64 {
    if a < b { return 1 }
    if a > b { return 2 }
    return 0
}

@export("u64_div_op")
fn u64_div_op(a: u64, b: u64) -> u64 {
    return a / b
}

@export("u64_rem_op")
fn u64_rem_op(a: u64, b: u64) -> u64 {
    return a % b
}

@export("vol_rw")
fn vol_rw() -> i64 {
    let s = "ABCDEFGH"
    var res: i64 = 0
    unsafe {
        let p = str_raw_ptr(s)
        volatile_write_u8(p, 77)
        let _drop = volatile_read_u8(p)
        res = volatile_read_u8(p)
        volatile_write_u32(p, 305419896)
        if volatile_read_u32(p) != 305419896 {
            return -1
        }
        volatile_write_u64(p, 12345678901234)
        if volatile_read_u64(p) != 12345678901234 {
            return -2
        }
    }
    return res
}

fn main() -> i64 {
    return vol_rw()
}
"#;
    let check = r#"
const HI = 1n << 63n;
const MAX = (1n << 64n) - 1n;
if (e.u64_cmp_hi(0n, HI) !== 1n) throw new Error("cmp 0 < HI failed");
if (e.u64_cmp_hi(MAX, HI) !== 2n) throw new Error("cmp MAX > HI failed");
if (e.u64_cmp_hi(HI, HI) !== 0n) throw new Error("cmp HI == HI failed");
if (BigInt.asUintN(64, e.u64_div_op(MAX, 3n)) !== 6148914691236517205n) {
  throw new Error("u64_div_op MAX/3 failed: " + BigInt.asUintN(64, e.u64_div_op(MAX, 3n)));
}
if (BigInt.asUintN(64, e.u64_rem_op(MAX, 7n)) !== 1n) {
  throw new Error("u64_rem_op MAX%7 failed: " + BigInt.asUintN(64, e.u64_rem_op(MAX, 7n)));
}
if (e.vol_rw() !== 77n) throw new Error("vol_rw=" + e.vol_rw());
"#;
    compile_and_eval_wasm(src, true, check);
    compile_and_eval_wasm(src, false, check);
}

#[test]
fn wasm32_zevos_custom_imports_typed_exports_and_max_pages() {
    let src = r#"
extern "zevos" fn chan_send(cap: i32, ptr: i32, len: i32, transfer_cap: i32) -> i32
extern "zevos" fn cell_spawn(wasm_cap: i32, init_cap: i32, fuel: i64) -> i32
extern "zevos" fn cell_yield()

@export("cell_main")
fn cell_main(init_cap: i32) -> i32 {
    let s = chan_send(init_cap, 128 as i32, 16 as i32, 3 as i32)
    let c = cell_spawn(9 as i32, init_cap, 50000)
    cell_yield()
    return s + c
}
"#;
    let imports_js = r#"{
  zevos: {
    chan_send(cap, ptr, len, transfer_cap) {
      if (typeof cap !== "number" || typeof ptr !== "number" || typeof len !== "number" || typeof transfer_cap !== "number") {
        throw new Error("expected i32 numbers for chan_send");
      }
      return cap + ptr + len + transfer_cap;
    },
    cell_spawn(wasm_cap, init_cap, fuel) {
      if (typeof wasm_cap !== "number" || typeof init_cap !== "number" || typeof fuel !== "bigint") {
        throw new Error("expected (i32, i32, i64) for cell_spawn");
      }
      if (fuel !== 50000n) throw new Error("fuel=" + fuel);
      return wasm_cap + init_cap;
    },
    cell_yield() {
      globalThis.__yielded = (globalThis.__yielded || 0) + 1;
    }
  }
}"#;
    let check = r#"
const imps = WebAssembly.Module.imports(mod);
if (imps.length !== 3) throw new Error("expected 3 imports, got " + JSON.stringify(imps));
for (const imp of imps) {
  if (imp.module !== "zevos") throw new Error("unexpected import module " + imp.module);
}
const got = e.cell_main(7);
if (typeof got !== "number" || got !== (7 + 128 + 16 + 3 + 9 + 7)) {
  throw new Error("cell_main=" + got + " typeof=" + typeof got);
}
if (globalThis.__yielded !== 1) throw new Error("cell_yield not called");
e.memory.grow(16); // 16 -> 32 pages succeeds
let threw = false;
try { e.memory.grow(1); } catch (_) { threw = true; }
if (!threw) throw new Error("expected memory.grow past max_pages=32 to fail");
"#;
    let mode = ObjectOptions {
        emit_obj: false,
        freestanding: true,
        wasm_max_pages: Some(32),
    };
    compile_and_eval_wasm_with_mode(src, true, mode, imports_js, check);

    // Native target must reject non-"C" extern ABI cleanly.
    let native_src = format!("{}\nfn main() -> i64 {{ return 0 }}\n", src);
    let err = compile_source(&native_src, CompileOptions::default())
        .err()
        .expect("expected native rejection for extern \"zevos\"");
    assert!(err.iter().any(|d| d.code == "Z3003"), "got {:?}", err);
}

#[test]
fn wasm32_multiword_strings_sbuf_and_closures() {
    let src = r#"
fn maybe_pos(x: i64) -> Option[i64] {
    if x > 0 {
        return Some(x * 2)
    }
    return None
}

fn check_word(s: str) -> Result[str, i64] {
    if s == "zevos" {
        return Ok(str_slice(s, 0, 3))
    }
    return Err(str_len(s))
}

fn apply(f: fn(i64) -> i64, x: i64) -> i64 {
    return f(x)
}

fn double(x: i64) -> i64 {
    return x * 2
}

@export("run_all")
fn run_all() -> i64 {
    var acc: i64 = 0
    match maybe_pos(21) {
        Some(v) => { acc = acc + v }
        None => { return -1 }
    }
    match maybe_pos(-5) {
        Some(_) => { return -2 }
        None => { acc = acc + 1 }
    }
    match check_word("zevos") {
        Ok(p) => {
            if p != "zev" { return -3 }
            acc = acc + str_byte_at(p, 0)
        }
        Err(_) => { return -4 }
    }
    match check_word("no") {
        Ok(_) => { return -5 }
        Err(n) => { acc = acc + n }
    }
    region r {
        var b = sbuf_new(r, 4)
        sbuf_push_str(mut b, "hello")
        sbuf_push_byte(mut b, 32)
        sbuf_push_str(mut b, "zevos")
        let full = sbuf_as_str(ref b)
        if full != "hello zevos" { return -6 }
        acc = acc + str_len(full)
        sbuf_clear(mut b)
        if sbuf_len(ref b) != 0 { return -7 }
    }
    let scale: i64 = 3
    let mul = |x: i64| x * scale + 1
    acc = acc + apply(double, 5) + apply(mul, 4)
    return acc
}

fn main() -> i64 {
    return run_all()
}
"#;
    // 42 + 1 + 90('z'?) wait: 'z' is 122! 42 + 1 + 122 + 2 + 11 + 10 + 13 = 201
    let check = r#"
const got = e.run_all();
if (got !== 201n) throw new Error("run_all=" + got);
if (e.main() !== 201n) throw new Error("main=" + e.main());
"#;
    compile_and_eval_wasm(src, true, check);
    compile_and_eval_wasm(src, false, check);
}
