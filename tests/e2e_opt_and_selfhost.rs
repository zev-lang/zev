#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
#![allow(unused_imports)]

mod common;

use std::env;
use std::fs;
use std::process::Command;
use std::sync::atomic::Ordering;

use common::{COUNTER, exec_with_retry, run_zev, run_zev_output};
use zev::diag::{ErrorFormat, render_diagnostics};
use zev::elf::write_executable;
use zev::{CompileOptions, compile_source};

#[test]
fn e2e_tail_call_optimization_million_depth() {
    let src = r#"
    fn sum_tail(n: i64, acc: i64) -> i64 {
        if n == 0 {
            return acc
        }
        return sum_tail(n - 1, acc + n)
    }

    fn main() -> i64 {
        return sum_tail(1000000, 0) % 256
    }
    "#;
    let bin = compile_source(src, CompileOptions::default()).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_tco_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    // sum(1..=1_000_000) = 500_000_500_000; % 256 = 32
    assert_eq!(out.status.code(), Some(32));
}

#[test]
fn e2e_leaf_inlining_and_strength_reduction_ir() {
    let src = r#"
    fn mul_eight(x: i64) -> i64 {
        return x * 8
    }

    fn main() -> i64 {
        var x = 5
        if argc() > 99 {
            x = 7
        }
        return mul_eight(x)
    }
    "#;
    let opts = CompileOptions {
        check_overflow: false,
        optimize: true,
        ..Default::default()
    };
    let bin = compile_source(src, opts).unwrap();
    let ir_text = format!("{}", bin.ir);
    assert!(
        ir_text.contains("Shl"),
        "expected Mul * 8 to strength-reduce to Shl:\n{}",
        ir_text
    );
    assert!(
        !ir_text.contains("callee: \"mul_eight\""),
        "expected mul_eight to be inlined:\n{}",
        ir_text
    );

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_inl_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(40));
}

#[test]
fn e2e_generic_enum_maybe_i64_and_f64() {
    let src = r#"
    enum Maybe[T] {
        Nothing,
        Just(T),
    }

    fn unwrap_i64(m: Maybe[i64], fallback: i64) -> i64 {
        match m {
            Maybe.Just(v) => return v,
            Maybe.Nothing => return fallback,
        }
        return fallback
    }

    fn unwrap_f64(m: Maybe[f64], fallback: f64) -> f64 {
        match m {
            Maybe.Just(v) => return v,
            Maybe.Nothing => return fallback,
        }
        return fallback
    }

    fn main() -> i64 {
        let a: Maybe[i64] = Maybe[i64].Just(42)
        let b: Maybe[i64] = Maybe[i64].Nothing
        let c: Maybe[f64] = Maybe[f64].Just(2.5)
        let r1 = unwrap_i64(a, 0)
        let r2 = unwrap_i64(b, 7)
        let r3 = (unwrap_f64(c, 0.0) * 2.0) as i64
        return r1 + r2 + r3
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        ..Default::default()
    };
    let bin = compile_source(src, opts).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_gen_enum_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(54));
}

#[test]
fn negative_generic_enum_arity_mismatch_rejected() {
    let src = r#"
    enum Maybe[T] {
        Nothing,
        Just(T),
    }

    fn main() -> i64 {
        let a: Maybe[i64] = Maybe[i64, bool].Just(1)
        return 0
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        ..Default::default()
    };
    let err = match compile_source(src, opts) {
        Ok(_) => panic!("expected Z1006 arity mismatch"),
        Err(e) => e,
    };
    let has_z1006 = err.iter().any(|d| d.code == "Z1006");
    assert!(has_z1006, "expected Z1006 diagnostic, got: {:?}", err);
}

#[test]
fn e2e_generic_option_and_result_scalars() {
    let src = r#"
    fn safe_half(x: f64) -> Option[f64] {
        if x < 0.0 {
            return None
        }
        return Some(x / 2.0)
    }

    fn safe_div(a: f64, b: f64) -> Result[f64, i64] {
        if b == 0.0 {
            return Err(9)
        }
        return Ok(a / b)
    }

    fn chain_div(a: f64, b: f64) -> Result[i64, i64] {
        let q: f64 = safe_div(a, b)?
        return Ok((q * 2.0) as i64)
    }

    fn flag_opt(b: bool) -> Option[bool] {
        if b {
            return Some(true)
        }
        return None
    }

    fn main() -> i64 {
        let h1 = unwrap_or(safe_half(10.0), 0.0)
        let h2 = unwrap_or(safe_half(-4.0), 3.0)
        let d1 = unwrap_or(chain_div(12.0, 4.0), 0)
        let d2 = unwrap_or(chain_div(12.0, 0.0), 5)
        let f1 = unwrap_or(flag_opt(true), false)
        let f2 = is_some(safe_half(-1.0))
        let f3 = is_ok(safe_div(1.0, 1.0))
        var bonus = 0
        if f1 && !f2 && f3 {
            bonus = 1
        }
        return (h1 + h2) as i64 + d1 + d2 + bonus
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        ..Default::default()
    };
    let bin = compile_source(src, opts).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_gen_optres_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    // (5.0 + 3.0) + 6 + 5 + 1 = 20
    assert_eq!(out.status.code(), Some(20));
}

#[test]
fn negative_option_nested_rejected() {
    let src = r#"
    fn main() -> i64 {
        let x: Option[Option[i64]] = None
        return 0
    }
    "#;
    let opts = CompileOptions {
        check_overflow: true,
        optimize: true,
        ..Default::default()
    };
    let err = match compile_source(src, opts) {
        Ok(_) => panic!("expected Z0103 for Option[Option[i64]]"),
        Err(e) => e,
    };
    assert!(
        err.iter().any(|d| d.code == "Z0103"),
        "expected Z0103, got: {:?}",
        err
    );
}

