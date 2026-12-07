#!/usr/bin/env python3
import os
import subprocess
import time

DIR = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(DIR)
OUT = os.path.join(DIR, "out")
os.makedirs(OUT, exist_ok=True)
ZEV = os.path.join(ROOT, "target", "release", "zev")

subprocess.run(
    ["cargo", "build", "--release", "--manifest-path", os.path.join(ROOT, "Cargo.toml"), "-p", "zev-cli"],
    check=True,
)

SUITES = [
    ("01_loop_math", "Integer Loop Math (200M LCG iterations)"),
    ("02_recursion_fib", "Recursive Function Calls (`fib(42)`)"),
    ("03_vec_memory", "Dynamic Array / Memory (`Vec<i64>` 5M push + sum)"),
    ("04_string_build", "String Building (500K appends + byte checksum)"),
    ("05_file_io", "File I/O (30x 1MB write + read roundtrip)"),
]

LANGS = [
    ("Zev", "bench.zev", lambda src, binp: [ZEV, "build", "--release", src, "-o", binp]),
    ("Rust", "bench.rs", lambda src, binp: ["rustc", "-C", "opt-level=3", src, "-o", binp]),
    ("Zig", "bench.zig", lambda src, binp: ["zig", "build-exe", "-OReleaseFast", "-lc", src, f"-femit-bin={binp}"]),
    ("C (clang)", "bench.c", lambda src, binp: ["clang", "-O3", src, "-o", binp]),
    ("C++ (clang++)", "bench.cpp", lambda src, binp: ["clang++", "-O3", src, "-o", binp]),
]

md_lines = [
    "# Zev vs Rust, Zig, C, C++ Benchmark Results\n",
    "\n",
    "All benchmarks compiled with release optimizations (`zev build --release`, `rustc -C opt-level=3`, `zig build-exe -OReleaseFast -lc`, `clang -O3`, `clang++ -O3`), best of 3 runs.\n\n",
]

for suite_dir, suite_title in SUITES:
    print(f"=== Running {suite_dir} ===")
    expected = None
    rows = []
    for lang_name, fname, cmd_fn in LANGS:
        src = os.path.join(DIR, suite_dir, fname)
        binp = os.path.join(OUT, f"{suite_dir}_{fname.replace('.', '_')}")
        cmd = cmd_fn(src, binp)

        t0 = time.perf_counter()
        subprocess.run(cmd, check=True, cwd=os.path.join(DIR, suite_dir))
        compile_ms = (time.perf_counter() - t0) * 1000.0

        best_ms = float("inf")
        out_text = ""
        for _ in range(3):
            t1 = time.perf_counter()
            proc = subprocess.run([binp], check=True, capture_output=True, text=True)
            dt = (time.perf_counter() - t1) * 1000.0
            if dt < best_ms:
                best_ms = dt
            out_text = proc.stdout.strip() or proc.stderr.strip()

        if expected is None:
            expected = out_text
        assert out_text == expected, f"{suite_dir} {lang_name} mismatch: {out_text!r} != {expected!r}"
        size_kb = os.path.getsize(binp) / 1024.0
        rows.append((lang_name, compile_ms, best_ms, size_kb))

    md_lines.append(f"## {suite_title}\n\n")
    md_lines.append(f"Verified output: `{expected.replace(chr(10), ', ')}`\n\n")
    md_lines.append("| Language | Compile (ms) | Best Run (ms) | Binary (KB) |\n")
    md_lines.append("| --- | ---: | ---: | ---: |\n")
    for lang_name, c_ms, r_ms, sz in rows:
        md_lines.append(f"| **{lang_name}** | {c_ms:.1f} | {r_ms:.1f} | {sz:.1f} |\n")
    md_lines.append("\n")

results_path = os.path.join(DIR, "RESULTS.md")
with open(results_path, "w") as f:
    f.writelines(md_lines)
print(f"Wrote {results_path}")
