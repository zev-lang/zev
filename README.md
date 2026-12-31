<div align="center">
  <img src="banner.png" alt="Zev Language Banner" width="100%" />

  <p>
    <a href="https://github.com/zev-lang/zev/actions/workflows/ci.yml"><img src="https://github.com/zev-lang/zev/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
    <a href="https://github.com/zev-lang/zev/releases"><img src="https://img.shields.io/github/v/release/zev-lang/zev?include_prereleases&label=release" alt="Release" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT" /></a>
  </p>

  <h3>Memory-safe systems code in <b>1.2 ms builds</b> and <b>5.5 KB binaries</b>.</h3>
  <p><em>Direct x86-64-v3 &amp; ARM64 native machine code across Linux, macOS, and Windows — no LLVM, no C compiler, no libc, no GC.</em></p>
</div>

---

## Why Zev?

Most systems languages force a trade-off between safety, compile speed, binary size, and toolchain weight. **Zev** compiles straight to native machine code with zero external dependencies in its outputs:

- **Direct Native Codegen:** Emits standalone ELF64, Mach-O 64, and PE32+ executables directly (x86-64-v3 with BMI2/AVX2 and ARM64). No LLVM, clang, or libc in compiled binaries.
- **Memory Safety Without `'a` Lifetimes:** Explicit `let` / `var` ownership, second-class scoped borrows (`ref T`, `mut T` at call sites), and lexical `region` bump arenas with static escape checks.
- **No Hidden Allocations or Runtime:** Dynamic types (`Vec[T]`, `StrBuf`) live inside explicit `region` arenas freed in O(1). Errors use explicit `Option[T]` and `Result[T, E]` with `?` propagation and exhaustive `match`.
- **Safe by Default, Explicit Systems Boundary:** Low-level hardware and OS primitives stay behind audited boundaries — one unified language, not two dialects.
- **Built for Humans & AI Agents:** Uniform syntax, deterministic builds, built-in formatter, `@test` runner, stdio LSP server, and structured `--error-format=json` diagnostics.
- **Optional C Interop:** Emit relocatable `.o` / `.obj` objects via `extern "C"` across all 5 targets when linking C libraries.

> **Status:** Active `0.2.0-dev` development. The bootstrap compiler is written in pure Rust (`std` only — zero external crates).

---

## Performance Snapshot

12-program benchmark suite (`AMD Ryzen 7 7730U`, pinned core `15`, SHA-256 verified outputs — see full tables and methodology in [`benchmarks/README.md`](benchmarks/README.md)):

| Language | Total Runtime (12 cases) | Median Build Time | Median Binary Size | Backend |
| :--- | ---: | ---: | ---: | :--- |
| **Zev `0.2.0-dev`** | **3,381.2 ms** | **1.2 ms** | **5.5 KB** | Direct x86-64-v3 ELF64 (zero deps) |
| **Foundation `1.7.5`** | 2,297.2 ms | 8.4 ms | 131.1 KB | Forge native backend |
| **Blood `0.0.25`** | 2,433.9 ms | 542.2 ms | 142.3 KB | LLVM (`--release`) |
| **C (`gcc 15.2`)** | 2,778.6 ms | 61.2 ms | 15.7 KB | GCC `-O3` |
| **Rust `1.101`** | 3,196.3 ms | 105.6 ms | 4,500.6 KB | LLVM (`-C opt-level=3`) |
| **Zig `0.17.1`** | 4,381.1 ms | 14,452.2 ms | 3,927.3 KB | LLVM (`ReleaseFast`) |

Highlights:
- **#1 overall on `vecsum`** (`54.9 ms`) via AVX2 `vpaddq ymm` auto-vectorization — beating C (`71.5 ms`), Rust (`71.6 ms`), Blood (`145.8 ms`), and Zig (`153.9 ms`).
- **Beats Zig overall** (`3,381.2 ms` vs `4,381.1 ms`) and sits within **1.06× of Rust** (`3,196.3 ms`).
- **Beats Rust, C, and Zig on `trees`** (`310.1 ms` vs `1,190.8 ms` / `833.6 ms` / `427.8 ms`) using lexical `region` arenas.
- **452× faster builds** and **26× smaller binaries** than Blood/LLVM.

---

## Example

```zev
fn classify(n: i64) -> i64 {
    return if n < 0 { 1 } else if n == 0 { 2 } else { 3 }
}

fn main() -> i64 {
    region r {
        var nums = Vec[i64].with_cap(r, 4)
        vec_push(mut nums, 19)
        vec_push(mut nums, 23)
        let sum = nums[0] + nums[1]
        let _ = classify(sum)
        println("$sum")
        return 0
    } // arena freed in O(1)
}
```

Read-only borrows are implicit at call sites; mutations stay explicit with `mut nums`.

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
zev new hello_zev
cd hello_zev
zev run src/main.zev
```

Run tests or check with JSON diagnostics:

```bash
zev check src/main.zev --error-format=json
zev test  src/main.zev --error-format=json
zev build src/main.zev --release -o hello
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
| `zev new <dir>` | Scaffold a new project (`zev.toml` & `src/main.zev`) |
| `zev run <file.zev>` | Compile and run (`--release`, `--target`, `--link`, `--dump-ir`, `--dump-asm`, `-- <args...>`) |
| `zev build <file.zev>` | Build a standalone native binary (`-o <out>`, `--target`, `--link`, `--release`) |
| `zev check <file.zev>` | Type and safety check (`--dump-ir`, `--error-format=human\|json`) |
| `zev test <file.zev\|dir>` | Run inline `@test` functions (`--release`, `--error-format=human\|json`) |
| `zev fmt <file.zev>` | Format Zev source (`-w`/`--write`, `--check`) |
| `zev lsp` | Start the stdio JSON-RPC language server |
| `zev upgrade` | Upgrade Zev from GitHub Releases |
| `zev uninstall` | Remove a script-installed Zev toolchain |
| `zev --version` | Print the compiler version |

---

## Repository Layout

- `src/` — Compiler (lexer, parser, sema, IR, optimizer, x86-64/AArch64 backends, ELF/Mach-O/PE/object emitters, LSP)
- `std/` — Standard library written in Zev (23 modules: `algo`, `base64`, `bits`, `char`, `cli`, `core`, `env`, `fs`, `hash`, `io`, `json`, `map`, `math`, `net`, `path`, `process`, `set`, `sort`, `str`, `time`, `toml`, `url`, `uuid`)
- `selfhost/` — Pure-Zev self-hosting compiler pipeline
- `../packages/` — First-party packages repo (`crypto`, `csv`, `gzip`, `http`, `kv`, `redis`, `regex`, `sqlite`, `tar`, `tls`, `ws`, `zevui`) *(sibling repo, pre-alpha)*
- `benchmarks/` — 6-language 12-program benchmark suite & raw results
- `examples/` — Standalone example programs
- `scripts/` — Cross-platform install/uninstall scripts

---

## License

Zev is licensed under the [MIT License](LICENSE).