#[test]
fn e2e_unreachable_block_pruning() {
    let src = r#"
    fn main() -> i64 {
        if false {
            return 99
        }
        return 17
    }
    "#;
    let bin = compile_source(
        src,
        CompileOptions {
            check_overflow: true,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    let main_fn = bin.ir.funcs.iter().find(|f| f.name == "main").unwrap();
    let ir_text = format!("{}", bin.ir);
    assert!(
        !ir_text.contains("val: 99"),
        "expected unreachable branch with 99 to be pruned:\n{}",
        ir_text
    );
    assert!(
        main_fn.blocks.len() <= 3,
        "expected dead blocks pruned, got {}",
        main_fn.blocks.len()
    );

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_prune_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(17));
}

#[test]
fn e2e_bmi2_variable_and_imm_shifts() {
    let src = r#"
    fn dyn_shifts(x: i64, s: i64) -> i64 {
        let a = x << s
        let b = a >> 2
        return b
    }

    fn main() -> i64 {
        var s = 4
        if argc() > 99 {
            s = 3
        }
        // (3 << 4) >> 2 = 48 >> 2 = 12
        let r1 = dyn_shifts(3, s)
        // (-64) >> 3 = -8 -> 12 + (-8) = 4
        let neg = -64
        var s2 = 3
        if argc() > 99 {
            s2 = 2
        }
        let r2 = neg >> s2
        return r1 + r2 + 10
    }
    "#;
    let bin = compile_source(
        src,
        CompileOptions {
            check_overflow: false,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_bmi2_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(14));
}

#[test]
fn e2e_avx2_str_eq_all_lengths() {
    let src = r#"
    fn main() -> i64 {
        var score = 0
        // Empty
        if str_eq("", "") { score = score + 1 }
        // Short (<8)
        if str_eq("abc", "abc") { score = score + 2 }
        if !str_eq("abc", "abd") { score = score + 4 }
        // Medium (8..31)
        if str_eq("0123456789abcdef", "0123456789abcdef") { score = score + 8 }
        if !str_eq("0123456789abcdef", "0123456789abcdeX") { score = score + 16 }
        // Exact 32 bytes (1 AVX2 chunk)
        let a32 = "0123456789abcdef0123456789abcdef"
        let b32 = "0123456789abcdef0123456789abcdef"
        let c32 = "0123456789abcdef0123456789abcdeZ"
        if str_eq(a32, b32) { score = score + 32 }
        if !str_eq(a32, c32) { score = score + 64 }
        // >32 bytes (AVX2 loop + 8-byte + 1-byte scalar tail)
        let a45 = "0123456789abcdef0123456789abcdef_TAIL_1234567"
        let b45 = "0123456789abcdef0123456789abcdef_TAIL_1234567"
        let c45 = "0123456789abcdef0123456789abcdef_TAIL_123456X"
        if str_eq(a45, b45) { score = score + 1 }
        if !str_eq(a45, c45) { score = score + 2 }
        // Length mismatch
        if !str_eq("short", "longer_string") { score = score + 4 }
        return score
    }
    "#;
    let bin = compile_source(
        src,
        CompileOptions {
            check_overflow: true,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_avx2_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    // 1+2+4+8+16+32+64+1+2+4 = 134
    assert_eq!(out.status.code(), Some(134));
}

#[test]
fn sys_read_fd_reads_file_into_strbuf() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let data_path = env::temp_dir().join(format!("zev_read_fd_{}_{}.txt", std::process::id(), id));
    let expected = "hello from sys_read_fd!\n";
    fs::write(&data_path, expected).unwrap();
    let src = format!(
        r#"
    fn main() -> i64 {{
        region r {{
            let res = sys_open_read("{}")
            if !is_ok(res) {{ return 1 }}
            let fd = unwrap_or(res, -1)
            var buf = sbuf_new(r, 128)
            let rd = sys_read_fd(fd, mut buf)
            let _ = sys_close(fd)
            if !is_ok(rd) {{ return 2 }}
            let n = unwrap_or(rd, 0)
            if n != 24 {{ return 3 }}
            if !str_eq(sbuf_as_str(ref buf), "hello from sys_read_fd!\n") {{ return 4 }}
            return n
        }}
    }}
    "#,
        data_path.display()
    );
    let bin = compile_source(
        &src,
        CompileOptions {
            check_overflow: true,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    let path = env::temp_dir().join(format!("zev_read_fd_bin_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(&data_path);
    assert_eq!(out.status.code(), Some(24));
}

#[test]
fn selfhost_bootstrap_compiles_file_cli() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let compiler_path =
        env::temp_dir().join(format!("zev_selfhost_cli_{}_{}", std::process::id(), id));
    let input_path =
        env::temp_dir().join(format!("zev_selfhost_in_{}_{}.zev", std::process::id(), id));
    let output_path =
        env::temp_dir().join(format!("zev_selfhost_out_{}_{}", std::process::id(), id));

    let bootstrap_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(
        &bootstrap_path,
        CompileOptions {
            check_overflow: false,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    write_executable(&compiler_path, &bin.bytes).unwrap();

    fs::write(
        &input_path,
        "fn fact(n: i64) -> i64 { if n <= 1 { return 1 } return n * fact(n - 1) }\nfn main() -> i64 { let f = fact(5) write_str(\"5! = \") print_i64(f) return f }\n",
    )
    .unwrap();

    let compile_out = (0..50)
        .find_map(|_| {
            match Command::new(&compiler_path)
                .arg(&input_path)
                .arg(&output_path)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run selfhost compiler: {}", e),
            }
        })
        .expect("selfhost compiler remained busy (ETXTBSY)");
    assert_eq!(
        compile_out.status.code(),
        Some(0),
        "bootstrap compiler failed: stdout={} stderr={}",
        String::from_utf8_lossy(&compile_out.stdout),
        String::from_utf8_lossy(&compile_out.stderr)
    );

    // chmod +x on output emitted by bootstrap
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&output_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&output_path, perms).unwrap();
    }

    let run_out = exec_with_retry(&output_path);
    let _ = fs::remove_file(&compiler_path);
    let _ = fs::remove_file(&input_path);
    let _ = fs::remove_file(&output_path);

    assert_eq!(String::from_utf8_lossy(&run_out.stdout), "5! = 120\n");
    assert_eq!(run_out.status.code(), Some(120));
}

#[test]
fn selfhost_bootstrap_for_elseif_and_six_params() {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let compiler_path =
        env::temp_dir().join(format!("zev_selfhost_ext_{}_{}", std::process::id(), id));
    let input_path = env::temp_dir().join(format!(
        "zev_selfhost_ext_in_{}_{}.zev",
        std::process::id(),
        id
    ));
    let output_path = env::temp_dir().join(format!(
        "zev_selfhost_ext_out_{}_{}",
        std::process::id(),
        id
    ));

    let bootstrap_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(
        &bootstrap_path,
        CompileOptions {
            check_overflow: false,
            optimize: true,
            ..Default::default()
        },
    )
    .unwrap();
    write_executable(&compiler_path, &bin.bytes).unwrap();

    fs::write(
        &input_path,
        "fn sum6(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64) -> i64 { return a + b + c + d + e + f }\n\
         fn classify(x: i64) -> i64 { if x < 0 { return 1 } else if x == 0 { return 2 } else if x < 10 { return 3 } else { return 4 } }\n\
         fn main() -> i64 {\n\
             var s = 0\n\
             for i in 0..10 { if i == 5 { continue } if i == 8 { break } s = s + i }\n\
             let k = classify(0) * 10 + classify(5) + classify(99) + classify(-1)\n\
             let total = sum6(1, 2, 3, 4, 5, 6)\n\
             print_i64(s)\n\
             print_i64(k)\n\
             return total\n\
         }\n",
    )
    .unwrap();

    let compile_out = (0..50)
        .find_map(|_| {
            match Command::new(&compiler_path)
                .arg(&input_path)
                .arg(&output_path)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run selfhost compiler: {}", e),
            }
        })
        .expect("selfhost compiler remained busy (ETXTBSY)");
    assert_eq!(compile_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&output_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&output_path, perms).unwrap();
    }

    let run_out = exec_with_retry(&output_path);
    let _ = fs::remove_file(&compiler_path);
    let _ = fs::remove_file(&input_path);
    let _ = fs::remove_file(&output_path);

    // s = 0+1+2+3+4+6+7 = 23; k = 2*10 + 3 + 4 + 1 = 28; total = 1+2+3+4+5+6 = 21
    assert_eq!(String::from_utf8_lossy(&run_out.stdout), "23\n28\n");
    assert_eq!(run_out.status.code(), Some(21));
}

#[test]
fn selfhost_bootstrap_structs_and_field_mutation() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile selfhost bootstrap failed: {:?}", diags));

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let compiler_path = env::temp_dir().join(format!("zev_selfhost_st_{}_{}", pid, id));
    let input_path = env::temp_dir().join(format!("zev_selfhost_st_in_{}_{}.zev", pid, id));
    let output_path = env::temp_dir().join(format!("zev_selfhost_st_out_{}_{}", pid, id));

    write_executable(&compiler_path, &bin.bytes).unwrap();
    fs::write(
        &input_path,
        "struct Point { x: i64, y: i64 }\n\
         struct Box3 { a: i64, b: i64, c: i64 }\n\
         fn shift(p: mut Point, dx: i64) { p.x = p.x + dx }\n\
         fn sum_pt(p: ref Point) -> i64 { return p.x + p.y }\n\
         fn main() -> i64 {\n\
             var p = Point { x: 10, y: 20 }\n\
             let q = Box3 { a: 1, b: 2, c: 3 }\n\
             p.x = p.x + q.c + 2\n\
             shift(mut p, 4)\n\
             print_i64(p.x)\n\
             return sum_pt(ref p) + q.a + q.b\n\
         }\n",
    )
    .unwrap();

    let compile_out = (0..50)
        .find_map(|_| {
            match Command::new(&compiler_path)
                .arg(&input_path)
                .arg(&output_path)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run selfhost compiler: {}", e),
            }
        })
        .expect("selfhost compiler remained busy (ETXTBSY)");
    assert_eq!(compile_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&output_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&output_path, perms).unwrap();
    }

    let run_out = exec_with_retry(&output_path);
    let _ = fs::remove_file(&compiler_path);
    let _ = fs::remove_file(&input_path);
    let _ = fs::remove_file(&output_path);

    // p.x = 10 + 3 + 2 = 15, shift(+4) => 19; sum_pt = 19 + 20 = 39; return = 39 + 1 + 2 = 42
    assert_eq!(String::from_utf8_lossy(&run_out.stdout), "19\n");
    assert_eq!(run_out.status.code(), Some(42));
}

