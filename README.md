<div align="center">
  <img src="banner.png" alt="Zev Language Banner" width="100%" />

  <p>
    <a href="https://github.com/zev-lang/zev/actions/workflows/ci.yml"><img src="https://github.com/zev-lang/zev/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
    <a href="https://github.com/zev-lang/zev/releases"><img src="https://img.shields.io/github/v/release/zev-lang/zev?include_prereleases&label=release" alt="Release" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT" /></a>
  </p>

  _A memory-safe, zero-dependency systems language that compiles directly to native machine code across Linux, macOS, and Windows — no LLVM, no C compiler, no runtime._
</div>

---

## Overview

**Zev** is a statically typed, natively compiled programming language built for small, fast, self-contained binaries. The bootstrap compiler is written in pure Rust (`std` only) and emits standalone ELF64, Mach-O 64, and PE32+ executables directly from source.

### Core Design

- **Direct Native Codegen:** Compiles directly to x86-64 and ARM64 machine code (~4 KB binaries, <10 ms compiles) with no LLVM, clang, or libc in standalone outputs.
- **Memory Safety Without `'a` Lifetimes:** Explicit `let` / `var` ownership, second-class scoped borrows (`ref T`, `mut T`), and lexical `region` bump arenas with static escape checks.
- **Explicit Errors:** `Option[T]` and `Result[T, E]` with `?` propagation and exhaustive `match` patterns — no nulls, no exceptions.
- **Optional C Interop:** Declare `extern "C"` functions to emit relocatable `.o` / `.obj` files across all 5 targets when interoperating with C libraries.
- **Single-Binary Toolchain:** Built-in formatter, test runner (`@test`), LSP server, structured JSON diagnostics, and self-hosted compiler pipeline (`selfhost/`).

> **Status:** Early `v0.1` release. Full documentation is coming separately.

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

**Build from Source**

```bash
git clone https://github.com/zev-lang/zev.git
cd zev
cargo build --release
```

---

## Quick Start

```bash
zev new hello_zev
cd hello_zev
zev run src/main.zev
```

---

## Example

```zev
fn classify(n: i64) -> i64 {
    return if n < 0 { 1 } else if n == 0 { 2 } else { 3 }
}

fn main() -> i64 {
    region r {
        var nums = vec_new[i64](r, 4)
        vec_push(mut nums, 19)
        vec_push(mut nums, 23)
        let sum = vec_get(ref nums, 0) + vec_get(ref nums, 1)
        let _ = classify(sum)
        return sum
    }
}
```

---

## Targets

| Target | Executable | `extern "C"` Object |
| :--- | :--- | :--- |
| `linux-x86_64` | ELF64 | ELF64 `.o` |
| `linux-aarch64` | ELF64 | ELF64 `.o` |
| `macos-x86_64` | Mach-O 64 | Mach-O `MH_OBJECT` |
| `macos-aarch64` | Mach-O 64 | Mach-O `MH_OBJECT` |
| `windows-x86_64` | PE32+ `.exe` | COFF `.obj` (Win64 ABI) |

---

## CLI

| Command | Description |
| :--- | :--- |
| `zev new <dir>` | Scaffold a new Zev project (`zev.toml` & `src/main.zev`) |
| `zev run <file.zev>` | Compile and run (`--release`, `--target`, `--link`, `-- <args...>`) |
| `zev build <file.zev>` | Build a standalone native binary (`-o <out>`, `--target`, `--release`) |
| `zev check <file.zev>` | Type and safety check (`--dump-ir`, `--error-format=json`) |
| `zev test <file.zev>` | Run inline `@test` functions |
| `zev fmt <file.zev>` | Format Zev source (`-w`, `--check`) |
| `zev lsp` | Start the stdio JSON-RPC language server |
| `zev upgrade` | Upgrade Zev from GitHub Releases |
| `zev uninstall` | Remove a script-installed Zev toolchain |
| `zev --version` | Print the compiler version |

---

## Repository Layout

- `src/` — Compiler (lexer, parser, sema, IR, optimizer, x86-64/AArch64 backends, ELF/Mach-O/PE/object emitters, LSP)
- `std/` — Standard library written in Zev (`math`, `str`, `io`, `fs`, `map`, `csv`, `json`, `http`, `sort`, etc.)
- `packages/tls/` — Experimental pure-Zev TLS 1.3 package *(pre-alpha / unaudited)*
- `selfhost/` — Pure-Zev self-hosting compiler pipeline
- `examples/` — Standalone example programs
- `editors/vscode/` — VS Code extension
- `scripts/` — Cross-platform install/uninstall scripts

---

## License

Zev is licensed under the [MIT License](LICENSE).
