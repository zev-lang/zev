---
name: zev-ir-pipeline
description: >-
  Architecture of the Zev compiler pipeline from source text to Zev IR and
  optimization passes, keeping frontend cleanly decoupled from native machine
  code backends. Load when creating or modifying compiler modules, AST nodes,
  type checker, IR, or optimizations.
---

# Zev Compiler Pipeline & IR Architecture

Keep every stage small, pure, testable in isolation, and cleanly decoupled so adding ARM64 / PE / Mach-O later never touches the frontend.

## Stage Flow
```text
source (.zev)
  → 1. Lexer        (src/lexer.rs)     → Vec<Token> with Span
  → 2. Parser       (src/parser.rs)    → Ast (Program)
  → 3. Sema/Safety  (src/sema.rs)      → TypedAst (types, ownership, borrows, regions)
  → 4. IR Lowering  (src/ir_lower.rs)  → IrModule (typed 3-address / SSA-like IR)
  → 5. IR Opts      (src/ir_opt.rs)    → Optimized IrModule
  → 6. Codegen      (src/backend/...)  → Machine code bytes (x86-64-v3)
  → 7. Emitter      (src/elf.rs)       → Standalone ELF64 executable (+x)
```

## Module Hygiene Rules
- **No backend types in frontend:** `lexer`, `parser`, `ast`, `sema`, `ir` must never import x86-64 registers, opcodes, or ELF constants.
- **Deterministic errors:** Every stage returns `Result<Output, Vec<Diagnostic>>` with `Span`, message, and optional help note.
- **Zero hidden global state:** Pass explicit context structs (arenas, string interners, target config).
- **Minimal dependencies:** Prefer Rust `std` only for the bootstrap compiler — fast builds, total control, easy future self-hosting in Zev.

## Zev IR Design (Keep It Tight)
- **Typed virtual registers (`v0, v1, ...`)** with explicit types: `I8`, `I16`, `I32`, `I64`, `U8..U64`, `F32`, `F64`, `Bool`, `Ptr`, `Void`.
- **Basic blocks (`bb0, bb1, ...`)** terminated by exactly one terminator:
  - `Ret(Option<Val>)`
  - `Br(BlockId)`
  - `CondBr { cond, then_bb, else_bb }`
  - `Trap(TrapKind)` (overflow, bounds check, contract fail)
- **Core instructions:**
  - `ConstInt`, `ConstFloat`, `ConstBytes`
  - `Add`, `Sub`, `Mul`, `Div`, `Rem` (with `Check` vs `Wrap` flag)
  - `And`, `Or`, `Xor`, `Shl`, `Shr`
  - `Cmp(Op, lhs, rhs)`
  - `Alloca(size, align)`, `Load(ptr, ty)`, `Store(ptr, val, ty)`
  - `Call { func, args, ret_ty }`
  - `Syscall { num, args }` (lowered from `std.sys`)
  - `RegionEnter`, `RegionAlloc`, `RegionReset` (bulk bump arena ops)
- **IR text printer (`--dump-ir`):** Always keep a readable IR dump flag so humans and AI agents can inspect generated IR directly before debugging machine code.

## High-Value Early Optimizations (Beat Naive Backends)
1. **Constant folding & propagation** (fold arithmetic, dead branches).
2. **Dead code / unreachable block elimination** (prune unused functions & blocks).
3. **Range / bounds / overflow check elimination** (drop redundant traps in counted loops).
4. **Peephole cleanups** (strength reduction: `* 2^k` → `<< k`, remove redundant moves/stores).
5. **Simple inlining** for tiny/leaf/`@inline` functions.

## Incremental Vertical Slices
Always keep `cargo test` green and an executable end-to-end path working:
1. `v0.1`: `fn main() -> i64 { return 42 }` → native ELF64 exits `42`.
2. `v0.2`: `let`/`var`, integer arithmetic, comparisons, `if`/`else`, `while`.
3. `v0.3`: Functions, calls, recursion, `ref`/`mut` second-class borrows.
4. `v0.4`: Structs, slices, bounds checks, `syscall` (`write`, `mmap`, `munmap`).
5. `v0.5`: Lexical `region` arenas, `Option`/`Result` + `?`, generics `[T]`.