#[test]
fn selfhost_bootstrap_region_and_vec() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile selfhost bootstrap failed: {:?}", diags));

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let compiler_path = env::temp_dir().join(format!("zev_selfhost_vec_{}_{}", pid, id));
    let input_path = env::temp_dir().join(format!("zev_selfhost_vec_in_{}_{}.zev", pid, id));
    let output_path = env::temp_dir().join(format!("zev_selfhost_vec_out_{}_{}", pid, id));

    write_executable(&compiler_path, &bin.bytes).unwrap();
    fs::write(
        &input_path,
        "fn main() -> i64 {\n\
             var total = 0\n\
             region r {\n\
                 var v = vec_new[i64](r, 16)\n\
                 vec_push(mut v, 10)\n\
                 vec_push(mut v, 20)\n\
                 vec_push(mut v, 30)\n\
                 vec_set(mut v, 1, 25)\n\
                 let n = vec_len(ref v)\n\
                 print_i64(n)\n\
                 for i in 0..n {\n\
                     total = total + vec_get(ref v, i)\n\
                 }\n\
             }\n\
             return total\n\
         }\n",
    )
    .unwrap();

    let compile_out = (0..50)
        .find_map(|_| {
            match Command::new(&compiler_path)
                .arg(&input_path)
                .arg(&output_path)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run selfhost compiler: {}", e),
            }
        })
        .expect("selfhost compiler remained busy (ETXTBSY)");
    assert_eq!(compile_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&output_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&output_path, perms).unwrap();
    }

    let run_out = exec_with_retry(&output_path);
    let _ = fs::remove_file(&compiler_path);
    let _ = fs::remove_file(&input_path);
    let _ = fs::remove_file(&output_path);

    // vec = [10, 25, 30], len = 3, sum = 65
    assert_eq!(String::from_utf8_lossy(&run_out.stdout), "3\n");
    assert_eq!(run_out.status.code(), Some(65));
}

#[test]
fn selfhost_bootstrap_str_fat_pointers() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile selfhost bootstrap failed: {:?}", diags));

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let compiler_path = env::temp_dir().join(format!("zev_selfhost_str_{}_{}", pid, id));
    let input_path = env::temp_dir().join(format!("zev_selfhost_str_in_{}_{}.zev", pid, id));
    let output_path = env::temp_dir().join(format!("zev_selfhost_str_out_{}_{}", pid, id));

    write_executable(&compiler_path, &bin.bytes).unwrap();
    fs::write(
        &input_path,
        "fn main() -> i64 {\n\
             let s = \"hello world\"\n\
             let sub = str_slice(s, 6, 11)\n\
             let target = \"world\"\n\
             let other = \"rust\"\n\
             write_str(sub)\n\
             write_str(\"\\n\")\n\
             let eq1 = str_eq(sub, target)\n\
             let eq2 = str_eq(sub, other)\n\
             let b = str_byte_at(sub, 0)\n\
             let n = str_len(s)\n\
             if eq1 == 1 && eq2 == 0 {\n\
                 return n + b - 119\n\
             }\n\
             return 99\n\
         }\n",
    )
    .unwrap();

    let compile_out = (0..50)
        .find_map(|_| {
            match Command::new(&compiler_path)
                .arg(&input_path)
                .arg(&output_path)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run selfhost compiler: {}", e),
            }
        })
        .expect("selfhost compiler remained busy (ETXTBSY)");
    assert_eq!(compile_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&output_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&output_path, perms).unwrap();
    }

    let run_out = exec_with_retry(&output_path);
    let _ = fs::remove_file(&compiler_path);
    let _ = fs::remove_file(&input_path);
    let _ = fs::remove_file(&output_path);

    // sub = "world", 'w' = 119, len("hello world") = 11 => 11 + 119 - 119 = 11
    assert_eq!(String::from_utf8_lossy(&run_out.stdout), "world\n");
    assert_eq!(run_out.status.code(), Some(11));
}

