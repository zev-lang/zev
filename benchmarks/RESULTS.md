# Zev vs Rust, Zig, C, C++ Benchmark Results

All benchmarks compiled with release optimizations (`zev build --release`, `rustc -C opt-level=3`, `zig build-exe -OReleaseFast -lc`, `clang -O3`, `clang++ -O3`), best of 3 runs.

## Integer Loop Math (200M LCG iterations)

Verified output: `7001375437163419342`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 98.1 | 208.8 | 15.7 |
| **Rust** | 89.6 | 217.4 | 4387.2 |
| **Zig** | 15277.5 | 193.4 | 3667.0 |
| **C (clang)** | 68.9 | 206.2 | 15.6 |
| **C++ (clang++)** | 435.6 | 205.7 | 15.9 |

## Recursive Function Calls (`fib(42)`)

Verified output: `267914296`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 91.9 | 591.7 | 15.6 |
| **Rust** | 83.2 | 696.7 | 4387.8 |
| **Zig** | 14169.3 | 668.9 | 3666.5 |
| **C (clang)** | 120.7 | 697.6 | 15.7 |
| **C++ (clang++)** | 440.2 | 712.7 | 15.9 |

## Dynamic Array / Memory (`Vec<i64>` 5M push + sum)

Verified output: `37499997500000`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 102.1 | 29.7 | 16.2 |
| **Rust** | 102.8 | 28.4 | 4388.8 |
| **Zig** | 14114.3 | 28.8 | 3683.9 |
| **C (clang)** | 74.3 | 28.2 | 15.8 |
| **C++ (clang++)** | 458.4 | 70.9 | 16.4 |

## String Building (500K appends + byte checksum)

Verified output: `4500000, 418500000`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 124.7 | 5.0 | 17.0 |
| **Rust** | 95.0 | 4.7 | 4388.1 |
| **Zig** | 14229.4 | 5.2 | 3684.5 |
| **C (clang)** | 79.7 | 4.7 | 15.8 |
| **C++ (clang++)** | 421.3 | 11.9 | 16.4 |

## File I/O (30x 1MB write + read roundtrip)

Verified output: `31457280`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 161.6 | 24.5 | 18.1 |
| **Rust** | 141.2 | 21.7 | 4398.2 |
| **Zig** | 14242.4 | 21.7 | 3687.9 |
| **C (clang)** | 74.1 | 21.3 | 16.1 |
| **C++ (clang++)** | 464.6 | 70.8 | 22.0 |

