# Zev

**Zev** is a memory-safe, high-performance systems programming language that **compiles directly to native machine code** across 5 targets — **Linux x86-64/ARM64 (ELF64)**, **macOS x86-64/ARM64 (Mach-O)**, and **Windows x86-64 (PE32+ `.exe`)** — with no C compiler, no LLVM/clang, no libc, and no Rust runtime in compiled outputs.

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
  → Direct Native Backends (x86-64-v3 + AArch64, callee-save regalloc, shrink-wrapping, >6 stack args, direct OS syscalls/IAT)
  → Standalone Native Emitter (ELF64 / PE32+ `.exe` / Mach-O 64, ~4.2 KB, zero external deps)
```

The bootstrap compiler is written in **pure Rust `std` only** (zero external crates).

## Key Features Implemented
- **Zero-dependency native binaries (5 targets):** Linux x86-64 & ARM64 (ELF64), macOS x86-64 & Apple Silicon ARM64 (Mach-O 64-bit, 16 KiB pages + 4 GiB `__PAGEZERO`), and Windows x86-64 (PE32+ `.exe`, `kernel32.dll` IAT only including `CreateFileA`/`ReadFile`/`WriteFile`/`VirtualAlloc`/`GetCommandLineA`).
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
- **Pure-Zev `std/` & Self-Hosting Pipeline:** `std/math`, `std/str`, `std/io`, `std/algo`, `std/bits`, `std/char`, `std/fs`, `std/map`, `std/csv`, plus the complete pure-Zev self-hosting pipeline: **`selfhost/lex_core.zev` → `lexer.zev` → `parser.zev` → `sema.zev` → `ir.zev` → `codegen.zev` → `elf.zev`**, and **`selfhost/bootstrap.zev`** (emits real runtime x86-64 ELF64 executables directly into `StrBuf` with multi-function recursion, `let`/`var`, reassignment, precedence-aware arithmetic & bitwise/shift ops, parentheses, unary `-`, `if`/`else`, `while` with `break`/`continue`, `.rodata` `write_str`, runtime `print_i64`, and `return`).
- **Tooling & Editor Support:** Multi-file DAG `import` (`Z1010` cycle detection, `std.*` resolution), `--target linux-x86_64|linux-aarch64|macos-x86_64|macos-aarch64|windows-x86_64`, zero-dependency stdio JSON-RPC LSP (**`zev lsp`** with live diagnostics, cross-file hover/completion/go-to-definition, semantic tokens, and formatting), **VS Code extension** (`editors/vscode/`), `@test` + `zev test`, `zev fmt [-w|--check]`, `zev run -- <args...>`, `--dump-ir`, `--dump-asm`, `--release`, stable `Z0xxx–Z3xxx` error codes, `--error-format=json`, and 3-OS GitHub Actions CI (`ubuntu-latest`, `macos-latest`, `windows-latest`).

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

# Build standalone native binaries (Linux, macOS, Windows, x86-64 & ARM64)
./target/release/zev build examples/hello.zev -o hello --release
./target/release/zev build examples/hello.zev --target linux-aarch64 -o hello_linux_arm64 --release
./target/release/zev build examples/hello.zev --target windows-x86_64 -o hello.exe --release
./target/release/zev build examples/hello.zev --target macos-x86_64 -o hello_macos --release
./target/release/zev build examples/hello.zev --target macos-aarch64 -o hello_arm64 --release
./hello

# Start the zero-dependency LSP server (used by editors/vscode/)
./target/release/zev lsp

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
| **Fib(38)** | **0.18s** | 0.05s | 0.08s |

## Tests
```bash
cargo test   # 99/99 passing (unit + cross-platform + native ELF64 E2E + negative safety tests)
./target/release/zev test selfhost/lexer.zev
./target/release/zev test selfhost/parser.zev
./target/release/zev test selfhost/sema.zev
./target/release/zev test selfhost/ir.zev
./target/release/zev test selfhost/codegen.zev
./target/release/zev test selfhost/elf.zev
./target/release/zev run selfhost/bootstrap.zev --release && chmod +x /tmp/zev_selfhost_out && /tmp/zev_selfhost_out  # prints fib(10) = 55 / 18, exits 25
```