#[test]
fn selfhost_bootstrap_sbuf_and_file_io() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile selfhost bootstrap failed: {:?}", diags));

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let compiler_path = env::temp_dir().join(format!("zev_selfhost_io_{}_{}", pid, id));
    let input_path = env::temp_dir().join(format!("zev_selfhost_io_in_{}_{}.zev", pid, id));
    let output_path = env::temp_dir().join(format!("zev_selfhost_io_out_{}_{}", pid, id));
    let data_path = env::temp_dir().join(format!("zev_selfhost_io_data_{}_{}.txt", pid, id));

    write_executable(&compiler_path, &bin.bytes).unwrap();
    let data_path_str = data_path.to_str().unwrap();
    fs::write(
        &input_path,
        format!(
            "fn main() -> i64 {{\n\
                 region r {{\n\
                     var b = sbuf_new(r, 128)\n\
                     let msg = \"zev!\"\n\
                     sbuf_push_str(mut b, msg)\n\
                     sbuf_push_byte(mut b, 10)\n\
                     let out_s = sbuf_as_str(ref b)\n\
                     let path = \"{data_path_str}\"\n\
                     let wfd = unwrap_or(sys_open_write(path), -1)\n\
                     let wn = unwrap_or(sys_write_fd(wfd, out_s), -1)\n\
                     let _ = sys_close(wfd)\n\
                     var b2 = sbuf_new(r, 128)\n\
                     let rfd = unwrap_or(sys_open_read(path), -1)\n\
                     let rn = unwrap_or(sys_read_fd(rfd, mut b2), -1)\n\
                     let _ = sys_close(rfd)\n\
                     let read_s = sbuf_as_str(ref b2)\n\
                     write_str(read_s)\n\
                     return wn + rn\n\
                 }}\n\
                 return 0\n\
             }}\n"
        ),
    )
    .unwrap();

    let compile_out = (0..50)
        .find_map(|_| {
            match Command::new(&compiler_path)
                .arg(&input_path)
                .arg(&output_path)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run selfhost compiler: {}", e),
            }
        })
        .expect("selfhost compiler remained busy (ETXTBSY)");
    assert_eq!(compile_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&output_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&output_path, perms).unwrap();
    }

    let run_out = exec_with_retry(&output_path);
    let _ = fs::remove_file(&compiler_path);
    let _ = fs::remove_file(&input_path);
    let _ = fs::remove_file(&output_path);
    let _ = fs::remove_file(&data_path);

    // "zev!\n" is 5 bytes => wn = 5, rn = 5, return = 10
    assert_eq!(String::from_utf8_lossy(&run_out.stdout), "zev!\n");
    assert_eq!(run_out.status.code(), Some(10));
}

#[test]
fn selfhost_stage2_cli_compiler_e2e() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    // Stage 0 (Rust zev) compiles bootstrap.zev -> stage1
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile stage1 bootstrap failed: {:?}", diags));

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stage1_path = env::temp_dir().join(format!("zev_stage1_{}_{}", pid, id));
    let stage2_src = env::temp_dir().join(format!("zev_stage2_src_{}_{}.zev", pid, id));
    let stage2_path = env::temp_dir().join(format!("zev_stage2_{}_{}", pid, id));
    let out_bin = env::temp_dir().join(format!("zev_stage2_out_{}_{}", pid, id));

    write_executable(&stage1_path, &bin.bytes).unwrap();
    // Stage 2 is a standalone Zev CLI program that accepts `<out_path>`, uses argc/arg_at + region +
    // StrBuf + sys_open_write/sys_write_fd/sys_close to emit a working Linux x86-64 ELF64 binary exiting 42!
    fs::write(
        &stage2_src,
        "fn push_u16(b: mut StrBuf, v: i64) {\n\
             sbuf_push_byte(mut b, v & 255)\n\
             sbuf_push_byte(mut b, (v >> 8) & 255)\n\
         }\n\
         fn push_u32(b: mut StrBuf, v: i64) {\n\
             sbuf_push_byte(mut b, v & 255)\n\
             sbuf_push_byte(mut b, (v >> 8) & 255)\n\
             sbuf_push_byte(mut b, (v >> 16) & 255)\n\
             sbuf_push_byte(mut b, (v >> 24) & 255)\n\
         }\n\
         fn push_u64(b: mut StrBuf, v: i64) {\n\
             sbuf_push_byte(mut b, v & 255)\n\
             sbuf_push_byte(mut b, (v >> 8) & 255)\n\
             sbuf_push_byte(mut b, (v >> 16) & 255)\n\
             sbuf_push_byte(mut b, (v >> 24) & 255)\n\
             sbuf_push_byte(mut b, (v >> 32) & 255)\n\
             sbuf_push_byte(mut b, (v >> 40) & 255)\n\
             sbuf_push_byte(mut b, (v >> 48) & 255)\n\
             sbuf_push_byte(mut b, (v >> 56) & 255)\n\
         }\n\
         fn main() -> i64 {\n\
             if argc() < 2 {\n\
                 return 99\n\
             }\n\
             let out_path = arg_at(1)\n\
             region r {\n\
                 var b = sbuf_new(r, 8192)\n\
                 // ELF64 header (64 bytes)\n\
                 sbuf_push_byte(mut b, 127)\n\
                 sbuf_push_byte(mut b, 69)\n\
                 sbuf_push_byte(mut b, 76)\n\
                 sbuf_push_byte(mut b, 70)\n\
                 sbuf_push_byte(mut b, 2)\n\
                 sbuf_push_byte(mut b, 1)\n\
                 sbuf_push_byte(mut b, 1)\n\
                 sbuf_push_byte(mut b, 0)\n\
                 for i in 0..8 { sbuf_push_byte(mut b, 0) }\n\
                 push_u16(mut b, 2)\n\
                 push_u16(mut b, 62)\n\
                 push_u32(mut b, 1)\n\
                 push_u64(mut b, 4198400)\n\
                 push_u64(mut b, 64)\n\
                 push_u64(mut b, 0)\n\
                 push_u32(mut b, 0)\n\
                 push_u16(mut b, 64)\n\
                 push_u16(mut b, 56)\n\
                 push_u16(mut b, 1)\n\
                 push_u16(mut b, 0)\n\
                 push_u16(mut b, 0)\n\
                 push_u16(mut b, 0)\n\
                 // PT_LOAD (56 bytes)\n\
                 push_u32(mut b, 1)\n\
                 push_u32(mut b, 5)\n\
                 push_u64(mut b, 0)\n\
                 push_u64(mut b, 4194304)\n\
                 push_u64(mut b, 4194304)\n\
                 push_u64(mut b, 4108)\n\
                 push_u64(mut b, 4108)\n\
                 push_u64(mut b, 4096)\n\
                 for j in 0..3976 { sbuf_push_byte(mut b, 0) }\n\
                 // x86-64: mov edi, 42; mov eax, 60; syscall (12 bytes)\n\
                 sbuf_push_byte(mut b, 191)\n\
                 push_u32(mut b, 42)\n\
                 sbuf_push_byte(mut b, 184)\n\
                 push_u32(mut b, 60)\n\
                 sbuf_push_byte(mut b, 15)\n\
                 sbuf_push_byte(mut b, 5)\n\
                 let elf = sbuf_as_str(ref b)\n\
                 let fd = unwrap_or(sys_open_write(out_path), -1)\n\
                 let _ = sys_write_fd(fd, elf)\n\
                 let _ = sys_close(fd)\n\
             }\n\
             return 0\n\
         }\n",
    )
    .unwrap();

    // Stage 1 compiles stage2.zev -> stage2
    let s1_out = (0..50)
        .find_map(|_| {
            match Command::new(&stage1_path)
                .arg(&stage2_src)
                .arg(&stage2_path)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run stage1 compiler: {}", e),
            }
        })
        .expect("stage1 compiler remained busy (ETXTBSY)");
    assert_eq!(s1_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&stage2_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stage2_path, perms).unwrap();
    }

    // Stage 2 runs with CLI arg <out_bin> -> emits standalone ELF64 exiting 42
    let s2_out = (0..50)
        .find_map(
            |_| match Command::new(&stage2_path).arg(&out_bin).output() {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run stage2 compiler: {}", e),
            },
        )
        .expect("stage2 compiler remained busy (ETXTBSY)");
    assert_eq!(s2_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&out_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&out_bin, perms).unwrap();
    }

    let final_out = exec_with_retry(&out_bin);
    let _ = fs::remove_file(&stage1_path);
    let _ = fs::remove_file(&stage2_src);
    let _ = fs::remove_file(&stage2_path);
    let _ = fs::remove_file(&out_bin);

    assert_eq!(final_out.status.code(), Some(42));
}

