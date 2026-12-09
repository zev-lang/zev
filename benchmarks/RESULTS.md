# Zev vs Rust, Zig, C, C++ Benchmark Results

All benchmarks compiled with release optimizations (`zev build --release`, `rustc -C opt-level=3`, `zig build-exe -OReleaseFast -lc`, `clang -O3`, `clang++ -O3`), best of 3 runs.

## Integer Loop Math (200M LCG iterations)

Verified output: `7001375437163419342`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 237.1 | 206.3 | 15.6 |
| **Rust** | 82.3 | 212.8 | 4387.2 |
| **Zig** | 14450.1 | 196.4 | 3667.0 |
| **C (clang)** | 72.5 | 208.5 | 15.6 |
| **C++ (clang++)** | 684.4 | 211.4 | 15.9 |

## Recursive Function Calls (`fib(42)`)

Verified output: `267914296`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 174.9 | 605.8 | 15.6 |
| **Rust** | 79.7 | 713.1 | 4387.8 |
| **Zig** | 13956.4 | 678.1 | 3666.5 |
| **C (clang)** | 97.0 | 716.3 | 15.7 |
| **C++ (clang++)** | 440.6 | 728.6 | 15.9 |

## Dynamic Array / Memory (`Vec<i64>` 5M push + sum)

Verified output: `37499997500000`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 192.9 | 29.0 | 16.0 |
| **Rust** | 105.4 | 30.3 | 4388.8 |
| **Zig** | 14551.6 | 31.8 | 3683.9 |
| **C (clang)** | 90.3 | 35.1 | 15.8 |
| **C++ (clang++)** | 530.0 | 73.7 | 16.4 |

## String Building (500K appends + byte checksum)

Verified output: `4500000, 418500000`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 222.3 | 8.9 | 16.1 |
| **Rust** | 115.2 | 5.1 | 4388.1 |
| **Zig** | 15181.1 | 4.4 | 3684.5 |
| **C (clang)** | 84.1 | 4.5 | 15.8 |
| **C++ (clang++)** | 438.4 | 11.7 | 16.4 |

## File I/O (30x 1MB write + read roundtrip)

Verified output: `31457280`

| Language | Compile (ms) | Best Run (ms) | Binary (KB) |
| --- | ---: | ---: | ---: |
| **Zev** | 212.3 | 22.5 | 16.5 |
| **Rust** | 107.4 | 23.8 | 4398.2 |
| **Zig** | 14585.2 | 22.5 | 3687.9 |
| **C (clang)** | 77.1 | 21.0 | 16.1 |
| **C++ (clang++)** | 504.5 | 71.0 | 22.0 |

