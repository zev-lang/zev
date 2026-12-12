#!/usr/bin/env python3
"""Cross-language benchmark runner for Zev vs Rust, Zig, C, and C++."""

import argparse
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import time

DIR = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(DIR)
OUT = os.path.join(DIR, "out")
EXE_EXT = ".exe" if os.name == "nt" else ""
ZEV = os.path.join(ROOT, "target", "release", f"zev{EXE_EXT}")

SUITES = [
    ("01_loop_math", "Integer Loop Math (200M LCG iterations)"),
    ("02_recursion_fib", "Recursive Function Calls (`fib(42)`)"),
    ("03_vec_memory", "Dynamic Array / Memory (`Vec<i64>` 5M push + sum)"),
    ("04_string_build", "String Building (500K appends + byte checksum)"),
    ("05_file_io", "File I/O (30x 1MB write + read roundtrip)"),
    ("06_prime_sieve", "Prime Sieve (Sieve of Eratosthenes up to 10M)"),
]

LANGS = [
    ("Zev", "zev", "bench.zev", lambda src, binp: [ZEV, "build", "--release", src, "-o", binp]),
    ("Rust", "rustc", "bench.rs", lambda src, binp: ["rustc", "-C", "opt-level=3", src, "-o", binp]),
    ("Zig", "zig", "bench.zig", lambda src, binp: ["zig", "build-exe", "-OReleaseFast", "-lc", src, f"-femit-bin={binp}"]),
    ("C (clang)", "clang", "bench.c", lambda src, binp: ["clang", "-O3", src, "-o", binp]),
    ("C++ (clang++)", "clang++", "bench.cpp", lambda src, binp: ["clang++", "-O3", src, "-o", binp]),
]