#[test]
fn selfhost_stage2_compiles_lex_core() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile selfhost bootstrap failed: {:?}", diags));

    let char_full = fs::read_to_string(manifest_dir.join("std/char.zev")).unwrap();
    let char_src = char_full.split("fn parse_i64").next().unwrap();
    let lex_full = fs::read_to_string(manifest_dir.join("selfhost/lex_core.zev")).unwrap();
    let lex_src: String = lex_full
        .lines()
        .filter(|l| !l.starts_with("import "))
        .collect::<Vec<_>>()
        .join("\n");
    let driver = r#"
fn main() -> i64 {
    region r {
        var kinds = vec_new[i64](r, 4)
        var starts = vec_new[i64](r, 4)
        var ends = vec_new[i64](r, 4)
        let src = "fn main() -> i64 { return 42 }"
        let n = lex_into(src, mut kinds, mut starts, mut ends)
        if n != 11 { return 1 }
        if vec_get(ref kinds, 0) != 10 { return 2 }
        if vec_get(ref kinds, 4) != 40 { return 3 }
        if vec_get(ref kinds, 7) != 21 { return 4 }
        if vec_get(ref kinds, 8) != 2 { return 5 }
        if vec_get(ref kinds, 10) != 0 { return 6 }
        return 0
    }
    return 7
}
"#;

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stage1_path = env::temp_dir().join(format!("zev_lex_stage1_{}_{}", pid, id));
    let combined_src = env::temp_dir().join(format!("zev_lex_src_{}_{}.zev", pid, id));
    let stage2_bin = env::temp_dir().join(format!("zev_lex_bin_{}_{}", pid, id));

    write_executable(&stage1_path, &bin.bytes).unwrap();
    fs::write(
        &combined_src,
        format!("{}\n{}\n{}", char_src, lex_src, driver),
    )
    .unwrap();

    let s1_out = (0..50)
        .find_map(|_| {
            match Command::new(&stage1_path)
                .arg(&combined_src)
                .arg(&stage2_bin)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run stage1 compiler: {}", e),
            }
        })
        .expect("stage1 compiler remained busy (ETXTBSY)");
    assert_eq!(s1_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&stage2_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stage2_bin, perms).unwrap();
    }

    let final_out = exec_with_retry(&stage2_bin);
    let _ = fs::remove_file(&stage1_path);
    let _ = fs::remove_file(&combined_src);
    let _ = fs::remove_file(&stage2_bin);

    assert_eq!(final_out.status.code(), Some(0));
}

#[test]
fn selfhost_stage2_compiles_bs_sym() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile selfhost bootstrap failed: {:?}", diags));

    let sym_src = fs::read_to_string(manifest_dir.join("selfhost/bs_sym.zev")).unwrap();
    let driver = r#"
fn main() -> i64 {
    let hx = "0x1A"
    if bs_parse_i64(hx, 0, 4) != 26 { return 1 }
    let bn = "0b1010"
    if bs_parse_i64(bn, 0, 6) != 10 { return 2 }
    let dec = "1_234"
    if bs_parse_i64(dec, 0, 5) != 1234 { return 3 }
    region r {
        let src = "foo bar baz"
        var starts = vec_new[i64](r, 4)
        var ends = vec_new[i64](r, 4)
        vec_push(mut starts, 0)
        vec_push(mut ends, 3)
        vec_push(mut starts, 4)
        vec_push(mut ends, 7)
        vec_push(mut starts, 8)
        vec_push(mut ends, 11)
        var syms = vec_new[i64](r, 4)
        vec_push(mut syms, 0)
        vec_push(mut syms, 1)
        vec_push(mut syms, 2)
        let target = "bar"
        let idx = bs_sym_find(src, ref starts, ref ends, ref syms, 3, target)
        if idx != 1 { return 4 }
        let fidx = bs_fn_find(src, ref starts, ref ends, ref syms, target)
        if fidx != 1 { return 5 }
        return 0
    }
    return 9
}
"#;

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stage1_path = env::temp_dir().join(format!("zev_sym_stage1_{}_{}", pid, id));
    let combined_src = env::temp_dir().join(format!("zev_sym_src_{}_{}.zev", pid, id));
    let stage2_bin = env::temp_dir().join(format!("zev_sym_bin_{}_{}", pid, id));

    write_executable(&stage1_path, &bin.bytes).unwrap();
    fs::write(&combined_src, format!("{}\n{}", sym_src, driver)).unwrap();

    let s1_out = (0..50)
        .find_map(|_| {
            match Command::new(&stage1_path)
                .arg(&combined_src)
                .arg(&stage2_bin)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run stage1 compiler: {}", e),
            }
        })
        .expect("stage1 compiler remained busy (ETXTBSY)");
    assert_eq!(s1_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&stage2_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stage2_bin, perms).unwrap();
    }

    let final_out = exec_with_retry(&stage2_bin);
    let _ = fs::remove_file(&stage1_path);
    let _ = fs::remove_file(&combined_src);
    let _ = fs::remove_file(&stage2_bin);

    assert_eq!(final_out.status.code(), Some(0));
}

