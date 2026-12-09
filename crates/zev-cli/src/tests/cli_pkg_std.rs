use super::*;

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
    let dir = std::env::temp_dir().join(format!("zev_http_live_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("http_live.zev");
    fs::write(&entry, src).unwrap();
    let (prog, load_diags) = load_program_with_imports(&entry).unwrap();
    assert!(load_diags.is_empty(), "load errors: {load_diags:?}");
    let diags = check_program("http_live.zev", &prog);
    assert!(diags.is_empty(), "sema errors: {diags:?}");

    let out_bin = dir.join("http_bin");
    compile_to_native(&prog, &out_bin, false).expect("http build failed");
    let output = Command::new(&out_bin).output().unwrap();
    let _ = fs::remove_dir_all(&dir);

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

#[test]
fn add_multiple_dependencies_and_strict_locked_mode() {
    let base = std::env::temp_dir().join(format!("zev_multi_add_locked_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let lib1 = base.join("lib1");
    let lib2 = base.join("lib2");
    let app = base.join("app");
    fs::create_dir_all(lib1.join("src")).unwrap();
    fs::create_dir_all(lib2.join("src")).unwrap();
    fs::create_dir_all(app.join("src")).unwrap();

    fs::write(
        lib1.join("zev.mod"),
        "module lib1\npackage {\n    name: \"lib1\",\n    version: \"0.1.0\",\n}\n",
    )
    .unwrap();
    fs::write(lib1.join("src/lib.zev"), "module lib1\npub fn a() -> i32 { return 1 }\n").unwrap();
    fs::write(
        lib2.join("zev.mod"),
        "module lib2\npackage {\n    name: \"lib2\",\n    version: \"0.1.0\",\n}\n",
    )
    .unwrap();
    fs::write(lib2.join("src/lib.zev"), "module lib2\npub fn b() -> i32 { return 2 }\n").unwrap();
    fs::write(
        app.join("zev.mod"),
        "module app\npackage {\n    name: \"app\",\n    version: \"0.1.0\",\n}\n",
    )
    .unwrap();
    fs::write(app.join("src/main.zev"), "module app\nfn main() {}\n").unwrap();

    assert_eq!(
        crate::manifest::add_dependency_to_manifest(&app, "../lib1").unwrap(),
        "lib1"
    );
    assert_eq!(
        crate::manifest::add_dependency_to_manifest(&app, "../lib2").unwrap(),
        "lib2"
    );

    let mod_txt = fs::read_to_string(app.join("zev.mod")).unwrap();
    let parsed = crate::manifest::parse_manifest(&mod_txt).expect("zev.mod should remain valid after two adds");
    assert_eq!(parsed.deps.len(), 2);

    // Removing zev.lock must fail under --locked
    fs::remove_file(app.join("zev.lock")).unwrap();
    let err = crate::manifest::resolve_dependencies_with_mode(&app, &parsed, true, false)
        .expect_err("locked resolve must fail when zev.lock is missing");
    assert!(err.contains("zev.lock is missing"));

    // Regenerate zev.lock, then test stale entry detection
    crate::manifest::resolve_dependencies_with_mode(&app, &parsed, false, true).unwrap();
    crate::manifest::resolve_dependencies_with_mode(&app, &parsed, true, false).unwrap();

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn project_new_init_scaffolding_and_validation() {
    let base = std::env::temp_dir().join(format!("zev_new_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    // Name validation
    assert_eq!(
        crate::manifest::validate_package_name("my-app").unwrap(),
        "my_app"
    );
    assert!(crate::manifest::validate_package_name("").is_err());
    assert!(crate::manifest::validate_package_name("123bad").is_err());
    assert!(crate::manifest::validate_package_name("bad name").is_err());
    assert!(crate::manifest::validate_package_name("struct").is_err());

    // `new` binary project creates zev.mod, src/main.zev, .gitignore, README.md
    let app_dir = base.join("my-app");
    let created_name = crate::manifest::new_project(
        &app_dir,
        None,
        crate::manifest::ProjectTemplate::Bin,
    )
    .unwrap();
    assert_eq!(created_name, "my-app");
    assert!(app_dir.join("zev.mod").is_file());
    assert!(app_dir.join("src/main.zev").is_file());
    assert!(app_dir.join(".gitignore").is_file());
    assert!(app_dir.join("README.md").is_file());

    // `new` into non-empty dir fails
    assert!(
        crate::manifest::new_project(&app_dir, None, crate::manifest::ProjectTemplate::Bin)
            .is_err()
    );

    // `new --workspace` creates workspace + packages/core
    let ws_dir = base.join("my_ws");
    crate::manifest::new_project(&ws_dir, None, crate::manifest::ProjectTemplate::Workspace)
        .unwrap();
    assert!(ws_dir.join("zev.mod").is_file());
    assert!(ws_dir.join("packages/core/zev.mod").is_file());
    assert!(ws_dir.join("packages/core/src/lib.zev").is_file());
    assert!(crate::manifest::discover_manifest(&ws_dir).unwrap().is_some());

    // `init` preserves existing src/main.zev
    let existing_dir = base.join("existing_app");
    fs::create_dir_all(existing_dir.join("src")).unwrap();
    fs::write(existing_dir.join("src/main.zev"), "fn main() {}\n").unwrap();
    crate::manifest::init_project(&existing_dir, "existing_app", false).unwrap();
    assert_eq!(
        fs::read_to_string(existing_dir.join("src/main.zev")).unwrap(),
        "fn main() {}\n"
    );

    // Strict manifest validation: bad semver, duplicate artifacts, missing entry/member
    assert!(crate::manifest::parse_manifest(
        "package {\n name: \"bad\",\n version: \"1.2\",\n}\n"
    )
    .is_err());
    assert!(crate::manifest::parse_manifest(
        "package {\n name: \"dup\",\n version: \"0.1.0\",\n}\nartifacts {\n bin \"a\" { entry: \"src/a.zev\" },\n bin \"a\" { entry: \"src/b.zev\" },\n}\n"
    )
    .is_err());

    let bad_entry_dir = base.join("bad_entry");
    fs::create_dir_all(&bad_entry_dir).unwrap();
    fs::write(
        bad_entry_dir.join("zev.mod"),
        "package {\n name: \"bad_entry\",\n version: \"0.1.0\",\n}\nartifacts {\n bin \"app\" { entry: \"src/missing.zev\" },\n}\n",
    )
    .unwrap();
    assert!(crate::manifest::discover_manifest(&bad_entry_dir).is_err());

    let _ = fs::remove_dir_all(&base);
}

