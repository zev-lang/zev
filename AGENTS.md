# Zev Compiler — Agent Guidelines

Zev is a memory-safe, high-performance systems programming language that **compiles directly to native machine code** — no C compiler, no LLVM/clang, no libc, and no Rust runtime in compiled outputs.

## Competitive Positioning
| Language | Strength | Gap Zev Targets |
|---|---|---|
| **C** | Simple, raw speed | Zero memory safety, UB, external toolchain |
| **Rust** | Memory safety + LLVM speed | Complex `'a` lifetimes, slow compiles, heavy LLVM dep |
| **Rattle** | Verified self-hosted x86-64 backend | Mandatory theorem proving slows day-to-day dev |
| **Blood** | No-lifetime ownership, effects, AI ergonomics | Pre-alpha ownership gaps, contract traps |
| **Zev** | Direct native code (`x86-64-v3`), zero deps, second-class borrows + `region` arenas, uniform AI-friendly syntax | Pragmatic safety & speed without `'a` lifetimes or heavy proof walls |

## Non-Negotiable Rules
1. **Zero external runtime/codegen in Zev outputs:** Compiled binaries are standalone executables emitted directly by this compiler (starting with Linux x86-64 ELF64 + direct syscalls).
2. **Modern hardware baseline only:** Target 64-bit `x86-64-v3` (SSE4.2, AVX2, BMI2, POPCNT). No legacy 32-bit, x87, or obsolete compat paths.
3. **Host vs Output:** This bootstrap compiler is written in Rust (`cargo`, `std` only — zero external crates); compiled Zev programs depend on neither Rust nor C.
4. **One obvious way:** Keep syntax, IR, and diagnostics explicit, minimal, and patch-friendly for both humans and AI agents.
5. **No hidden traps:** Never swallow errors, never allow dangling borrows or uninitialized reads, never silently allocate on the heap.
6. **Safe by default, minimal `unsafe` (Option A):** One unified language — do **not** split Zev into two dialects. All low-level operations (raw pointers, pointer arithmetic, `repr(C)`/packed, volatile MMIO, inline asm, custom allocators) live inside explicit, audited `unsafe { ... }` blocks with documented invariants.
7. **AI-native CLI & diagnostics:** Every diagnostic carries a stable `Zxxxx` code, `severity`, exact `file`/`line`/`col`/`span`, single-line source `snippet`, optional secondary `notes`, and optional machine-applicable `fix`. The CLI ships `--json` shorthands and zero-token-waste built-in docs (`zev explain`, `zev doc --compact`, `zev llms`) so humans and agents never hunt external docs.

## Project Skills (Load On Demand)
- `.agents/skills/zev-lang-design/SKILL.md` — Locked-in syntax, types, errors, overflow, attributes.
- `.agents/skills/zev-memory-model/SKILL.md` — Ownership, second-class borrows, `region` arenas, effects, contracts, `unsafe` boundary.
- `.agents/skills/zev-ir-pipeline/SKILL.md` — Compiler phases, Zev IR design, optimization passes.
- `.agents/skills/zev-x86-64-elf/SKILL.md` — Direct x86-64-v3 encoding, ABI, syscalls, ELF64 emission.
- `.agents/skills/zev-abi-and-cli/SKILL.md` — Data layout, monomorphization, modules, CLI flags, JSON diagnostics, v0.x non-goals.
- `.agents/skills/zev-compiler-testing/SKILL.md` — Unit, E2E binary, negative safety, and benchmark testing.