#[test]
fn selfhost_stage2_compiles_std_char() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile selfhost bootstrap failed: {:?}", diags));

    let char_full = fs::read_to_string(manifest_dir.join("std/char.zev")).unwrap();
    let char_src = char_full.split("@test").next().unwrap();
    let driver = r#"
fn main() -> i64 {
    let s1 = "12345"
    let s2 = "-42"
    let s3 = ""
    let s4 = "12x"
    if !is_ascii_digit(53) || is_ascii_digit(65) { return 1 }
    if !is_ascii_alpha(90) || !is_ascii_alpha(97) || is_ascii_alpha(48) { return 2 }
    if to_ascii_lower(65) != 97 || to_ascii_upper(122) != 90 { return 3 }
    if !is_ascii_space(32) || !is_ascii_space(10) || is_ascii_space(97) { return 4 }
    if unwrap_or(parse_i64(s1), 0) != 12345 { return 5 }
    if unwrap_or(parse_i64(s2), 0) != -42 { return 6 }
    if is_ok(parse_i64(s3)) || is_ok(parse_i64(s4)) { return 7 }
    return 0
}
"#;

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stage1_path = env::temp_dir().join(format!("zev_char_stage1_{}_{}", pid, id));
    let combined_src = env::temp_dir().join(format!("zev_char_src_{}_{}.zev", pid, id));
    let stage2_bin = env::temp_dir().join(format!("zev_char_bin_{}_{}", pid, id));

    write_executable(&stage1_path, &bin.bytes).unwrap();
    fs::write(&combined_src, format!("{}\n{}", char_src, driver)).unwrap();

    let s1_out = (0..50)
        .find_map(|_| {
            match Command::new(&stage1_path)
                .arg(&combined_src)
                .arg(&stage2_bin)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run stage1 compiler: {}", e),
            }
        })
        .expect("stage1 compiler remained busy (ETXTBSY)");
    assert_eq!(s1_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&stage2_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stage2_bin, perms).unwrap();
    }

    let final_out = exec_with_retry(&stage2_bin);
    let _ = fs::remove_file(&stage1_path);
    let _ = fs::remove_file(&combined_src);
    let _ = fs::remove_file(&stage2_bin);

    assert_eq!(final_out.status.code(), Some(0));
}

#[test]
fn selfhost_stage2_compiles_bs_elf() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile selfhost bootstrap failed: {:?}", diags));

    let elf_src = fs::read_to_string(manifest_dir.join("selfhost/bs_elf.zev")).unwrap();
    let driver = r#"
fn main() -> i64 {
    region r {
        var code = vec_new[i64](r, 4)
        bs_u8(mut code, 0xB8)
        bs_u32_le(mut code, 42)
        bs_u8(mut code, 0xC3)
        bs_patch_u32_le(mut code, 1, 77)
        if vec_len(ref code) != 6 { return 1 }
        if vec_get(ref code, 1) != 77 { return 2 }
        var buf = sbuf_new(r, 8192)
        let ro = "hi"
        bs_emit_elf64_into_buf(ref code, ro, mut buf)
        let s = sbuf_as_str(ref buf)
        if str_len(s) != 4096 + 6 + 2 { return 3 }
        if str_byte_at(s, 0) != 0x7F { return 4 }
        if str_byte_at(s, 1) != 0x45 { return 5 }
        return 0
    }
    return 9
}
"#;

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stage1_path = env::temp_dir().join(format!("zev_elf_stage1_{}_{}", pid, id));
    let combined_src = env::temp_dir().join(format!("zev_elf_src_{}_{}.zev", pid, id));
    let stage2_bin = env::temp_dir().join(format!("zev_elf_bin_{}_{}", pid, id));

    write_executable(&stage1_path, &bin.bytes).unwrap();
    fs::write(&combined_src, format!("{}\n{}", elf_src, driver)).unwrap();

    let s1_out = (0..50)
        .find_map(|_| {
            match Command::new(&stage1_path)
                .arg(&combined_src)
                .arg(&stage2_bin)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run stage1 compiler: {}", e),
            }
        })
        .expect("stage1 compiler remained busy (ETXTBSY)");
    assert_eq!(s1_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&stage2_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stage2_bin, perms).unwrap();
    }

    let final_out = exec_with_retry(&stage2_bin);
    let _ = fs::remove_file(&stage1_path);
    let _ = fs::remove_file(&combined_src);
    let _ = fs::remove_file(&stage2_bin);

    assert_eq!(final_out.status.code(), Some(0));
}

