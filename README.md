<div align="center">
  <img src="banner.png" alt="Zev Language Banner" width="100%" />

  <p>
    <a href="https://github.com/zev-lang/zev/actions/workflows/ci.yml"><img src="https://github.com/zev-lang/zev/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
    <a href="https://github.com/zev-lang/zev/releases"><img src="https://img.shields.io/github/v/release/zev-lang/zev?include_prereleases&label=release" alt="Release" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT" /></a>
  </p>

  <h3>Memory-safe systems code in <b>1.4 ms builds</b> and <b>1.7 KB binaries</b>.</h3>
  <p><em>Direct x86-64-v3, ARM64 &amp; WebAssembly 1.0 MVP machine code — no LLVM, no C compiler, no libc, no GC.</em></p>
</div>

---

## Why Zev?

Most systems languages force a trade-off between safety, compile speed, binary size, and toolchain weight. **Zev** compiles straight to native machine code (and WebAssembly) with zero external dependencies in its outputs:

- **Direct Native & WASM Codegen:** Emits standalone ELF64, Mach-O 64, PE32+, and WebAssembly 1.0 MVP executables directly (x86-64-v3 with BMI2/AVX2, AArch64, and `wasm32` with auto `memory.grow`). No LLVM, clang, or libc in compiled binaries.
- **Memory Safety Without `'a` Lifetimes:** Explicit `let` / `var` ownership, second-class scoped borrows (`ref T`, `mut T`), zero-copy `Slice[T]` views (`Z2006`), zero-GC scoped capturing closures (`Z2008`), and lexical `region` bump arenas freed in O(1).
- **No Hidden Allocations or Runtime:** Dynamic types (`Vec[T]`, `StrBuf`) live inside explicit `region` arenas freed in O(1). Errors use explicit `Option[T]` and `Result[T, E]` with `?` propagation and exhaustive `match`.
- **Safe by Default, Explicit Systems Boundary:** Sub-word raw pointer and volatile MMIO builtins require `unsafe { ... }` (`Z2007`); `sys_thread_spawn` rejects region-backed or raw-pointer args outside `unsafe` (`Z2009`).
- **Built for Humans & AI Agents:** Incremental per-file AST cache + `fn_cache_v1` early cutoff, `zev map` / `zev show --sig|--callers`, `zev llms --full`, deterministic `fmt`, `@test` runner, stdio LSP server, opt-in `--trace` & DWARF v4 `--symbols`, and `--error-format=json` diagnostics.
- **Optional C Interop:** Emit relocatable `.o` / `.obj` objects via `extern "C"` and opt-in `[native]` C-source linking (`allow_ffi = true`) with `--emit-header`.

> **Status:** Active `0.2.0-dev` development. The bootstrap compiler is written in pure Rust (`std` only — zero external crates).

---

## Performance Snapshot

12-program benchmark suite (`AMD Ryzen 7 7730U`, pinned core `15`, Zev at `7c24b19`, 5 rounds + 1 warmup, 72/72 SHA-256 verified outputs — see full tables and methodology in [`benchmarks/README.md`](benchmarks/README.md)):

| Language | Total Runtime (12 cases) | Median Build Time | Median Binary Size | Backend |
| :--- | ---: | ---: | ---: | :--- |
| **Zev `0.2.0-dev`** | **2,983.2 ms** | **1.4 ms** | **1.7 KB** | Direct x86-64-v3 ELF64 (zero deps) |
| **Foundation `1.7.5`** | 2,297.2 ms | 8.4 ms | 131.1 KB | Forge native backend |
| **Blood `0.0.25`** | 2,433.9 ms | 542.2 ms | 142.3 KB | LLVM (`--release`) |
| **C (`gcc 15.2`)** | 2,778.6 ms | 61.2 ms | 15.7 KB | GCC `-O3` |
| **Rust `1.101`** | 3,196.3 ms | 105.6 ms | 4,500.6 KB | LLVM (`-C opt-level=3`) |
| **Zig `0.17.1`** | 4,381.1 ms | 14,452.2 ms | 3,927.3 KB | LLVM (`ReleaseFast`) |

Highlights:
- **Beats Rust `1.101` overall** (`2,983.2 ms` vs `3,196.3 ms`, **1.07× faster**) and **Zig `0.17.1`** (**1.47× faster**).
- **#1 overall on `vecsum`** (`55.5 ms`) via AVX2 `vpaddq ymm` auto-vectorization — beating C (`71.5 ms`), Rust (`71.6 ms`), Foundation (`81.2 ms`), Blood (`145.8 ms`), and Zig (`153.9 ms`).
- **#1 overall on `trees`** (`242.7 ms`) using lexical `region` arenas — beating Foundation (`253.1 ms`), Blood (`300.3 ms`), Zig (`427.8 ms`), C (`833.6 ms`), and Rust (`1,190.8 ms`).
- **`floyd` cut by 22.0%** (`401.0 ms → 312.8 ms` at `7c24b19`) via `StoreSlot` forwarding, `rhs` fused `Cmp`, bottom-test loop fusion, and 3-operand `LEA`.
- **1.7 KB median binaries** (**9.2× smaller than C**, **84× smaller than Blood**; default `println("hi")` ELF64 is **335 bytes**) and **387× faster builds than Blood** (`1.4 ms` vs `542.2 ms`).

