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

## 4. CLI Interface (Human + AI-Agent Optimized)
```text
zev new     <dir> [--lib]
zev build   [file.zev] [-o <out>] [--target <triple>] [--link <lib|obj>] [--release] [--dump-ir] [--dump-asm] [--json]
zev run     [file.zev] [--target <triple>] [--link <lib|obj>] [--release] [--json] [-- <args...>]
zev check   [file.zev] [--dump-ir] [--json]
zev test    [file.zev|dir] [--target <triple>] [--release] [--json]
zev fmt     [file.zev] [-w|--write] [--check] [--json]
zev explain <Zxxxx> [--json]
zev doc     [topic|std.<mod>] [--compact|--json]
zev llms    [--full]
zev lsp     (stdio JSON-RPC language server)
zev upgrade | uninstall | --version
```
- **Shorthand:** `--json` is an alias for `--error-format=json` across all commands. Clean `zev check --json` prints `[]` and exits `0`.
- **Consistent exit codes:** `0` ok, `1` compile/test/fmt failure, `2` CLI usage error.
- **Built-in zero-hunt agent docs:** `zev llms` prints a compact (~1–2 KB) syntax/ownership/CLI cheat-sheet embedded directly in the binary; `zev doc std.<mod> --compact` prints only public signatures + 1-line summaries (no prose bloat) so AI agents spend minimal tokens.
- **Default output binary path for `zev build`:** basename without `.zev` (or `-o <out>`).
- `zev run` compiles to a temp native binary, runs it directly, forwards exit code, and cleans up.

## 5. Stable Diagnostics (Human + AI Agent Friendly)
Every diagnostic has:
- **Stable code** (`Z0xxx` lex/parse, `Z1xxx` type/name, `Z2xxx` ownership/borrow/region, `Z3xxx` codegen/ABI)
- **`severity`:** `"error"` or `"warning"` (never omitted in JSON)
- **`file`, `line`, `col`, `span: { start, end }`**
- **`snippet`:** the single offending source line (saves an extra file read for agents)
- **Concise `message`**, optional actionable **`help`** hint
- **Optional `notes`:** secondary spans (e.g. *moved here*, *borrow started here*, *region opened here*) for `Z2xxx` errors
- **Optional `fix`:** machine-applicable edit `{ "file", "span": { "start", "end" }, "replacement" }`

Example JSON payload (`--json`):
```json
[{"severity":"error","code":"Z2004","file":"src/main.zev","line":12,"col":14,"span":{"start":210,"end":213},"snippet":"    print_i64(buf)","message":"use of moved value 'buf'","help":"pass 'ref buf' to borrow instead of moving","notes":[{"file":"src/main.zev","line":10,"col":13,"label":"value moved here"}],"fix":{"file":"src/main.zev","span":{"start":180,"end":183},"replacement":"ref buf"}}]
```
With `--json` / `--error-format=json`, emit structured JSON array to `stderr` so AI agents and editors can parse and patch deterministically without scraping prose.

## 6. Roadmap Boundaries (Do Not Over-Design Early)
Keep **0.x / 1.x** focused on user-space systems safety, speed, `.wasm`, and tooling:
- **2.x+:** Freestanding / bare-metal targets (`no_std`, custom linker scripts, panic handlers, kernel/ZevOS), RISC-V backend.
- **3.x+:** GPU/NPU/accelerator backends, NUMA/heterogeneous scheduling.
- **Avoid:** Mandatory GC, hidden heap allocations, premature syntax proliferation, or splitting Zev into separate safe/systems dialects.