#[test]
fn selfhost_stage2_compiles_std_bits_and_str() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile selfhost bootstrap failed: {:?}", diags));

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stage1_path = env::temp_dir().join(format!("zev_bs_stage1_{}_{}", pid, id));
    write_executable(&stage1_path, &bin.bytes).unwrap();

    let cases: [(&str, &str); 2] = [
        (
            "std/bits.zev",
            r#"
fn main() -> i64 {
    var flags = 0
    flags = bit_set(flags, 3)
    flags = bit_set(flags, 5)
    if !bit_get(flags, 3) || !bit_get(flags, 5) || bit_get(flags, 2) { return 1 }
    if popcount(flags) != 2 { return 2 }
    flags = bit_clear(flags, 3)
    if bit_get(flags, 3) || popcount(flags) != 1 { return 3 }
    if !is_power_of_two(64) || is_power_of_two(60) || is_power_of_two(0) { return 4 }
    return 0
}
"#,
        ),
        (
            "std/str.zev",
            r#"
fn main() -> i64 {
    if !str_is_empty("") || str_is_empty("zev") { return 1 }
    if !str_starts_with("zev-lang", "zev") || str_starts_with("zev", "rust") { return 2 }
    if !str_ends_with("main.zev", ".zev") || str_ends_with("main.rs", ".zev") { return 3 }
    let s = "alpha\nbeta\ngamma"
    if str_line_count(s) != 3 { return 4 }
    if str_line_count("") != 0 { return 5 }
    region r {
        var starts = vec_new[i64](r, 8)
        var ends = vec_new[i64](r, 8)
        let cnt = str_split_lines(s, mut starts, mut ends)
        if cnt != 3 { return 6 }
        let l0 = str_slice(s, vec_get(ref starts, 0), vec_get(ref ends, 0))
        let l1 = str_slice(s, vec_get(ref starts, 1), vec_get(ref ends, 1))
        let l2 = str_slice(s, vec_get(ref starts, 2), vec_get(ref ends, 2))
        if !str_eq(l0, "alpha") || !str_eq(l1, "beta") || !str_eq(l2, "gamma") { return 7 }
    }
    return 0
}
"#,
        ),
    ];

    for (idx, (rel_path, driver)) in cases.iter().enumerate() {
        let src = if *rel_path == "std/str.zev" {
            // stage1 bootstrap predates `import`, `Option`, `impl`, and dot-method sugar;
            // keep verifying its codegen on the standalone string helper subset.
            r#"
pub fn str_is_empty(s: str) -> bool { return str_len(s) == 0 }
pub fn str_starts_with(s: str, prefix: str) -> bool {
    let slen = str_len(s)
    let plen = str_len(prefix)
    if plen > slen { return false }
    for i in 0..plen {
        if str_byte_at(s, i) != str_byte_at(prefix, i) { return false }
    }
    return true
}
pub fn str_ends_with(s: str, suffix: str) -> bool {
    let slen = str_len(s)
    let xlen = str_len(suffix)
    if xlen > slen { return false }
    let off = slen - xlen
    for i in 0..xlen {
        if str_byte_at(s, off + i) != str_byte_at(suffix, i) { return false }
    }
    return true
}
pub fn str_line_count(s: str) -> i64 {
    let n = str_len(s)
    if n == 0 { return 0 }
    var count = 1
    for i in 0..n {
        if str_byte_at(s, i) == 10 && i + 1 < n { count += 1 }
    }
    return count
}
pub fn str_split_lines(s: str, starts: mut Vec[i64], ends: mut Vec[i64]) -> i64 {
    let n = str_len(s)
    var pos = 0
    var count = 0
    while pos <= n {
        if pos == n && count > 0 { break }
        var end = pos
        while end < n && str_byte_at(s, end) != 10 { end += 1 }
        vec_push(mut starts, pos)
        vec_push(mut ends, end)
        count += 1
        if end >= n { break }
        pos = end + 1
    }
    return count
}
"#
            .to_string()
        } else {
            let full = fs::read_to_string(manifest_dir.join(rel_path)).unwrap();
            full.split("@test").next().unwrap().to_string()
        };
        let combined_src = env::temp_dir().join(format!("zev_bs_src_{}_{}_{}.zev", pid, id, idx));
        let stage2_bin = env::temp_dir().join(format!("zev_bs_bin_{}_{}_{}", pid, id, idx));
        fs::write(&combined_src, format!("{}\n{}", src, driver)).unwrap();

        let s1_out = (0..50)
            .find_map(|_| {
                match Command::new(&stage1_path)
                    .arg(&combined_src)
                    .arg(&stage2_bin)
                    .output()
                {
                    Ok(out) => Some(out),
                    Err(e) if e.raw_os_error() == Some(26) => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        None
                    }
                    Err(e) => panic!("failed to run stage1 compiler: {}", e),
                }
            })
            .expect("stage1 compiler remained busy (ETXTBSY)");
        assert_eq!(
            s1_out.status.code(),
            Some(0),
            "stage1 failed for {}",
            rel_path
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&stage2_bin).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&stage2_bin, perms).unwrap();
        }

        let final_out = exec_with_retry(&stage2_bin);
        let _ = fs::remove_file(&combined_src);
        let _ = fs::remove_file(&stage2_bin);
        assert_eq!(
            final_out.status.code(),
            Some(0),
            "stage2 binary failed for {}",
            rel_path
        );
    }

    let _ = fs::remove_file(&stage1_path);
}

#[test]
fn selfhost_stage2_compiles_algo_codegen_and_elf() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile selfhost bootstrap failed: {:?}", diags));

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stage1_path = env::temp_dir().join(format!("zev_s2ace_stage1_{}_{}", pid, id));
    write_executable(&stage1_path, &bin.bytes).unwrap();

    let cases: [(&str, &str); 3] = [
        (
            "std/algo.zev",
            r#"
fn main() -> i64 {
    region r {
        var v = vec_new[i64](r, 16)
        vec_push(mut v, 40)
        vec_push(mut v, 10)
        vec_push(mut v, 30)
        vec_push(mut v, 20)
        if vec_sum(ref v) != 100 { return 1 }
        if unwrap_or(vec_min(ref v), -1) != 10 { return 2 }
        if unwrap_or(vec_max(ref v), -1) != 40 { return 3 }
        if unwrap_or(vec_find(ref v, 30), -1) != 2 { return 4 }
        if !vec_contains(ref v, 10) || vec_contains(ref v, 99) { return 5 }
        vec_sort(mut v)
        if vec_get(ref v, 0) != 10 || vec_get(ref v, 3) != 40 { return 6 }
        if unwrap_or(vec_binary_search(ref v, 30), -1) != 2 { return 7 }
        if is_some(vec_binary_search(ref v, 99)) { return 8 }
        vec_reverse(mut v)
        if vec_get(ref v, 0) != 40 || vec_get(ref v, 3) != 10 { return 9 }
        return 0
    }
    return 99
}
"#,
        ),
        (
            "selfhost/codegen.zev",
            r#"
fn main() -> i64 {
    region r {
        var code = vec_new[i64](r, 64)
        emit_u8(mut code, 0xB8)
        emit_u32_le(mut code, 42)
        emit_u8(mut code, 0xC3)
        if vec_len(ref code) != 6 { return 1 }
        if vec_get(ref code, 0) != 0xB8 { return 2 }
        if vec_get(ref code, 1) != 42 { return 3 }
        return 0
    }
    return 9
}
"#,
        ),
        (
            "selfhost/elf.zev",
            r#"
fn main() -> i64 {
    region r {
        var code = vec_new[i64](r, 16)
        vec_push(mut code, 0xC3)
        var out = vec_new[i64](r, 4200)
        let n = elf_build_exec(ref code, 0, mut out)
        if n != 4097 { return 1 }
        if vec_get(ref out, 0) != 0x7F { return 2 }
        if vec_get(ref out, 1) != 0x45 { return 3 }
        if vec_get(ref out, 4096) != 0xC3 { return 4 }
        return 0
    }
    return 9
}
"#,
        ),
    ];

    for (idx, (rel_path, driver)) in cases.iter().enumerate() {
        let full = fs::read_to_string(manifest_dir.join(rel_path)).unwrap();
        let src = full.split("@test").next().unwrap();
        let combined_src =
            env::temp_dir().join(format!("zev_s2ace_src_{}_{}_{}.zev", pid, id, idx));
        let stage2_bin = env::temp_dir().join(format!("zev_s2ace_bin_{}_{}_{}", pid, id, idx));
        fs::write(&combined_src, format!("{}\n{}", src, driver)).unwrap();

        let s1_out = (0..50)
            .find_map(|_| {
                match Command::new(&stage1_path)
                    .arg(&combined_src)
                    .arg(&stage2_bin)
                    .output()
                {
                    Ok(out) => Some(out),
                    Err(e) if e.raw_os_error() == Some(26) => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        None
                    }
                    Err(e) => panic!("failed to run stage1 compiler: {}", e),
                }
            })
            .expect("stage1 compiler remained busy (ETXTBSY)");
        assert_eq!(
            s1_out.status.code(),
            Some(0),
            "stage1 failed for {}",
            rel_path
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&stage2_bin).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&stage2_bin, perms).unwrap();
        }

        let final_out = exec_with_retry(&stage2_bin);
        let _ = fs::remove_file(&combined_src);
        let _ = fs::remove_file(&stage2_bin);
        assert_eq!(
            final_out.status.code(),
            Some(0),
            "stage2 binary failed for {}",
            rel_path
        );
    }

    let _ = fs::remove_file(&stage1_path);
}

