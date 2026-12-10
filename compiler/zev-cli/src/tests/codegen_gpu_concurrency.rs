use super::*;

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
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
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
    assert_eq!(super::norm_stdout(&output.stdout), "104\n41");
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
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        super::norm_stdout(&out.stdout),
        "7\n13\n19\n25"
    );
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
    if !zev_codegen::gpu_vk::glslang_available() {
        return;
    }
    assert!(zev_codegen::gpu_vk::compile_gpu_kernel_to_spirv(k).is_some());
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
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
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
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(super::norm_stdout(&out.stdout), "0\n1024\n2046");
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
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "13");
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
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "SCOPE_ERR_OK");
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
            h_in[2] = 0
            h_in[3] = 0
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
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "12");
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
    let opts = zev_codegen::BuildOptions {
        release: true,
        ..Default::default()
    };
    zev_codegen::compile_with_options(&prog, &bin, &opts).expect("release build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "30");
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
    let opts = zev_codegen::BuildOptions {
        target: Some("wasm32-unknown-unknown".to_string()),
        ..Default::default()
    };
    zev_codegen::compile_with_options(&prog, &out_wasm, &opts).expect("wasm32 build failed");
    let bytes = fs::read(&out_wasm).unwrap();
    let _ = fs::remove_file(&out_wasm);
    assert!(bytes.starts_with(b"\0asm"), "expected valid WASM magic header");
}

#[test]
fn task_scope_early_return_joins_cleanly() {
    let src = r#"
    use std.io
    use std.sync.Channel
    use std.task

    fn run_early() -> i32 {
        let ch = Channel<i32>.new(4)
        task.scope(|s| {
            s.spawn(|| {
                let _ = ch.try_send(42)
            })
            return 99
        })
        return 0
    }

    fn main() {
        io.println(run_early())
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_scope_ret_{}", std::process::id()));
    compile_to_native(&prog, &bin, false).expect("task.scope early return build failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(
        out.status.success(),
        "binary failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "99");
}

#[test]
fn debug_dwarf_compiles_err_main() {
    let src = r#"
    use std.io

    enum AppErr {
        Failed,
    }

    fn might_fail(ok_flag: bool) -> i32 ! AppErr {
        if not ok_flag {
            return err(AppErr.Failed)
        }
        return ok(42)
    }

    fn main() -> () ! AppErr {
        let v = might_fail(true)?
        io.println(v)
    }
    "#;
    let prog = parse_ok(src);
    let bin = std::env::temp_dir().join(format!("zev_dbg_errmain_{}", std::process::id()));
    let opts = BuildOptions {
        debug: true,
        ..Default::default()
    };
    compile_with_options(&prog, &bin, &opts).expect("-g DWARF build on main() ! E failed");
    let out = Command::new(&bin).output().unwrap();
    let _ = fs::remove_file(&bin);
    assert!(
        out.status.success(),
        "binary failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
}

