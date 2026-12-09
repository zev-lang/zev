# Zev vs Rust, Zig, C, C++ Benchmark Results

All benchmarks compiled with release optimizations (`zev build --release`, `rustc -C opt-level=3`, `zig build-exe -OReleaseFast -lc`, `clang -O3`, `clang++ -O3`), best of 3 runs.

## Integer Loop Math (200M LCG iterations)

Verified output: `7001375437163419342`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 161.9 | 212.0 | 15.6 |
| **Rust** | 71.3 | 213.9 | 4387.2 |
| **Zig** | 14183.0 | 194.4 | 3667.0 |
| **C (clang)** | 67.6 | 207.8 | 15.6 |
| **C++ (clang++)** | 438.0 | 207.6 | 15.9 |

## Recursive Function Calls (`fib(42)`)

Verified output: `267914296`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 180.3 | 587.9 | 15.6 |
| **Rust** | 84.1 | 692.3 | 4387.8 |
| **Zig** | 14142.9 | 654.0 | 3666.5 |
| **C (clang)** | 82.6 | 712.9 | 15.7 |
| **C++ (clang++)** | 458.2 | 703.1 | 15.9 |

## Dynamic Array / Memory (`Vec<i64>` 5M push + sum)

Verified output: `37499997500000`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 201.8 | 27.1 | 16.0 |
| **Rust** | 81.8 | 27.9 | 4388.8 |
| **Zig** | 13680.0 | 28.9 | 3683.9 |
| **C (clang)** | 77.6 | 29.0 | 15.8 |
| **C++ (clang++)** | 486.2 | 70.6 | 16.4 |

## String Building (500K appends + byte checksum)

Verified output: `4500000, 418500000`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 169.8 | 8.3 | 16.1 |
| **Rust** | 94.1 | 4.6 | 4388.1 |
| **Zig** | 14126.4 | 4.5 | 3684.5 |
| **C (clang)** | 69.3 | 4.9 | 15.8 |
| **C++ (clang++)** | 386.0 | 11.5 | 16.4 |

## File I/O (30x 1MB write + read roundtrip)

Verified output: `31457280`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 185.8 | 44.3 | 16.5 |
| **Rust** | 98.8 | 23.4 | 4398.2 |
| **Zig** | 14528.3 | 26.1 | 3687.9 |
| **C (clang)** | 92.0 | 24.6 | 16.1 |
| **C++ (clang++)** | 509.9 | 71.2 | 22.0 |

