# Zev Compiler — Agent Guidelines

Zev is a small, zero-dependency systems programming language compiled directly to native machine code and WebAssembly — no LLVM, no C compiler, no libc, and no runtime in compiled outputs.

## Core Principles
1. **Zero external runtime/codegen in outputs:** Compiled binaries are standalone executables emitted directly by this compiler (`linux-x86_64`, `linux-aarch64`, `macos-x86_64`, `macos-aarch64`, `windows-x86_64`, and `wasm32`).
2. **Modern hardware baseline:** On x86-64, target 64-bit `x86-64-v3` (SSE4.2, AVX2, BMI2, POPCNT). Avoid legacy 32-bit, x87, or obsolete compat paths.
3. **Host vs Output:** The bootstrap compiler is written in pure Rust (`cargo`, `std` only — zero external crates). Compiled Zev programs depend on neither Rust nor C.
4. **One obvious way:** Keep syntax, IR, and diagnostics explicit, minimal, and patch-friendly for both humans and AI agents.
5. **No hidden traps:** Never swallow errors, never silently allocate on the heap, and always report real limitations honestly.
6. **Safe by default, explicit `unsafe`:** One unified language. Raw pointers, volatile MMIO, and low-level system primitives live inside explicit `unsafe { ... }` blocks (`Z2007`, `Z2009`).
7. **Clear diagnostics:** Every diagnostic carries a stable `Zxxxx` code, severity, span, source snippet, and actionable fix hints.

## Verification Gate (Required Before Committing)
- Compiler changes: `cargo test`
- IR / lowering / backend / safety changes: build release (`cargo build --release`) and run:
  - `./target/release/zev test tests_zev/`
  - `./target/release/zev test --release tests_zev/`
- Add a focused regression test for every miscompilation or safety bug fixed.
- Stage only task-related files; never commit scratch/local planning files unless asked.

## Key Reference Docs
- `SAFETY.md` — Current compile-time guarantees, `unsafe` contract, and known soundness gaps.
- `docs/invariants.md` — Hard compiler invariants derived from real bug fixes.

## Project Skills (Load On Demand)
- `.agents/skills/zev-lang-design/SKILL.md` — Syntax, types, errors, overflow, attributes.
- `.agents/skills/zev-memory-model/SKILL.md` — Ownership, second-class borrows, `region` arenas, contracts, `unsafe` boundary.
- `.agents/skills/zev-ir-pipeline/SKILL.md` — Compiler phases, Zev IR design, optimization passes.
- `.agents/skills/zev-x86-64-elf/SKILL.md` — Direct x86-64-v3 encoding, ABI, syscalls, ELF64 emission.
- `.agents/skills/zev-abi-and-cli/SKILL.md` — Data layout, monomorphization, modules, CLI flags, JSON diagnostics.
- `.agents/skills/zev-compiler-testing/SKILL.md` — Unit, E2E binary, negative safety, and benchmark testing.
