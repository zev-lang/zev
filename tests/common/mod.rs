#![allow(dead_code)]

use std::env;
use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use zev::elf::write_executable;
use zev::{CompileOptions, compile_source};

pub static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub fn exec_with_retry(path: &std::path::Path) -> std::process::Output {
    for _ in 0..50 {
        match Command::new(path).output() {
            Ok(out) => return out,
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(e) => panic!("failed to execute elf64: {}", e),
        }
    }
    panic!("executable remained busy (ETXTBSY)");
}

pub fn run_zev(source: &str) -> i32 {
    let bin = compile_source(source, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile failed: {:?}", diags));
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_e2e_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).expect("failed to write executable");
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    out.status.code().expect("process terminated by signal")
}

pub fn run_zev_output(source: &str) -> (i32, String) {
    let bin = compile_source(source, CompileOptions::default())
        .unwrap_or_else(|diags| panic!("compile failed: {:?}", diags));
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("zev_e2e_out_{}_{}", std::process::id(), id));
    write_executable(&path, &bin.elf_bytes).expect("failed to write executable");
    let out = exec_with_retry(&path);
    let _ = fs::remove_file(&path);
    (
        out.status.code().expect("process terminated by signal"),
        String::from_utf8(out.stdout).expect("stdout not utf8"),
    )
}
