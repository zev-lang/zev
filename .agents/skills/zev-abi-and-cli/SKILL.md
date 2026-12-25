---
name: zev-abi-and-cli
description: >-
  Canonical Zev data layout, struct/enum/slice ABI, monomorphization mangling,
  module/import rules, CLI interface, stable diagnostic error codes with JSON
  output, and explicit v0.x non-goals. Load when designing codegen layouts,
  generics lowering, module resolution, diagnostics, or CLI commands.
---

# Zev ABI, Data Layout, Modules, Diagnostics & CLI

## 1. Data Layout & Internal ABI (Linux x86-64)
- **Primitives:**
  - `i8`/`u8`/`bool`: 1 byte, align 1
  - `i16`/`u16`: 2 bytes, align 2
  - `i32`/`u32`/`f32`: 4 bytes, align 4
  - `i64`/`u64`/`isize`/`usize`/`f64`/`ptr`: 8 bytes, align 8
- **Structs:** Natural field alignment, **deterministic declaration order** (no silent reordering). Struct size is rounded up to its max field alignment. Predictable for syscalls, debugging, and binary formats.
- **Slices & `str` (fat pointer):** `{ ptr: u64, len: u64 }` — 16 bytes, align 8. Fits directly in `rax:rdx` return registers on SysV AMD64 ABI.
- **Owned dynamic types (`Vec[T]`, `String`):** `{ ptr: u64, len: u64, cap: u64 }` — 24 bytes, align 8. Allocated explicitly in a `region` or explicit allocator (no hidden global heap).
- **Enums / `Option[T]` / `Result[T, E]`:** Tagged union `{ tag: u64 (or smallest int), payload }` aligned to max(tag_align, payload_align). Niche optimization is deferred until after `v0.5`.

## 2. Generics Strategy: Monomorphization
- Instantiate generic functions and structs per concrete type tuple during lowering (zero runtime boxing, C/Rust speed).
- Deterministic symbol mangling: `<Type>__<Arg1>_<Arg2>__<method>` (e.g. `Vec__i64__push`).
- Keep monomorphized IR cache keyed by `(DefId, Vec<TypeId>)` to avoid duplicate codegen.

## 3. Modules & Imports
- Deterministic file mapping: `import foo.bar` resolves to `foo/bar.zev` relative to project root (or std root for `std.*`).
- **No circular imports** — module graph must be a DAG; report a clear cycle diagnostic if violated.
- Pure Rust `std` only for the bootstrap compiler (no external crates required to build `zev`).

## 4. CLI Interface
```text
zev build <file.zev> [-o <out>] [--release] [--dump-ir] [--dump-asm] [--error-format=human|json]
zev run   <file.zev> [--release] [-- <args...>]
zev check <file.zev> [--error-format=human|json]
zev test  <file.zev> [--error-format=human|json]
```
- Default output binary path for `zev build`: basename without `.zev` (or `-o <out>`).
- `zev run` compiles to a temp ELF64 binary, runs it directly, forwards exit code, and cleans up.

## 5. Stable Diagnostics (Human + AI Agent Friendly)
Every diagnostic has:
- **Stable code** (`Z0xxx` lex/parse, `Z1xxx` type/name, `Z2xxx` ownership/borrow/region, `Z3xxx` codegen/ABI)
- `file`, `line`, `col`, `span: { start, end }`
- Concise `message` and optional actionable `help` hint

With `--error-format=json`, emit one structured JSON object per diagnostic (or JSON array) to `stderr` so AI agents and editors can parse and auto-fix deterministically without scraping prose.

## 6. Explicit v0.x Non-Goals (Do Not Over-Design Early)
Deferred until `v0.1–v0.5` work end-to-end:
- Traits / interfaces / dynamic dispatch
- Closures / lambdas with captures
- Async/await, threads, atomics
- Macros / metaprogramming
- ARM64, macOS Mach-O, Windows PE backends
- Incremental build cache / LSP server
