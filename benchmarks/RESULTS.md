# Zev vs Rust, Zig, C, C++ Benchmark Results

- **System**: AMD Ryzen 7 7730U with Radeon Graphics, 15 GiB RAM, Linux x86_64
- **Git Rev**: `9fc7991`
- **Protocol**: 1 warmup(s), 3 timed run(s) per binary
- **Compilers & Flags**: Zev (`zev 0.1.0`, `zev build --release`), Rust (`rustc 1.100.1 (20ddd0171 2026-11-25)`, `rustc -C opt-level=3`), Zig (`0.17.1`, `zig build-exe -OReleaseFast -lc`), C (clang) (`Ubuntu clang version 21.1.8 (6ubuntu1)`, `clang -O3`), C++ (clang++) (`Ubuntu clang version 21.1.8 (6ubuntu1)`, `clang++ -O3`)

## Integer Loop Math (200M LCG iterations)

Verified output: `7001375437163419342`

| Language | Compile (ms) | Min (ms) | Median (ms) | Stddev (ms) | Peak RSS (KB) | Binary (KB) | LOC |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **Zev** | 28.2 | 400.99 | 403.61 | 1.78 | 18120 | 15.6 | 15 |
| **Rust** | 130.5 | 398.85 | 399.52 | 0.51 | 18248 | 4387.2 | 14 |
| **Zig** | 15935.5 | 183.88 | 183.95 | 2.44 | 18248 | 3667.0 | 14 |
| **C (clang)** | 64.1 | 195.71 | 196.67 | 0.92 | 18248 | 15.6 | 12 |
| **C++ (clang++)** | 453.5 | 194.64 | 197.34 | 2.23 | 18248 | 15.9 | 12 |

## Recursive Function Calls (`fib(42)`)

Verified output: `267914296`

| Language | Compile (ms) | Min (ms) | Median (ms) | Stddev (ms) | Peak RSS (KB) | Binary (KB) | LOC |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **Zev** | 15.9 | 549.03 | 549.27 | 1.97 | 18248 | 15.6 | 10 |
| **Rust** | 83.1 | 651.29 | 656.97 | 4.18 | 18248 | 4387.8 | 9 |
| **Zig** | 12864.3 | 626.44 | 631.97 | 13.09 | 18248 | 3666.5 | 8 |
| **C (clang)** | 80.0 | 668.29 | 670.22 | 4.85 | 18248 | 15.7 | 10 |
| **C++ (clang++)** | 397.8 | 666.39 | 671.39 | 8.27 | 18248 | 15.9 | 10 |

## Dynamic Array / Memory (`Vec<i64>` 5M push + sum)

Verified output: `37499997500000`

| Language | Compile (ms) | Min (ms) | Median (ms) | Stddev (ms) | Peak RSS (KB) | Binary (KB) | LOC |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **Zev** | 15.7 | 34.36 | 34.63 | 0.85 | 41000 | 15.9 | 22 |
| **Rust** | 99.4 | 33.83 | 35.41 | 1.14 | 41360 | 4388.8 | 16 |
| **Zig** | 13157.8 | 27.38 | 28.34 | 0.69 | 40968 | 3683.9 | 18 |
| **C (clang)** | 74.2 | 26.98 | 27.46 | 0.36 | 40720 | 15.8 | 21 |
| **C++ (clang++)** | 438.9 | 65.61 | 67.12 | 0.90 | 69264 | 16.4 | 15 |

## String Building (500K appends + byte checksum)

Verified output: `4500000, 418500000`

| Language | Compile (ms) | Min (ms) | Median (ms) | Stddev (ms) | Peak RSS (KB) | Binary (KB) | LOC |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **Zev** | 12.1 | 7.56 | 7.66 | 0.20 | 18248 | 16.1 | 14 |
| **Rust** | 87.7 | 4.46 | 5.39 | 0.69 | 18248 | 4388.1 | 8 |
| **Zig** | 14194.2 | 3.62 | 4.19 | 0.38 | 18248 | 3684.5 | 15 |
| **C (clang)** | 73.3 | 4.34 | 4.70 | 0.42 | 18248 | 15.8 | 26 |
| **C++ (clang++)** | 403.8 | 11.72 | 11.80 | 0.78 | 18248 | 16.4 | 15 |

## File I/O (30x 1MB write + read roundtrip)

Verified output: `31457280`

| Language | Compile (ms) | Min (ms) | Median (ms) | Stddev (ms) | Peak RSS (KB) | Binary (KB) | LOC |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **Zev** | 18.9 | 21.56 | 22.42 | 1.31 | 18248 | 16.5 | 29 |
| **Rust** | 148.7 | 21.67 | 22.56 | 0.60 | 18248 | 4398.1 | 16 |
| **Zig** | 14035.6 | 22.00 | 22.33 | 0.24 | 18248 | 3687.9 | 35 |
| **C (clang)** | 74.8 | 20.72 | 21.59 | 1.73 | 18248 | 16.1 | 33 |
| **C++ (clang++)** | 447.9 | 67.78 | 72.68 | 2.93 | 18248 | 22.0 | 30 |

## Prime Sieve (Sieve of Eratosthenes up to 10M)

Verified output: `664579`

| Language | Compile (ms) | Min (ms) | Median (ms) | Stddev (ms) | Peak RSS (KB) | Binary (KB) | LOC |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **Zev** | 6.6 | 29.21 | 33.01 | 4.09 | 18248 | 15.8 | 25 |
| **Rust** | 91.8 | 24.62 | 24.62 | 4.12 | 18248 | 4387.5 | 20 |
| **Zig** | 13667.5 | 21.67 | 25.29 | 2.09 | 18248 | 3680.8 | 26 |
| **C (clang)** | 80.4 | 20.36 | 20.56 | 0.15 | 18248 | 15.8 | 26 |
| **C++ (clang++)** | 438.9 | 22.90 | 23.79 | 1.61 | 18248 | 16.0 | 23 |