---

## Example

```zev
fn sum_slice(xs: Slice[i64]) -> i64 {
    var total: i64 = 0
    var i: i64 = 0
    while i < xs.len() {
        total = total + xs[i]
        i = i + 1
    }
    return total
}

fn main() -> i64 {
    region r {
        var nums = Vec[i64].with_cap(r, 4)
        nums.push(19)
        nums.push(23)
        let sum = sum_slice(nums.slice(0, 2))
        println("$sum")
        return 0
    } // arena freed in O(1)
}
```

Read-only borrows are implicit at call sites; mutations stay explicit with `mut`.

---

## Installation

**Linux / macOS**

```bash
curl -fsSL https://raw.githubusercontent.com/zev-lang/zev/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/zev-lang/zev/main/scripts/install.ps1 | iex
```

**Docker**

```bash
docker pull ghcr.io/zev-lang/zev:latest
docker run --rm -v "$PWD:/workspace" ghcr.io/zev-lang/zev:latest run hello.zev
```

**Build from Source** (pure Rust `std` only — zero crates to download)

```bash
git clone https://github.com/zev-lang/zev.git
cd zev
cargo build --release
```

---

## Quick Start

```bash
zev new hello_zev          # or: zev new --lib my_lib
cd hello_zev
zev run src/main.zev
```

Check, inspect, test, or build native / WebAssembly outputs:

```bash
zev check src/main.zev --error-format=json
zev show --callers main src/
zev test src/main.zev --error-format=json
zev build src/main.zev --release -o hello
zev build src/main.zev --symbols -o hello-dbg       # DWARF v4 .debug_line / .symtab
zev build src/main.zev --trace -o hello-trace       # per-trap file:line stderr trace
zev build src/main.zev --target wasm32 --release -o hello.wasm
```

---

## Targets

| Target | Executable | `extern "C"` Object / Output |
| :--- | :--- | :--- |
| `linux-x86_64` | ELF64 | ELF64 `.o` (+ opt-in DWARF v4) |
| `linux-aarch64` | ELF64 | ELF64 `.o` (+ opt-in DWARF v4) |
| `macos-x86_64` | Mach-O 64 | Mach-O `MH_OBJECT` |
| `macos-aarch64` | Mach-O 64 | Mach-O `MH_OBJECT` |
| `windows-x86_64` | PE32+ `.exe` | COFF `.obj` (Win64 ABI) |
| `wasm32` | WebAssembly 1.0 MVP | Standalone `.wasm` (`memory.grow`) |

---

## CLI

| Command | Description |
| :--- | :--- |
| `zev new [--lib] <dir>` | Scaffold a new binary project or library package |
| `zev init [--lib]` | Initialize a Zev project in the current directory |
| `zev run <file.zev>` | Compile and run (`--release`, `--target`, `--link`, `--trace`, `--symbols`, `-- <args...>`) |
| `zev build <file.zev>` | Build standalone native/WASM binary (`-o <out>`, `--target`, `--link`, `--emit-header`, `--release`, `--trace`, `--symbols`) |
| `zev check <file.zev>` | Incremental type and safety check (`--dump-ir`, `--no-cache`, `--error-format=human\|json`) |
| `zev test <file.zev\|dir>` | Run inline `@test` functions (`--release`, `--no-cache`, `--error-format=human\|json`) |
| `zev map [path]` | Compact repository symbol map (`--json`) |
| `zev show [--sig\|--callers] <sym> [path]` | Pull-only signature and call-site inspection (`--json`) |
| `zev llms [--full]` | Print compact or full language reference for LLM/agent context |
| `zev doc [path]` / `zev explain <code>` | Generate API docs or explain diagnostic codes (`Z2001`–`Z2009`, etc.) |
| `zev fmt <file.zev>` | Format Zev source (`-w`/`--write`, `--check`) |
| `zev lsp` | Start the stdio JSON-RPC language server |
| `zev upgrade` / `zev uninstall` | Upgrade from GitHub Releases or remove a script-installed toolchain |
| `zev --version` | Print the compiler version |

---

## Repository Layout

- `src/` — Compiler (lexer, parser, AST cache, sema, `fn_cache_v1`, IR, optimizer, x86-64/AArch64/wasm32 backends, ELF/DWARF/Mach-O/PE emitters, LSP)
- `std/` — Standard library written in Zev (23 modules: `algo`, `base64`, `bits`, `char`, `cli`, `core`, `env`, `fs`, `hash`, `io`, `json`, `map`, `math`, `net`, `path`, `process`, `set`, `sort`, `str`, `time`, `toml`, `url`, `uuid`)
- `selfhost/` — Pure-Zev self-hosting compiler pipeline
- `../packages/` — First-party packages repo (`crypto`, `csv`, `gzip`, `http`, `kv`, `redis`, `regex`, `sqlite`, `tar`, `tls`, `ws`, `zevui`) *(sibling repo, pre-alpha)*
- `benchmarks/` — 6-language 12-program benchmark suite & raw results
- `examples/` — Standalone example programs
- `scripts/` — Cross-platform install/uninstall scripts

---

## License

Zev is licensed under the [MIT License](LICENSE).
