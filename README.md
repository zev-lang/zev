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
  - Generic function & struct monomorphization (`fn id[T]`, `struct Pair[T, U]`), generic `Vec[T]` (`i64`, `f64`, `bool`, `str`, `Option`, `Result`, user-defined `enum`s — including 2-word elements)
  - First-class function pointers (`fn(A, B) -> R`, passed as callbacks, stored in locals, invoked indirectly)
- **Memory safety without `'a` lifetimes:**
  - Single-ownership / explicit `let` (immutable) vs `var` (mutable)
  - Second-class scoped borrows (`ref T`, `mut T`) — cannot return borrows (`Z2002`), cannot store in structs (`Z2003`), no conflicting aliasing in calls (`Z2004`), cannot mut-borrow immutable bindings (`Z2005`)
  - Growable linked-chunk lexical `region` bump arenas backed by `sys_mmap` / `sys_munmap` (`__zev_region_grow` / `__zev_region_free`) with static escape checks (`Z2006`)
  - Auto-growing region-backed `Vec[T]` (`__zev_vec_grow`, 32-byte header `{ data_ptr, len, cap, region_state_ptr }`) with `vec_pop`, `vec_clear`, `vec_cap`, runtime bounds/empty checks (`jae`/`je trap`), and `StrBuf` with zero-copy `str_slice`
- **Optimizer & Backend:**
  - Constant/branch folding, strength reduction (`* 2^k` → `<< k` in `--release`), tiny leaf function inlining, self tail-call optimization (TCO), and accumulator tail-recursion elimination (`TRE-Acc` with shrink-wrapped base-case fast path)
  - Linear-scan `VReg` register allocator, callee-saved slot promotion, `cmp+jcc` fusion, frame/`rbp` elision, single-use `rax` forwarding
  - Dead-stripping of unused runtime helpers (`hello.zev` `text+rodata`: **153 bytes**)
- **Explicit error handling & contracts:**
  - `Option[i64]` / `Result[i64, i64]` (returned in `rax:rdx`) with `?` propagation, `unwrap_or`, `is_some`, `is_ok`
  - Lightweight `requires` / `ensures` contracts (traps via `ud2` in safe mode)
- **Clean control flow:** `if`/`else` statements and expressions (`let x = if cond { a } else { b }`), `while`, `for i in start..end`, `for x in vec` / `for x in ref vec`, `break`/`continue`, `match` (int, bool, enum variants, shorthand `Ok(v)`/`Err(e)`/`Some(v)`/`None`, `_`), short-circuit `&&`/`||`.
- **Direct OS syscall I/O, networking, concurrency & CLI:** `write_str`, `eprint_str`, `print_i64` (including `i64::MIN`), `exit`, `sys_open_read`, `sys_open_write`, `sys_write_fd`, `sys_read_fd`, `sys_read_echo`, `sys_close`, `sys_tcp_listen` (`SO_REUSEPORT`, backlog 512), `sys_tcp_accept`, `sys_tcp_connect`, `sys_tcp_connect_ip`, `sys_udp_exchange`, batched `sys_epoll_wait` / `sys_ev_wait` into `Vec[i64]` (Linux `epoll` + macOS `kqueue`), zero-libc OS threads (`sys_thread_spawn` / `sys_thread_join` via raw `clone`/`futex` on Linux x86-64 & ARM64), hardware atomic `i64` ops (`sys_atomic_new`/`load`/`add`/`cas`/`free` via `lock xadd`/`lock cmpxchg` and ARMv8.0-A `ldaxr`/`stlxr`), `str_len`, `str_eq`, `str_byte_at`, `str_slice`, `argc()`, bounds-checked `arg_at(i)`.
- **Pure-Zev `std/`, `packages/tls` & Self-Hosting Pipeline:** `std/math`, `std/str`, `std/io`, `std/algo`, `std/bits`, `std/char`, `std/fs`, `std/map`, `std/csv`, `std/json` (zero-copy arena-backed), `std/http` (HTTP/1.1 keep-alive, case-insensitive headers, query params, parameterized `:id` routing), `std/sort` (quicksort/insertion sort + binary search with `fn(i64, i64) -> bool` comparators), **`packages/tls`** *(pre-alpha / unaudited; pure-Zev TLS 1.3 interop verified live against OpenSSL 3.5.5: X25519, ChaCha20-Poly1305, SHA-256/SHA-512, Ed25519 RFC 8032 `CertificateVerify`, X.509 SAN/CN hostname enforcement, UDP DNS `dns_resolve_ipv4`; system CA root chain verification not yet implemented)*, **`examples/http_server.zev`** (~23 KB), **`examples/multicore_http_server.zev`** (4-worker `SO_REUSEPORT` `epoll` server, **31 KB**, **>20,000 req/s**), and the complete pure-Zev self-hosting pipeline: **`selfhost/lex_core.zev` → `lexer.zev` → `parser.zev` → `sema.zev` → `ir.zev` → `codegen.zev` → `elf.zev`**, and **`selfhost/bootstrap.zev`**.
- **Tooling & Editor Support:** Multi-file DAG `import` (`Z1010` cycle detection, `std.*` resolution), `--target linux-x86_64|linux-aarch64|macos-x86_64|macos-aarch64|windows-x86_64`, zero-dependency stdio JSON-RPC LSP (**`zev lsp`** with live diagnostics, cross-file hover/completion/go-to-definition, semantic tokens, and formatting), **VS Code extension** (`editors/vscode/`), `@test` + `zev test`, `zev fmt [-w|--check]`, `zev run -- <args...>`, `--dump-ir`, `--dump-asm`, `--release`, stable `Z0xxx–Z3xxx` error codes, `--error-format=json`, and 3-OS GitHub Actions CI (`ubuntu-latest`, `macos-latest`, `windows-latest`).

