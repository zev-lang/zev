# Zev Safety Model

> **Status:** `0.2.0-dev` (pre-alpha). Zev aims for explicit, predictable memory safety without `'a` lifetime annotations or a garbage collector, but the checker is not yet sound against all edge cases. Do not treat `0.2.0-dev` as production-audited.

## 1. What Zev Enforces Today

Compile-time safety diagnostics (`zev explain <code>` prints full details):

| Code | Rule |
| :--- | :--- |
| `Z2001` | Cannot assign to an immutable `let` binding. |
| `Z2002` | Cannot store `ref` / `mut` borrows inside structs. |
| `Z2003` | Cannot return a borrow pointing to a local binding. |
| `Z2004` | Aliasing exclusivity across arguments in the same call. |
| `Z2005` | Cannot take a `mut` borrow of an immutable `let` binding. |
| `Z2006` | Region-backed values and `Slice[T]` views cannot escape their `region`. |
| `Z2007` | Sub-word raw pointer ops and volatile MMIO require `unsafe { ... }`. |
| `Z2008` | Stack-scoped capturing closures cannot escape their defining scope. |
| `Z2009` | `sys_thread_spawn` rejects region-backed or raw-pointer args outside `unsafe`. |

Dynamic containers (`Vec[T]`, `StrBuf`) are explicitly allocated inside lexical `region` blocks and freed in O(1) at scope exit — there are no hidden heap allocations.

## 2. The `unsafe` Contract

Inside `unsafe { ... }`, the caller is responsible for:
- Pointer validity, alignment, and bounds.
- Ensuring no data races when passing raw pointers or region memory across threads.
- Upholding `extern "C"` ABI and lifetime contracts across the FFI boundary.
- Validating volatile MMIO addresses and access widths.

## 3. Runtime Behavior

- **Cleanup order:** Pending `defer` blocks run in LIFO order before exiting active `region` scopes on normal exit, explicit `return`, `?` propagation, `break`, and `continue`.
- **Region allocation:** Regions grow via linked chunks (`__zev_region_grow`) and trap on allocation failure rather than returning null silently.
- **Debugging:** Use `--symbols` for DWARF v4 `.debug_line`/`.symtab` and `--trace` for file:line stderr traces on traps.

## 4. Known Soundness Gaps (Pre-Alpha)

We track known gaps openly so users and reviewers know what still needs hardening:

- **`Vec` mutation while `Slice[T]` is live:** Reallocating operations (`push`, `clear`, `pop`) are not yet fully rejected while a `Slice[T]` view derived from that `Vec` is still in scope.
- **Rebinding a borrowed local:** Reassigning a `var` binding while a `ref`/`mut` borrow or `Slice[T]` derived from it is still live needs dedicated checks and regression tests.
- **Aliasing beyond same-call arguments (`Z2004`):** Exclusivity checking currently focuses on arguments within a single call; closure captures and re-entrant outer bindings need broader analysis.
- **Nested `region` escapes:** More negative tests and fuzzing are needed for escapes through generics, `Option`/`Result`, and `match` arms.

If you find a soundness bug or miscompilation, please open an issue with a minimal reproducer (see [issue #2](https://github.com/zev-lang/zev/issues/2) for a great example).
