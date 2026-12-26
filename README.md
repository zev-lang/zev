# Zev

**Zev** is a memory-safe, high-performance systems programming language that **compiles directly to native Linux x86-64 machine code (ELF64)** — no C compiler, no LLVM/clang, no libc, and no Rust runtime in compiled outputs.

## Why Zev?
| Language | Strength | Gap Zev Targets |
|---|---|---|
| **C** | Simple, raw speed | Zero memory safety, UB, external toolchain |
| **Rust** | Memory safety + LLVM speed | Complex `'a` lifetimes, slow compiles, heavy LLVM dep |
| **Rattle** | Verified self-hosted x86-64 backend | Mandatory theorem proving slows day-to-day dev |
| **Blood** | No-lifetime ownership, effects, AI ergonomics | Pre-alpha ownership gaps, contract traps |
| **Zev** | Direct native code, zero deps, second-class borrows + `region` arenas, clean AI-friendly syntax | Pragmatic safety & speed without `'a` lifetimes or proof walls |

## Architecture
```text
.zev source
  → Lexer (tokens + spans)
  → LL(1) Parser (AST)
  → DAG Module Loader (`import foo.bar`, cycle detection)
  → Sema & Safety (types, second-class borrows, region escape checks, contracts)
  → Zev IR (typed 3-address IR + const/branch folding)
  → Direct x86-64 Backend (callee-save regalloc, cmp+jcc fusion, direct syscalls)
  → Standalone ELF64 Emitter (`ET_EXEC`, ~4.3 KB, zero external deps)
```

The bootstrap compiler is written in **pure Rust `std` only** (zero external crates).

## Key Features Implemented
- **Zero-dependency native binaries:** Direct Linux x86-64 ELF64 output with `_start → main → sys_exit` and writable `.bss` for `argc`/`argv`.
- **Types & reuse:**
  - `i64`, `i32`, `u64`, `u8`, `f64` (SSE2 scalar), `bool`, `str` fat pointers (`{ ptr, len }`), `StrBuf`, `()`
  - Explicit `as` casts (including SSE2 `int ↔ f64` conversions) — no implicit width mixing
  - Bitwise ops (`&`, `|`, `^`, `<<`, `>>`) with constant folding
  - Nested structs (cycle-checked `Z1009`), chained field access (`r.origin.x`), user-defined tagged `enum`s with exhaustive payload `match`
  - Generic function & struct monomorphization (`fn id[T]`, `struct Pair[T, U]`), generic `Vec[T]` (`i64`, `f64`, `bool`)
- **Memory safety without `'a` lifetimes:**
  - Single-ownership / explicit `let` (immutable) vs `var` (mutable)
  - Second-class scoped borrows (`ref T`, `mut T`) — cannot return borrows (`Z2002`), cannot store in structs (`Z2003`), no conflicting aliasing in calls (`Z2004`), cannot mut-borrow immutable bindings (`Z2005`)
  - Lexical `region` bump arenas backed by `sys_mmap` / `sys_munmap` with static escape checks (`Z2006`)
  - Region-backed `Vec[T]` and `StrBuf` with runtime bounds checks (`jae trap`) and zero-copy `str_slice`
- **Optimizer & Backend:**
  - Constant/branch folding, strength reduction (`* 2^k` → `<< k` in `--release`), tiny leaf function inlining, self tail-call optimization (TCO)
  - Linear-scan `VReg` register allocator, callee-saved slot promotion, `cmp+jcc` fusion, frame/`rbp` elision, single-use `rax` forwarding
  - Dead-stripping of unused runtime helpers (`hello.zev` `text+rodata`: **153 bytes**)
- **Explicit error handling & contracts:**
  - `Option[i64]` / `Result[i64, i64]` (returned in `rax:rdx`) with `?` propagation, `unwrap_or`, `is_some`, `is_ok`
  - Lightweight `requires` / `ensures` contracts (traps via `ud2` in safe mode)
- **Clean control flow:** `if`/`else`, `while`, `for i in start..end`, `break`/`continue`, `match` (int, bool, enum variants, `_`), short-circuit `&&`/`||`.
- **Direct Linux syscall I/O & CLI:** `write_str`, `eprint_str`, `print_i64` (including `i64::MIN`), `exit`, `sys_open_read`, `sys_open_write`, `sys_write_fd`, `sys_read_echo`, `sys_close`, `str_len`, `str_eq`, `str_byte_at`, `str_slice`, `argc()`, bounds-checked `arg_at(i)`.
- **Pure-Zev `std/` & Self-Hosting:** `std/math`, `std/str`, `std/io`, `std/algo`, `std/bits`, `std/char`, `std/fs`, `std/map`, plus **`selfhost/lexer.zev`** (Zev’s own lexer written in Zev).
- **Tooling:** Multi-file DAG `import` (`Z1010` cycle detection, `std.*` resolution), `@test` attribute + `zev test`, `zev fmt [-w|--check]`, `zev run -- <args...>`, `--dump-ir`, `--dump-asm`, `--release`, stable `Z0xxx–Z3xxx` error codes, and `--error-format=json`.

## Quickstart
```bash
cargo build --release

# Run an example
./target/release/zev run examples/hello.zev
./target/release/zev run examples/prime_sieve.zev
./target/release/zev run examples/region_structs.zev
./target/release/zev run examples/cat.zev -- examples/hello.zev

# Run inline @test functions
./target/release/zev test examples/safe_math.zev

# Build a standalone native ELF64 binary
./target/release/zev build examples/hello.zev -o hello --release
./hello

# Inspect IR or emit structured JSON diagnostics
./target/release/zev check examples/hello.zev --dump-ir
./target/release/zev check broken.zev --error-format=json
```

## Benchmarks (Linux x86-64, GCC 15.2.0, rustc 1.101.0)
Reproduce with `./benchmarks/run.sh`:

| Metric | Zev | GCC `-O3 -march=x86-64-v3` | Rust `-O -C target-cpu=x86-64-v3` |
|---|---|---|---|
| **Binary size** (`fib`) | **4.2 KB** | 16 KB | 4.4 MB |
| **Compile time** (`fib`) | **0.00s** (<10 ms) | 0.13s | 0.14s |
| **Loop 100M** | **0.06s** (8.7× faster vs baseline) | 0.00s (closed-form folded) | — |
| **Fib(38)** | 0.53s | 0.10s | 0.15s |

## Tests
```bash
cargo test   # 75/75 passing (unit + native ELF64 E2E + negative safety tests)
./target/release/zev test selfhost/lexer.zev
```
