# Benchmarks

12-program suite adapted from [`mirkobrombin/foundation-benchmarks`](https://github.com/mirkobrombin/foundation-benchmarks) (`published/2026-12-29-pace`), comparing **Zev**, **Foundation**, [**Blood**](https://blood-lang.org/), **Zig**, **C**, and **Rust** with identical algorithms and **72/72 SHA-256-verified outputs** ([`expected.json`](expected.json)).

## Runtime Results (Same Machine, `2027-01-02`)

- **CPU:** `AMD Ryzen 7 7730U with Radeon Graphics` (pinned core `15`)
- **Method:** 1 warmup + 3 measured rounds per case across all 6 compilers (`zev` at `3ffe895`), whole-process wall time (`time.perf_counter_ns`), **72/72 SHA-256 outputs verified identical**.
- **Fairness:** All 6 `trees` implementations use the same flat SoA index-pool algorithm (`lefts`/`rights` arrays), and `zig/lists.zig` reuses an `ArenaAllocator`.

| Case | Zev `0.2.0-dev` | Foundation `1.7.11` | Blood `0.0.30` | Zig `0.17.1` | C (`gcc 15.2`) | Rust `1.101` |
|---|---:|---:|---:|---:|---:|---:|
| `lists` | 633.2 ms | 460.4 ms | 448.5 ms | 496.1 ms | **358.7 ms** | 500.8 ms |
| `floyd` | 306.2 ms | 163.3 ms | 178.5 ms | **131.8 ms** | 222.2 ms | 141.3 ms |
| `trees` | 236.6 ms | 306.0 ms | 271.1 ms | 421.1 ms | **193.8 ms** | 226.7 ms |
| `mandelbrot` | 306.7 ms | **133.1 ms** | 231.7 ms | 227.9 ms | 228.2 ms | 231.4 ms |
| `vecsum` | **55.1 ms** | 60.8 ms | 140.9 ms | 131.3 ms | 63.7 ms | 63.8 ms |
| `sha256` | 273.5 ms | 144.8 ms | 168.4 ms | **109.1 ms** | 120.8 ms | 126.4 ms |
| `collatz` | 134.9 ms | 111.8 ms | 140.3 ms | 99.2 ms | 116.7 ms | **97.3 ms** |
| `sieve` | 531.0 ms | 352.1 ms | 360.5 ms | 343.0 ms | **339.4 ms** | 357.4 ms |
| `quicksort` | 178.1 ms | 143.8 ms | 147.9 ms | **132.9 ms** | 141.0 ms | 140.2 ms |
| `lru cache` | 232.0 ms | 137.8 ms | 68.9 ms | **64.2 ms** | 66.7 ms | 68.1 ms |
| `n-queens` | 32.7 ms | **21.1 ms** | 33.9 ms | 26.3 ms | 26.1 ms | 27.5 ms |
| `loop` | 56.7 ms | **1.6 ms** | 11.8 ms | 3.2 ms | 56.7 ms | 12.0 ms |
| **Total** | **2,976.7 ms** | 2,036.5 ms | 2,202.4 ms | 2,186.2 ms | **1,934.1 ms** | 1,992.9 ms |

## Binary Size & Compile Time (Median Across 12 Programs)

| Language | Median Binary Size | Median Build Time | Backend |
|---|---:|---:|---|
| **Zev `0.2.0-dev`** | **1.7 KB** | **3.5 ms** | Direct x86-64 ELF64 (zero deps) |
| **Foundation `1.7.11`** | 136.5 KB | 17.0 ms | Forge native backend |
| **Blood `0.0.30`** | 125.8 KB | 596.5 ms | LLVM (`--release`) |
| **C (`gcc 15.2`)** | 15.7 KB | 54.0 ms | GCC `-O3` |
| **Zig `0.17.1`** | 3,927.3 KB | 12,055.9 ms | LLVM (`ReleaseFast`) |
| **Rust `1.101`** | 4,500.6 KB | 86.2 ms | LLVM (`-C opt-level=3`) |

> Raw measurements are stored in [`results.json`](results.json).
>
> **Takeaway:** Zev's direct backend already produces the smallest standalone binaries (`1.7 KB` median) and fastest builds (`3.5 ms` median) with zero external dependencies, and currently hits #1 on `vecsum` (`55.1 ms`) via AVX2 `vpaddq ymm`. On total runtime (`2,976.7 ms`), Zev is roughly `1.5×` behind `gcc -O3` (`1,934.1 ms`) and `rustc` (`1,992.9 ms`), with the largest remaining gaps on `lru cache`, `sha256`, `mandelbrot`, `floyd`, and `sieve` (tracked in `ROADMAP.md`).

## Layout

- `zev/` — Zev ports (`zev build --release`)
- `foundation/` — Foundation ports (`foundationc build --backend forge`)
- `blood/` — Blood ports (`blood build --release`)
- `zig/` — Zig ports (`zig build-exe -O ReleaseFast`)
- `c/` — C ports (`gcc -O3`)
- `rust/` — Rust ports (`rustc --edition 2021 -C opt-level=3`)
- `expected.json` — expected SHA-256 stdout hash for each case
- `results.json` — latest same-machine results
- `run.py` — single-core pinned runner (verifies output hashes)

## Usage

```bash
python3 benchmarks/run.py --rounds 3 -o benchmarks/results.json
```
