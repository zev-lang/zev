# Zev Compiler Invariants

Hard rules distilled from real bugs in this repository. Before changing a subsystem, check the invariants for that subsystem and keep regression tests green.

## IR Lowering (`src/ir_lower/`)
- **Unwinding order (`#2`, `8814f9e`):** Both explicit `return` and `ExprKind::Try` (`?`) must:
  1. Save the return value(s) into stack slots if any defers are pending.
  2. Call `self.run_defers_from(0)` in LIFO order while regions are still open.
  3. Reload the return value(s) from slots.
  4. Emit `RegionExit` for all active regions in reverse order, then return.
- **Region lifetimes:** Every early exit path (`return`, `?`, `break`, `continue`, fallthrough) must exit the exact regions opened inside that scope.

## IR Optimizer (`src/ir_opt/`)
- **LICM (`7dc46db`):** Compute exact CFG dominators and natural loops before hoisting loop-invariant instructions. Never hoist using approximate predecessor checks.
- **CSE (`94b0d64`):** Preserve cross-block definitions and side-effect barriers; never reuse a value whose definition does not dominate the use.
- **Regalloc / liveness (`94b0d64`):** Preserve liveness across `PrintI64` and call instructions.

## x86-64 Backend (`src/backend/x86_64/`)
- **`div`/`rem` clobbers (`547f5cf`):** Exclude `r9` from caller-saved block allocation when a function contains `div`/`rem`.
- **Pure-leaf `r9`–`r11` / scratch reuse:** Exclude registers already present in `vreg_regs` from `block_caller_regs` and `linear_scan_scratch_reg` (`rdx`/`rsi`) so overlapping VRegs cannot double-allocate the same register (`seed=47936369`).
- **IEEE-754 `FCmp` NaN handling (`96f9564`):** Respect the unordered parity flag (`PF`) in `FCmp` and fused `CondBr` lowering.
- **Cross-block `LoadSlot` forwarding (`150fad4`):** Never skip a cross-block `LoadSlot` in `val_cache` `rax` forwarding.
- **Same-block `LoadSlot` before `StoreSlot`:** Before aliasing a promoted `slot_reg`/`xmm_slot` in `val_cache`, check `self.vreg_disps.contains_key(dst)` so a later `StoreSlot` to the same slot cannot clobber the loaded value (`seed=723173661`).
- **Region emission (`src/backend/x86_64/emit/mem.rs`):** Keep `RegionEnter`, `RegionAlloc`, and `RegionExit` header layout (`[base+0] = prev`, `[base+8] = chunk_size`, cursor at `base + 16`) consistent with `__zev_region_grow` and `__zev_region_free`.

## Safety & Semantic Checks (`src/sema/`)
- **Diagnostic coverage:** Every new `Z20xx` safety check must include both a rejected negative case and an accepted positive case.
- **No silent weakening:** Do not relax `Z2001`–`Z2009` checks to make a benchmark or demo pass; fix the code or use explicit `unsafe { ... }` with a comment explaining the invariant.

## Manifest & CLI (`src/manifest.rs`, `src/main.rs`)
- **SDK enforcement (`ce95a54`):** `[environment] sdk` in `zev.toml` must be checked before `check`, `build`, `run`, `test`, `lock`, and for each dependency inside `resolve_local_lock`.