def get_system_info():
    cpu = platform.processor() or "Unknown CPU"
    try:
        if os.path.exists("/proc/cpuinfo"):
            with open("/proc/cpuinfo", "r", encoding="utf-8") as f:
                for line in f:
                    if "model name" in line:
                        cpu = line.split(":", 1)[1].strip()
                        break
        elif platform.system() == "Darwin":
            p = subprocess.run(["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True, text=True)
            if p.returncode == 0 and p.stdout.strip():
                cpu = p.stdout.strip()
    except OSError:
        pass

    ram_str = "Unknown RAM"
    try:
        if os.path.exists("/proc/meminfo"):
            with open("/proc/meminfo", "r", encoding="utf-8") as f:
                for line in f:
                    if "MemTotal" in line:
                        ram_kb = int(line.split()[1])
                        ram_str = f"{round(ram_kb / (1024 * 1024))} GiB RAM"
                        break
    except OSError:
        pass

    return f"{cpu}, {ram_str}, {platform.system()} {platform.machine()}"


def get_git_rev():
    try:
        p = subprocess.run(["git", "-C", ROOT, "rev-parse", "--short", "HEAD"], capture_output=True, text=True, timeout=5)
        if p.returncode == 0 and p.stdout.strip():
            return p.stdout.strip()
    except (OSError, subprocess.SubprocessError):
        pass
    return "unknown"


def count_loc(path):
    count = 0
    with open(path, "r", encoding="utf-8") as f:
        for line in f:
            s = line.strip()
            if s and not s.startswith("//"):
                count += 1
    return count


def get_tool_version(cmd):
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=5)
        out = (p.stdout or p.stderr or "").strip()
        return out.splitlines()[0] if out else "unknown"
    except (OSError, subprocess.SubprocessError):
        return "unknown"


def run_once(binp, cwd):
    t0 = time.perf_counter()
    if hasattr(os, "wait4"):
        p = subprocess.Popen([binp], cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        _, status, rusage = os.wait4(p.pid, 0)
        t1 = time.perf_counter()
        stdout = p.stdout.read() if p.stdout else ""
        stderr = p.stderr.read() if p.stderr else ""
        rc = os.waitstatus_to_exitcode(status)
        if rc != 0:
            raise subprocess.CalledProcessError(rc, [binp], output=stdout, stderr=stderr)
        rss_kb = rusage.ru_maxrss
        if platform.system() == "Darwin":
            rss_kb = rss_kb / 1024.0
        return (t1 - t0) * 1000.0, float(rss_kb), stdout.strip() or stderr.strip()
    proc = subprocess.run([binp], cwd=cwd, check=True, capture_output=True, text=True)
    t1 = time.perf_counter()
    return (t1 - t0) * 1000.0, 0.0, proc.stdout.strip() or proc.stderr.strip()


def tool_available(tool_key):
    if tool_key == "zev":
        return os.path.isfile(ZEV)
    return shutil.which(tool_key) is not None


def main():
    parser = argparse.ArgumentParser(description="Run Zev cross-language benchmarks.")
    parser.add_argument("--suite", help="Comma-separated suite filter (e.g. 01_loop_math,03_vec_memory)")
    parser.add_argument("--lang", help="Comma-separated language filter (e.g. zev,rust,c)")
    parser.add_argument("--warmups", type=int, default=2, help="Warmup runs per binary (default: 2)")
    parser.add_argument("--runs", type=int, default=5, help="Timed runs per binary (default: 5)")
    parser.add_argument("--json", dest="json_out", help="Write JSON results to path")
    parser.add_argument("--no-build", action="store_true", help="Skip building release zev binary")
    parser.add_argument("--no-write", action="store_true", help="Do not overwrite benchmarks/RESULTS.md")
    args = parser.parse_args()

    os.makedirs(OUT, exist_ok=True)
    if not args.no_build:
        subprocess.run(
            ["cargo", "build", "--release", "--manifest-path", os.path.join(ROOT, "Cargo.toml"), "-p", "zev-cli"],
            check=True,
        )

    suite_filters = [s.strip().lower() for s in args.suite.split(",")] if args.suite else None
    lang_filters = [l.strip().lower() for l in args.lang.split(",")] if args.lang else None

    active_suites = [
        (d, t) for d, t in SUITES
        if not suite_filters or any(f in d.lower() for f in suite_filters)
    ]
    active_langs = []
    for name, tool_key, fname, cmd_fn in LANGS:
        if lang_filters and not any(f in name.lower() or f == tool_key for f in lang_filters):
            continue
        if not tool_available(tool_key):
            print(f"Skipping {name}: `{tool_key}` not found", file=sys.stderr)
            continue
        active_langs.append((name, tool_key, fname, cmd_fn))

    if not active_suites or not active_langs:
        print("No matching suites or languages to run.", file=sys.stderr)
        sys.exit(2)

    sys_info = get_system_info()
    git_rev = get_git_rev()
    versions = {
        name: get_tool_version([ZEV if tool_key == "zev" else tool_key, "version" if tool_key == "zig" else "--version"])
        for name, tool_key, _, _ in active_langs
    }
    flags = {
        "Zev": "zev build --release",
        "Rust": "rustc -C opt-level=3",
        "Zig": "zig build-exe -OReleaseFast -lc",
        "C (clang)": "clang -O3",
        "C++ (clang++)": "clang++ -O3",
    }

    md_lines = [
        "# Zev vs Rust, Zig, C, C++ Benchmark Results\n\n",
        f"- **System**: {sys_info}\n",
        f"- **Git Rev**: `{git_rev}`\n",
        f"- **Protocol**: {args.warmups} warmup(s), {args.runs} timed run(s) per binary\n",
        "- **Compilers & Flags**: " + ", ".join(f"{k} (`{v}`, `{flags.get(k, '')}`)" for k, v in versions.items()) + "\n\n",
    ]
    json_results = {"system": sys_info, "git_rev": git_rev, "warmups": args.warmups, "runs": args.runs, "versions": versions, "flags": flags, "suites": {}}

    for suite_dir, suite_title in active_suites:
        print(f"=== Running {suite_dir} ===")
        suite_cwd = os.path.join(DIR, suite_dir)
        expected = None
        rows = []
        json_results["suites"][suite_dir] = {"title": suite_title, "results": []}

        for lang_name, _, fname, cmd_fn in active_langs:
            src = os.path.join(suite_cwd, fname)
            binp = os.path.join(OUT, f"{suite_dir}_{fname.replace('.', '_')}{EXE_EXT}")
            t0 = time.perf_counter()
            subprocess.run(cmd_fn(src, binp), check=True, cwd=suite_cwd)
            compile_ms = (time.perf_counter() - t0) * 1000.0

            for _ in range(args.warmups):
                _, _, out_text = run_once(binp, suite_cwd)

            times = []
            max_rss_kb = 0.0
            out_text = ""
            for _ in range(args.runs):
                dt, rss_kb, out_text = run_once(binp, suite_cwd)
                times.append(dt)
                max_rss_kb = max(max_rss_kb, rss_kb)

            if expected is None:
                expected = out_text
            assert out_text == expected, f"{suite_dir} {lang_name} mismatch: {out_text!r} != {expected!r}"

            min_ms = min(times)
            med_ms = statistics.median(times)
            std_ms = statistics.stdev(times) if len(times) > 1 else 0.0
            size_kb = os.path.getsize(binp) / 1024.0
            loc = count_loc(src)
            print(f"  {lang_name:14s} min={min_ms:7.2f}ms  med={med_ms:7.2f}ms  std={std_ms:5.2f}ms  rss={max_rss_kb:7.0f}KB  bin={size_kb:6.1f}KB  loc={loc}")
            rows.append((lang_name, compile_ms, min_ms, med_ms, std_ms, max_rss_kb, size_kb, loc))
            json_results["suites"][suite_dir]["results"].append({
                "language": lang_name,
                "compile_ms": round(compile_ms, 2),
                "min_ms": round(min_ms, 3),
                "median_ms": round(med_ms, 3),
                "stddev_ms": round(std_ms, 3),
                "peak_rss_kb": round(max_rss_kb, 1),
                "binary_kb": round(size_kb, 1),
                "loc": loc,
            })

        md_lines.append(f"## {suite_title}\n\n")
        md_lines.append(f"Verified output: `{expected.replace(chr(10), ', ')}`\n\n")
        md_lines.append("| Language | Compile (ms) | Min (ms) | Median (ms) | Stddev (ms) | Peak RSS (KB) | Binary (KB) | LOC |\n")
        md_lines.append("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |\n")
        for lang_name, c_ms, min_ms, med_ms, std_ms, rss_kb, sz, loc in rows:
            md_lines.append(
                f"| **{lang_name}** | {c_ms:.1f} | {min_ms:.2f} | {med_ms:.2f} | {std_ms:.2f} | {rss_kb:.0f} | {sz:.1f} | {loc} |\n"
            )
        md_lines.append("\n")

    if args.json_out:
        with open(args.json_out, "w", encoding="utf-8") as jf:
            json.dump(json_results, jf, indent=2)
        print(f"Wrote {args.json_out}")

    if not args.no_write:
        results_path = os.path.join(DIR, "RESULTS.md")
        with open(results_path, "w", encoding="utf-8") as f:
            f.writelines(md_lines)
        print(f"Wrote {results_path}")


if __name__ == "__main__":
    main()
