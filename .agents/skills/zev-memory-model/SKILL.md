---
name: zev-memory-model
description: >-
  Zev's memory safety model: single ownership, Copy POD types, second-class
  scoped borrows (no lifetime annotations), explicit call-site mut/move,
  lexical region bump arenas, gated unsafe/sys boundary, and lightweight
  contracts. Load when implementing semantic analysis, ownership checking,
  region checking, or Zev stdlib APIs.
---

# Zev Memory Model

Zev delivers **memory safety with zero GC and zero `'a` lifetime annotations** — avoiding both C's UB, Rust's lifetime solver complexity, Blood's fragile origin-inference gaps, and Rattle's mandatory theorem-proving overhead.

## The Five Core Rules

### 1. Single Ownership (Move by Default)
- Every non-`Copy` value has **exactly one owner** at any program point.
- Assigning or moving a non-`Copy` value invalidates the previous binding at compile time (definite use-after-move error).
- Small Plain-Old-Data (POD) types (`i8..i64`, `u8..u64`, `usize`, `isize`, `f32`, `f64`, `bool`, and structs containing only `Copy` fields with no drop hook) are `Copy` and duplicate cheaply in registers.
- Owners deterministically drop resources on scope exit (reverse declaration order).

### 2. Second-Class (Scoped) Borrows — Zero `'a` Lifetimes
- Functions accept borrowed parameters as `ref T` (shared read) or `mut T` (exclusive write).
- **Hard structural invariants (enforced trivially at type-check time):**
  1. References **cannot be stored in structs or enums** (no escaping pointers into graphs).
  2. References **cannot be returned from functions** pointing to locals (only owned values, `Copy` values, or region-allocated handles with an outer region parameter).
  3. **Aliasing rule (exclusivity):** While a `mut x` borrow is active in a call/block, no other `ref x` or `mut x` borrow of `x` (or overlapping field) is permitted.
- Result: **zero `'a`, `'b`, `'static` syntax** and an airtight, simple checker with zero inference gaps.

### 3. Call-Site Borrow Modifiers (Human + AI Clarity)
- **Read-only `ref` is implicit:** `distance(p, q)` or `vec_len(v)` (explicit `ref p` is still accepted).
- **Exclusive `mut` on regular function calls is explicit:** `scale(mut p, 2.0)`.
- **Method calls on `var` / `mut` receivers allow direct `v.push(x)` / `rc.scale(2)`:** compiler auto-borrows `mut` strictly for `var` bindings or `mut` parameters — calling a `mut self` method on an immutable `let` binding is a compile-time **`Z2005`** error (with `note` + `let` → `var` `fix`).
- **Ownership transfer is explicit:** `consume(move buf)`.

Both humans and AI agents can trust that a `let` binding is never mutated, while keeping everyday method calls (`v.push(x)`, `rc.scale(2)`) clean and ergonomic.

### 4. First-Class Lexical `region` Arenas
For dynamic graphs, trees, ASTs, string building, and batch allocations:
```zev
fn build_count(n: i64) -> i64 {
    region arena {
        var list = Vec[i64].new(in: arena)
        for i in 0..n {
            list.push(i * 2)
        }
        return list.len()
    } // arena bulk-freed in O(1) via munmap/reset
}
```
- Backed by `mmap` bump allocation — O(1) alloc, O(1) bulk free, zero fragmentation, cache-local.
- **Region escape rule:** A value allocated in `region r` carries region tag `r` statically. It may be returned/stored only within scope `r` or strictly inside nested sub-regions; escaping `r` is a compile-time error.

### 5. Gated `unsafe`, Effects & Lightweight Contracts
- **Philosophy (Option A — Safe by default, minimal `unsafe`):** One unified language, never a split dialect. Normal application code is **100% memory safe** — no raw pointers, no unchecked dereferences.
- Low-level hardware/systems primitives (raw pointers, pointer arithmetic, explicit alignment, `repr(C)` / packed layouts, volatile reads/writes, inline assembly, custom allocators, raw memory ordering) live strictly inside audited `std.sys` or explicit `unsafe { ... }` blocks with documented safety invariants.
- **No viral effect coloring:** Unlike Blood's `needs Fs, Net` annotations on every function signature, Zev keeps OS/I/O access inside `std.sys` and passes explicit capability structs where mocking or deterministic testing is needed.
- **No hidden global heap allocation:** Dynamic types (`Vec[T]`, `String`) always take an explicit `region` or allocator handle.
- Optional `requires` / `ensures` contracts:
  - Discharged statically when simple constant/range propagation proves them.
  - Otherwise emitted as configurable runtime trap checks in safe builds (never silently ignored).
  - Unlike Rattle, users are **never blocked** by writing manual mathematical proofs for ordinary code.

## Formal Soundness Requirements
To make Zev's core guarantees trustworthy, the compiler must enforce and adversarially test:
- Unique ownership with definite use-after-move & double-free prevention.
- Shared `ref T` / exclusive `mut T` aliasing rules (including overlapping struct fields).
- Lexical `region` escape analysis across assignments, returns, and nested regions.
- Compile-time data-race prevention across threads/tasks.
- Explicit move semantics and zero uninitialized reads on all CFG paths.

## Anti-Patterns to Reject in Sema
- Returning a `ref` or `mut` to a local variable.
- Passing `mut x` and `ref x` (or two `mut x`) to the same call simultaneously.
- Reading or borrowing a binding after `move x` without re-initializing it.
- Storing a `region r` handle into an outer variable or returning it outside `r`.
- Using any uninitialized variable on any control-flow path.