## Quickstart
```bash
cargo build --release

# Run an example
./target/release/zev run examples/hello.zev
./target/release/zev run examples/prime_sieve.zev
./target/release/zev run examples/region_structs.zev
./target/release/zev run examples/cat.zev -- examples/hello.zev
./target/release/zev run examples/http_server.zev --release

# Run inline @test functions
./target/release/zev test examples/safe_math.zev
./target/release/zev test std/sort.zev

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

## Cross-Platform Capability Matrix

| Capability | `linux-x86_64` | `linux-aarch64` | `macos-x86_64` | `macos-aarch64` | `windows-x86_64` |
|---|---|---|---|---|---|
| **Standalone executable** | ELF64 (E2E verified) | ELF64 (structural) | Mach-O 64 (structural) | Mach-O 64 (structural) | PE32+ `.exe` (structural) |
| **`extern "C"` relocatable object** | ELF64 `.o` (E2E linked) | ELF64 `.o` (`EM_AARCH64`) | Mach-O `MH_OBJECT` | Mach-O `MH_OBJECT` | COFF `.obj` (Win64 ABI + shadow space) |
| **Core I/O, files, CLI args** | Direct syscalls | Direct syscalls | Direct syscalls | Direct syscalls | `kernel32.dll` IAT |
| **Event polling (`sys_ev_wait`)** | `epoll` (batched) | `epoll` (batched) | `kqueue` (batched) | `kqueue` (batched) | `ENOSYS` stub |
| **OS threads & atomics** | `clone`/`futex` + `lock` | `clone`/`futex` + `ldaxr`/`stlxr` | Not yet wired | Not yet wired | Not yet wired |
| **TCP / UDP networking** | Full (`sys_tcp_*`, `sys_udp_exchange`) | TCP (`sys_tcp_*`) | TCP (`sys_tcp_*`) | TCP (`sys_tcp_*`) | Not yet wired |
| **`sys_env_get`** | `envp` (standalone) + `environ` GOT (`.o`) | Stub (`None`) | Stub (`None`) | Stub (`None`) | Stub (`None`) |

> On Linux x86-64 hosts, non-Linux / ARM64 / Windows targets are verified structurally in `tests/cross_platform.rs` (headers, load commands/sections, symbols, relocations, and ABI encodings).

## Benchmarks (Linux x86-64, GCC 15.2.0, rustc 1.101.0)
Reproduce with `./benchmarks/run.sh`:

| Metric | Zev | GCC `-O3 -march=x86-64-v3` | Rust `-O -C target-cpu=x86-64-v3` |
|---|---|---|---|
| **Binary size** (`fib`) | **4.2 KB** | 16 KB | 4.4 MB |
| **Compile time** (`fib`) | **0.00s** (<10 ms) | 0.13s | 0.14s |
| **Loop 100M** | **0.05s** (10× faster vs baseline) | 0.00s (closed-form folded) | — |
| **Fib(38)** | **0.13s** | 0.05s | 0.08s |

## Tests
```bash
cargo test   # 147/147 passing (unit + cross-platform + native ELF64 E2E + negative safety tests)
./target/release/zev test selfhost/lexer.zev
./target/release/zev test selfhost/parser.zev
./target/release/zev test selfhost/sema.zev
./target/release/zev test selfhost/ir.zev
./target/release/zev test selfhost/codegen.zev
./target/release/zev test selfhost/elf.zev
./target/release/zev run selfhost/bootstrap.zev --release && chmod +x /tmp/zev_selfhost_out && /tmp/zev_selfhost_out  # prints fib(10) = 55 / 18, exits 25
```
