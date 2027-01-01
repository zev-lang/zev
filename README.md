<div align="center">
  <img src="banner.png" alt="Zev Language Banner" width="100%" />

  <p>
    <a href="https://github.com/zev-lang/zev/actions/workflows/ci.yml"><img src="https://github.com/zev-lang/zev/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
    <a href="https://github.com/zev-lang/zev/releases"><img src="https://img.shields.io/github/v/release/zev-lang/zev?include_prereleases&label=release" alt="Release" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT" /></a>
  </p>

  <p>A small, zero-dependency systems programming language compiled directly to native machine code and WebAssembly.</p>
</div>

---

## What Zev Is

Zev compiles straight to standalone executables (ELF64, Mach-O 64, PE32+, and WebAssembly 1.0 MVP) without LLVM, a C compiler, libc, or a garbage collector in its outputs.

- **Explicit memory lifetimes via `region`:** Dynamic containers (`Vec[T]`, `StrBuf`) live inside lexical `region` arenas freed in O(1) at scope exit. No hidden heap allocations and no `'a` lifetime annotations.
- **Scoped borrows:** Values use `let` / `var` ownership with second-class `ref T` / `mut T` borrows and zero-copy `Slice[T]` views (`Z2001`–`Z2009`).
- **Explicit errors and control flow:** `Option[T]`, `Result[T, E]`, `?` propagation, exhaustive `match`, and scoped `defer` cleanup.
- **Direct native & WASM backend:** Emits x86-64-v3, AArch64, and `wasm32` code directly from a pure-Rust `std`-only compiler binary. Typical outputs are a few kilobytes and build in a few milliseconds.
- **Explicit `unsafe` boundary:** Raw pointer reads/writes and volatile MMIO require `unsafe { ... }` (`Z2007`); `sys_thread_spawn` rejects region-backed or raw-pointer arguments outside `unsafe` (`Z2009`).
- **Optional C interop:** Relocatable `.o` / `.obj` emission via `extern "C"`, opt-in `[native]` C linking (`allow_ffi = true`), and `--emit-header`.

> **Status:** Early `0.2.0-dev` (pre-alpha). Expect breaking changes and compiler bugs before `1.0`.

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

## Install

**Linux / macOS**

```bash
curl -fsSL https://raw.githubusercontent.com/zev-lang/zev/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/zev-lang/zev/main/scripts/install.ps1 | iex
```

**From source** (pure Rust `std`, no external crates)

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

Common commands:

```bash
zev check src/main.zev
zev test src/main.zev
zev build src/main.zev --release -o hello
zev build src/main.zev --symbols -o hello-dbg       # DWARF v4 .debug_line / .symtab
zev build src/main.zev --trace -o hello-trace       # file:line trap trace on stderr
zev build src/main.zev --target wasm32 --release -o hello.wasm
zev fmt -w src/main.zev
zev explain Z2006
```

---

## Targets

| Target | Executable | Object / Output |
| :--- | :--- | :--- |
| `linux-x86_64` | ELF64 | ELF64 `.o` (+ opt-in DWARF v4) |
| `linux-aarch64` | ELF64 | ELF64 `.o` (+ opt-in DWARF v4) |
| `macos-x86_64` | Mach-O 64 | Mach-O `MH_OBJECT` |
| `macos-aarch64` | Mach-O 64 | Mach-O `MH_OBJECT` |
| `windows-x86_64` | PE32+ `.exe` | COFF `.obj` (Win64 ABI) |
| `wasm32` | WebAssembly 1.0 MVP | Standalone `.wasm` (`memory.grow`) |

---

## CLI Overview

- **Project & Build:** `new`, `init`, `run`, `build`, `check`, `test`
- **Code & Docs:** `fmt`, `doc`, `explain`, `lsp`
- **Inspection & Tooling:** `map`, `show`, `llms` (see `zev --help` or separate docs)
- **Toolchain:** `upgrade`, `uninstall`, `--version`

---

## Repository Layout

- `src/` — Compiler (lexer, parser, AST cache, sema, IR, optimizer, x86-64/AArch64/`wasm32` backends, object emitters, LSP)
- `std/` — Standard library written in Zev (23 modules)
- `selfhost/` — Self-hosting compiler pipeline (WIP)
- `tests_zev/` — Language and regression tests (`zev test`)
- `benchmarks/` — Reproducible benchmark harness (see [`benchmarks/README.md`](benchmarks/README.md))
- `examples/` — Standalone example programs
- `scripts/` — Install and uninstall scripts

---

## License

MIT — see [LICENSE](LICENSE).