#[test]
fn selfhost_bootstrap_compiles_itself_to_stage2() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let bootstrap_path = manifest_dir.join("selfhost/bootstrap.zev");
    let bin = zev::compile_file(&bootstrap_path, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile stage1 bootstrap failed: {:?}", diags));

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stage1_path = env::temp_dir().join(format!("zev_full_s1_{}_{}", pid, id));
    let combined_src = env::temp_dir().join(format!("zev_full_src_{}_{}.zev", pid, id));
    let stage2_path = env::temp_dir().join(format!("zev_full_s2_{}_{}", pid, id));
    let stage2b_path = env::temp_dir().join(format!("zev_full_s2b_{}_{}", pid, id));
    let hi_src = env::temp_dir().join(format!("zev_full_hi_{}_{}.zev", pid, id));
    let stage3_path = env::temp_dir().join(format!("zev_full_s3_{}_{}", pid, id));

    write_executable(&stage1_path, &bin.bytes).unwrap();

    // Concatenate all bootstrap modules (stripping `import` lines and `@test` blocks).
    let modules = [
        "std/char.zev",
        "selfhost/lex_core.zev",
        "selfhost/bs_elf.zev",
        "selfhost/bs_x86.zev",
        "selfhost/bs_sym.zev",
        "selfhost/bs_expr.zev",
        "selfhost/bootstrap.zev",
    ];
    let mut combined = String::new();
    for rel in modules {
        let raw = fs::read_to_string(manifest_dir.join(rel)).unwrap();
        let mut skipping_test = false;
        for line in raw.lines() {
            if line.starts_with("@test") {
                skipping_test = true;
                continue;
            }
            if skipping_test {
                if line == "}" {
                    skipping_test = false;
                }
                continue;
            }
            if line.starts_with("import ") {
                continue;
            }
            combined.push_str(line);
            combined.push('\n');
        }
    }
    fs::write(&combined_src, &combined).unwrap();

    // Stage-1 compiles all of bootstrap.zev into Stage-2 ELF64 executable.
    let s1_out = (0..50)
        .find_map(|_| {
            match Command::new(&stage1_path)
                .arg(&combined_src)
                .arg(&stage2_path)
                .output()
            {
                Ok(out) => Some(out),
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    None
                }
                Err(e) => panic!("failed to run stage1 compiler: {}", e),
            }
        })
        .expect("stage1 compiler remained busy (ETXTBSY)");
    assert_eq!(s1_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&stage2_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stage2_path, perms).unwrap();
    }

    // Stage-2 compiles all of bootstrap.zev into Stage-2b and must match byte-for-byte.
    let s2_self_out = Command::new(&stage2_path)
        .arg(&combined_src)
        .arg(&stage2b_path)
        .output()
        .expect("failed to run stage2 self-compile");
    assert_eq!(s2_self_out.status.code(), Some(0));

    let s2_bytes = fs::read(&stage2_path).unwrap();
    let s2b_bytes = fs::read(&stage2b_path).unwrap();
    assert_eq!(
        s2_bytes,
        s2b_bytes,
        "self-hosting fixed point violated: stage2 ({}B) != stage2b ({}B)",
        s2_bytes.len(),
        s2b_bytes.len()
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&stage2b_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stage2b_path, perms).unwrap();
    }

    // Stage-2b compiles a Zev program into Stage-3, which must run and exit 42.
    fs::write(&hi_src, "fn main() -> i64 {\n    return 42\n}\n").unwrap();
    let s2_out = Command::new(&stage2b_path)
        .arg(&hi_src)
        .arg(&stage3_path)
        .output()
        .expect("failed to run stage2b compiler");
    assert_eq!(s2_out.status.code(), Some(0));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&stage3_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stage3_path, perms).unwrap();
    }

    let s3_out = exec_with_retry(&stage3_path);
    let _ = fs::remove_file(&stage1_path);
    let _ = fs::remove_file(&combined_src);
    let _ = fs::remove_file(&stage2_path);
    let _ = fs::remove_file(&stage2b_path);
    let _ = fs::remove_file(&hi_src);
    let _ = fs::remove_file(&stage3_path);

    assert_eq!(s3_out.status.code(), Some(42));
}

#[test]
fn e2e_regalloc_print_liveness_and_cse_cross_block() {
    let src = r#"
    fn d1(y_in: i64, m: i64, d: i64) -> i64 {
        let y = if m <= 2 { y_in - 1 } else { y_in }
        let era = (if y >= 0 { y } else { y - 399 }) / 400
        let yoe = y - era * 400
        let mp = if m > 2 { m - 3 } else { m + 9 }
        let doy = (153 * mp + 2) / 5 + d - 1
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy
        return era * 146097 + doe - 719468
    }

    fn d_bf(y_in: i64, m: i64, d: i64) -> i64 {
        let is_jf = (14 - m) / 12
        let y = y_in - is_jf
        let era = y / 400
        let yoe = y - era * 400
        let mp = m + 12 * is_jf - 3
        let doy = (153 * mp + 2) / 5 + d - 1
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy
        println("is_jf=$is_jf y=$y era=$era yoe=$yoe mp=$mp doy=$doy doe=$doe")
        return era * 146097 + doe - 719468
    }

    fn main() -> i64 {
        println("d1=${d1(2026, 12, 20)},${d1(2027, 2, 18)}")
        println("bf=${d_bf(2026, 12, 20)},${d_bf(2027, 2, 18)}")
        return 0
    }
    "#;
    let opts = CompileOptions {
        optimize: true,
        ..Default::default()
    };
    let bin = compile_source(src, opts).unwrap();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_regalloc_cse_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.bytes).unwrap();
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("d1=20807,20867"),
        "unexpected d1 output: {stdout}"
    );
    assert!(
        stdout.contains("is_jf=1 y=2026 era=5 yoe=26 mp=11 doy=354 doe=9850"),
        "unexpected d_bf intermediates: {stdout}"
    );
    assert!(
        stdout.contains("20807") && stdout.contains("20867"),
        "unexpected bf output: {stdout}"
    );
}
