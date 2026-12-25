---
name: zev-compiler-testing
description: >-
  Testing, verification, and benchmarking workflow for the Zev compiler.
  Covers unit tests per phase, end-to-end compile-to-ELF64 execution tests,
  negative memory-safety rejection tests, and performance benchmarks against
  C and Rust. Load when adding features, fixing bugs, or verifying releases.
---

# Zev Compiler Testing & Verification

Every compiler feature must be verified end-to-end against **real executed native machine code**, not just AST dumps.

## 4-Layer Test Pyramid
1. **Unit tests (per stage):**
   - Lexer token streams & spans
   - Parser AST round-trips & error recovery
   - IR optimization invariants (e.g. constant folding, DCE)
   - x86-64 encoder byte-exact checks for each new opcode helper
2. **End-to-end native execution tests:**
   - Compile `.zev` source → emit ELF64 binary into a temp dir → execute binary directly → assert **exit code** and **stdout/stderr bytes**.
   - Never rely on `cc`, `clang`, or `ld` to run Zev tests.
3. **Negative safety tests (must fail to compile):**
   - Use-after-move
   - Returning `ref`/`mut` to a local
   - Storing a `ref`/`mut` inside a struct
   - Conflicting `mut` + `ref` aliasing in the same call
   - `region` handle escaping its lexical block
   - Uninitialized variable read
   - Type mismatch & arity mismatch
   - Runtime trap tests: integer overflow, slice out-of-bounds, failed `requires` contract
4. **Benchmarks (compare honestly):**
   - Compare emitted native binaries against **C (`-O3 -march=x86-64-v3`)** and **Rust (`--release`, `-C target-cpu=x86-64-v3`)**.
   - Track three metrics:
     1. **Runtime speed** (wall time / ns per op)
     2. **Compile time** (ms from `.zev` to runnable ELF64)
     3. **Binary size** (bytes of standalone executable)
   - Record compiler git rev, CPU flags, and exact commands so results are reproducible.

## Hygiene Rules
- Run `cargo test` after every compiler change.
- For any backend/encoder bug fix, add both:
  - A minimal `.zev` E2E test reproducing the crash/wrong result.
  - A unit test locking down the fixed instruction encoding or fixup math.
- Keep temp test binaries inside `std::env::temp_dir()` and clean them up automatically.
- Never claim a pass without observing the executed binary's actual exit status / output.
