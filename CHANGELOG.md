# Changelog

## 0.3.0

Pre-alpha release — see Breaking Changes below.

### Breaking Changes

- `std.fs`: renamed `rename_path` → `rename`, `chmod_path` → `chmod`.
- `std.str`: renamed `str_starts_with`/`str_ends_with`/`str_contains`/`str_trim` → `starts_with`/`ends_with`/`contains`/`trim`; removed `str_is_empty` (use `.is_empty()`).
- `std.algo`: removed duplicate `vec_sort` (use `std.sort::sort_i64`).
- `std.path`, `std.json`, `std.url`, `std.toml`: replaced flat getters with `Path`, `JsonObj`, `Url`, and `Toml` structs; consolidated `parse_i64` into `std.str`.

### Features

- **2-word `enum` payloads in `Option[T]` and `Result[T, E]`:** Added `Type::Enum(_)` to `is_option_result_payload()` and `is_triple_ty()` (`src/ast.rs`), updated `lower_triple_expr` (`src/ir_lower/pair/sret_triple.rs`) and `match` arm binding (`src/ir_lower/stmt.rs`), and fixed `infer_expr_type`/`infer_pair_type` for `vec_new`/`vec_get` on enum vectors (`src/ir_lower/stmt.rs`, `src/ir_lower/pair/mod.rs`). Extended `bug_hunt_norm_ty_enum_in_compound_types` to cover `Option[VmOp]` and `Result[VmOp, i64]`.
- **2-word `Slice[T]` elements (`str`, `enum`, `Option`, `Result`) & index method chaining:** Enabled 2-word stride (`<< 4`) slicing, sub-slicing, and bounds-checked indexing for `Slice[T]` (`src/sema/builtins_check.rs`, `src/ir_lower/pair/builtins.rs`), plus `vec_get`/`vec_pop` in `Checker::peek_recv_type` so `s[0].eq(...)` and `v[i].method()` work directly. Added regression test `bug_hunt_slice_enum_and_str`.
- **`Vec[Struct]` & `Slice[Struct]` (arbitrary N-word element stride):** Added `vec_struct_words`, `emit_mul_words`, and `emit_div_words` (`src/ir_lower/builtins_vec.rs`), enabled `Type::Struct(_)` in `Vec[T]`, `Vec[T].from`, and `Slice[T]` (`src/sema/builtins_check.rs`, `src/ir_lower/pair/builtins.rs`), added `vec_get`/`vec_pop`/`pop` struct lowering (including bounds-checked `Slice[Struct]` indexing) in `lower_sret_into` (`src/ir_lower/pair/sret_triple.rs`), and generalized `Stmt::Let` struct-call detection via `infer_expr_type` (`src/ir_lower/stmt.rs`). Refactored `std/csv.zev` to use `Vec[Field]` and `std/regex.zev` to use `Vec[State]` + `Frag` (eliminating 5 parallel NFA vectors and `out_pair`). Extended `bug_hunt_vec_struct` to cover `Slice[Item]` and `Vec[Item].from`.
- **Wrapping 32-bit helpers in `std.bits`:** Added `wrap_add_u32`, `wrap_sub_u32`, `wrap_mul_u32`, `rotl32`, and `rotr32` with unit tests (`test_std_bits_u32`).
- **`std.sha256`:** Added pure-Zev FIPS 180-4 SHA-256 (`sha256_bytes`, `sha256_str`) with empty-string and `"abc"` test vectors (`test_std_sha256_vectors`).
- **Uniform `str` / `StrBuf` dot-methods:** Added `str.slice(start, end)`, `str.eq(other)`, `StrBuf.is_empty()`, and enabled dot-method chaining on call results returning `str`, `StrBuf`, `Vec`, or `Slice` (e.g. `b.as_str().len()`, `sbuf_as_str(ref b).slice(1, 4)`). Added `str_trim` and `str_parse_i64` to `std.str`. Added regression test `bug_hunt_str_and_sbuf_dot_methods` and unit test `test_std_str_trim_and_parse_i64`.
- **`struct + impl` `std.csv`, `std.regex`, and `std.time`:** Promoted `packages/csv` and `packages/regex` into idiomatic `struct + impl` modules (`Csv`, `Regex`, `Match`) and added `Date` to `std/time.zev` (`test_std_csv`, `test_std_regex`, `test_std_time` passing).
- **Idiomatic `struct + impl` additions across `std/`:** Added `Split` and `Lines` iterators (`std/str.zev`), refactored `std/path.zev` (`Path`) and `std/json.zev` (`JsonObj`) to remove duplicate flat wrappers, and added `unwrap_or` support in `Checker::peek_recv_type` so `unwrap_or(sp.next(), "").eq("a")` chains cleanly (`std/` suite: `32 passed; 0 failed`).
- **`std/` canonical cleanup & `std.regex` buffer reuse:** Replaced legacy `str_eq`/`str_slice`/`sbuf_as_str` calls with `.eq()`/`.slice()`/`.as_str()` and removed redundant `byte_at() as i64` casts across `std/`; reused `std.char` helpers in `std/str.zev` and `std/regex.zev`; hoisted NFA scratch buffers (`cur`, `nxt`, `seen`, `work`, `gen_box`) outside the `start` loop in `Regex.find_from` (`O(text_len)` → `O(1)` allocations per match).
- **Zero-copy `Url` & `Toml` structs and single `parse_i64`:** Refactored `std/url.zev` (`Url.parse(raw) -> Option[Url]`), `std/toml.zev` (`Toml.new(raw)` with `get_str`/`get_bool -> Option[...]`), consolidated `parse_i64(s: str) -> Result[i64, i64]` into `std/str.zev` (removing duplicates from `std/char.zev` and `std/url.zev`), and fixed `lower_sret_into` for inline `StructInit` inside `Some`/`Ok`/`Err` with multi-word fields (`std/`: `32/32`, `e2e_opt_and_selfhost`: `25/25`).
- **`std.bigint`:** Added pure-Zev base-`10^9` unsigned big integer helpers (`bigint_mul_u32`, `bigint_add_u32`, `bigint_mul`, `bigint_format_dec`) with `2^64`, `20!`, and `2^64 * (2^64 + 1)` tests (`test_std_bigint` passing).
- **Rvalue/chained `impl` method resolution & `sret` struct fixes:**
  - Added `Checker::peek_recv_type` (`src/sema/checker.rs`) and reused it in `sema/expr.rs` and `sema/builtins_check.rs` so `Regex.new("...").is_match(...)` and `m.slice_of(text).eq(...)` typecheck cleanly.
  - Resolved mangled `Type__method` targets in `infer_expr_type`, `infer_pair_type`, `lower_sret_into`, and `lower_triple_expr`, reusing `lower_call_args`.
  - Fixed `lower_sret_into` for `ExprKind::StructInit` so 2-word fields (`str`, `enum`, `Slice`) store both words instead of truncating to 1 word.
  - Handled rvalue `Type::Struct(_)` arguments in `lower_call_args` via temp `sret` slot so constructor calls pass cleanly by value.
- **`Map[K, V].with_cap` & `Set[T].with_cap` sugar (`a98c472`):** Added parser desugaring in `src/parser/expr.rs` for `Map[K, V].with_cap(r, cap)` and `Set[T].with_cap(r, cap)` (with optional explicit default arguments for non-primitive types), replacing manual struct-literal initialization in `std/map.zev` and `std/set.zev`.
- **`fn main() -> Result[i64, i64]`:** Allowed `main` to return `Result[i64, i64]` (`src/sema/mod.rs`) by lowering the user's `main` to `__zev_user_main` and generating a synthetic `main() -> i64` wrapper (`src/ir_lower/mod.rs`) returning the `Ok` value or the `Err` code (clamping `Err(0)` to `1`). Enables direct `?` propagation in `main`. Added `e2e_main_returning_result` in `tests/e2e_core.rs`.
- **`std.fs` `ErrorKind`, `error_kind`, `error_msg`, and normalized names (`075956b`):** Added the `ErrorKind` enum plus `error_kind(errno: i64) -> ErrorKind` and `error_msg(errno: i64) -> str` to `std/fs.zev`, and renamed `rename_path` -> `rename` and `chmod_path` -> `chmod`. (Note: `eprintln(...)` was already available as a builtin alongside `println(...)`.)
- **UFCS `impl`-method priority & `std.str` cleanup (`528f7e4`):** Changed UFCS resolution in `src/sema/expr.rs` and `src/ir_lower/expr.rs` (`resolve_call_target`) to prefer `Type__method` over free functions of the same name. Renamed `str_starts_with`/`str_ends_with`/`str_contains`/`str_trim` to `starts_with`/`ends_with`/`contains`/`trim` (and removed unused `str_is_empty`).
- **`std.algo` / `std.sort` deduplication (`fbc812f`):** Removed duplicate insertion-sort `vec_sort` from `std/algo.zev` in favor of `std.sort::sort_i64` (updated `test_std_algo` and the `e2e_opt_and_selfhost` fixture).
- **`std.json` `JsonWriter` (`5318d37`):** Added `JsonWriter` (`new`, `begin`, `end`, `kv_str`, `kv_i64`, `kv_bool`) with automatic comma tracking (keeping `json_push_*`/`json_kv_*` compatible with `packages/http`).
- **`ValueRepr` refactor in `ir_lower` (`f0162b8`, `f824019`):** Added `ValueRepr` (`Scalar`, `Pair`, `Triple`, `Sret(u32)`), `value_repr`, `slot_addr_or_load`, `emit_store_words`, and `store_expr_into_slot` in `src/ir_lower/mod.rs`, plus `unwind_with_regs` in `src/ir_lower/stmt.rs`. Simplified `Stmt::Let`, `Stmt::Assign`, `lower_field_addr`, `emit_try_err_return`, and `Stmt::Return` (net `-120+` lines across `ir_lower/`).
- **Parser dedup & dead-code cleanup (`a1c4c11`):** Merged `Map.with_cap`/`Set.with_cap` sugar into `parse_hash_with_cap` (`src/parser/expr.rs`, `-56` lines), removed unused `cache_dir()` (`src/cache.rs`), and dropped 4 stale `#[allow(dead_code)]` attributes (`src/sema/mod.rs`, `src/diag.rs`).
- **Embedded `zev llms` reference sync (`a0151d4`):** Documented `fn main() -> Result[i64, i64]`, `ErrorKind`/`error_kind`/`error_msg`, `Map`/`Set.with_cap`, `JsonWriter`, `str` UFCS (`trim`, `starts_with`, `ends_with`, `contains`), and `impl`-method UFCS priority in `src/diag.rs`.
- **ASCII char literals & actionable `Z1004` hints (`f1bede9`):** Added `'a'`, `'\n'`, `'\r'`, `'\t'`, `'\\'`, `'\''`, `'"'`, `'\0'`, and `'\xHH'` literals in `src/lexer.rs` (lexing to `TokenKind::Int(byte as i64)` so they work in `match`, comparisons, and `push_byte`). Added `unknown_fn_help` (`help:` hints in human and `--json` diagnostics) for renamed/legacy helpers (`src/sema/expr.rs`). Added `e2e_char_literals_and_match` and `z1004_help_hints_for_renamed_helpers` (`tests/e2e_core.rs`).
- **Nested JSON & `Regex.find_all` (`c428f81`):** Made `json_find_value_pos` nesting-aware in `std/json.zev`, added `JsonObj.get_obj`, `JsonObj.get_array`, and zero-copy `JsonArray` (`new`, `len`, `get_raw`, `get_str`, `get_i64`, `get_obj`). Added `Regex.find_all(text, out: mut Vec[Match]) -> i64` in `std/regex.zev`.
- **Adversarial nested `region` escape tests (`1e07cf6`):** Added 4 tests in `tests/suite_adversarial_safety.rs` confirming `Z2006` catches escapes via `Option`, `Result`, `Slice`, and `StrBuf.as_str()` returns.
- **x86-64 `StoreIdx` `rax` forwarding (`eb04693`):** Added `Inst::StoreIdx` to `is_used_only_next` (`src/backend/x86_64/emit/mod.rs`), eliminating 500M stack spill/reloads in `lists.zev` (`1277.1 ms` → `680.8 ms`, `1.88×` faster; `vecsum` `64.0 ms` vs C `64.4 ms`; `200/200` diff-fuzz matched `gcc`).

### Fixes

- **Full struct copy on `Stmt::Assign` for `Var` targets (`2b6c02b`):** Fixed `date = d` in `src/ir_lower/stmt.rs` to copy all struct words via `lower_sret_into` (instead of a single-word `StoreSlot`), fixing the `Date.parse` + match-arm assignment bug. Added regression assertions to `test_std_time` (`std/time.zev`).
- **Method calls on index expressions (`475676b`):** Restricted `[...].member` generic-arg parsing in `src/parser/expr.rs` (`looks_like_generic_args`) to ASCII-uppercase type names so `xs[i].method()` and `xs[i].field` parse as index postfix access. Added `test_index_method_call` (`tests/e2e_derive_and_collections.rs`).
- **Rvalue struct materialization in `lower_field_addr` (`1892d78`):** Materialized rvalue `Type::Struct` expressions into a temporary stack slot in `src/ir_lower/place.rs` so field reads like `tasks[1].id` and `tasks[1].title` work on `Vec[Struct]` and `Slice[Struct]`.
- **`?` payload preservation for `str`, `Slice`, and `struct` (`#3`, `a449f3f`):** Added a unified `emit_try_err_return` helper covering `sret`, `Triple`, and `Pair` enclosing return types (with LIFO `defer` and `RegionExit` unwinding), handled `Triple` and `sret` `ExprKind::Try` in `Stmt::Let`, and added `ExprKind::Try` support to `infer_pair_type`, `lower_pair_expr`, and `lower_triple_expr` (so `return Some(get()?)` and `str_len(get()?)` also preserve string payloads). Added regression tests in `tests/suite_bug_hunt.rs`.
- **Dot-method sugar on `?`:** Resolved receiver types for `ExprKind::Try` in `src/sema/builtins_check.rs` so expressions like `get_res_str(ok)?.len()` typecheck cleanly.
- **Recursive enum normalization in `sema` & `ir_lower`:** Updated `Checker::norm_ty` (`src/sema/checker.rs`) and added `norm_enum_ty` (`src/ir_lower/mod.rs`) to recurse into `Vec[T]`, `Slice[T]`, `Option[T]`, `Result[T, E]`, and `Fn(...)` types so `ref Vec[MyEnum]` and `mut Vec[MyEnum]` typecheck and lower as 2-word pair elements (preventing single-word `VecPush` corruption and bounds traps). Added regression test `bug_hunt_norm_ty_enum_in_compound_types` in `tests/suite_bug_hunt.rs`.

## 0.2.0

Pre-alpha release — expect breaking changes before `1.0`.

### Safety & Correctness

- **`defer` unwinding on `?` propagation (`#2`, `8814f9e`):** `ExprKind::Try` now saves `(tag, val)` into slots, runs pending `defer` blocks in LIFO order, reloads them, and then exits active regions — matching explicit `return`.
- **`Vec` / `Slice` borrow exclusivity (`a339024`, `f792af8`):** Rejects `push`, `pop`, and `clear` (both method and free-function forms) and reassigning a `Vec` while a derived `Slice[T]` or sub-slice is live (`Z2004`).
- **`Option` / `Result` region escapes (`f792af8`):** Propagates `expr_region_origin` through `Some`, `Ok`, and `Err` (`Z2006`).
- **x86-64 pure-leaf register double-allocation (`3ffe895`):** Excludes registers already held in `vreg_regs` from caller-saved block allocation (`r9`–`r11`) and scratch reuse (`rdx`/`rsi`) (`seed=47936369`: `84` vs `gcc 182`).
- **x86-64 `LoadSlot` `val_cache` aliasing (`8e55a3a`):** Checks `vreg_disps.contains_key(dst)` before aliasing a promoted `slot_reg` or `xmm_slot`, preventing a later `StoreSlot` in the same block from clobbering the loaded value (`seed=723173661`: `6` vs `gcc -447`).

### Verification & Tooling

- **Structural IR verifier (`32d9fa5`):** Added `src/ir/verify.rs` (`verify_ir` / `verify_func`) running after `ir_opt` under `#[cfg(debug_assertions)]`.
- **Differential fuzzer (`3ffe895`):** Added `scripts/diff_fuzz.py` comparing Zev (debug and `--release`) against `gcc -O2 -fwrapv` (`550/550` cases matched across seeds `1` and `99`).
- **Regression tests:** Added `tests/suite_bug_hunt.rs` and `tests_zev/bug_hunt_edge_cases.zev` (plus slice-borrow regression tests in `tests/suite_adversarial_safety.rs`).
- **Manifest SDK enforcement (`ce95a54`):** Enforces `[environment] sdk` in `zev.toml` across `check`, `build`, `run`, `test`, `lock`, and `resolve_local_lock`.

### Performance

- **Cached region `end_ptr` (`5240709`):** Expanded region state slot from `[base_ptr, cursor_ptr]` to `[base_ptr, cursor_ptr, end_ptr]`, eliminating the `[base+8]` dereference on `RegionAlloc` and `VecNew` fast paths.
- **Single-call-site leaf inlining (`23f36ae`):** Inlines non-exported leaf functions with exactly 1 call site up to `20 blocks / 180 insts` (callee removed by `prune_dead_functions`).
- **5-round pinned core 15 measurements after both changes:**
  - `lru cache`: `232.0 ms` → `211.3 ms` (`-8.9%`)
  - `sha256`: `273.5 ms` → `255.0 ms` (`-6.8%`)
  - `trees`: `236.6 ms` → `219.3 ms` (`-7.3%`)
  - `floyd`: `306.2 ms` → `286.2 ms` (`-6.5%`)

### Docs & Benchmarks

- **Honest docs (`c420ed2`):** Added `SAFETY.md` and `docs/invariants.md`, tightened `AGENTS.md` with a required verification gate, and focused `README.md` on Zev's own design.
- **Benchmark fairness (`1daf65b`, `4bed55a`):** Updated `trees` across the harness to use the same flat SoA index-pool algorithm, updated `zig/lists.zig` to reuse an `ArenaAllocator`, and refreshed `benchmarks/results.json` (`72/72` SHA-256 outputs verified).

### Verification Summary

- `cargo test`: all suites passing (with `verify_ir` active)
- `zev test tests_zev/ --no-cache`: `69 passed; 0 failed` (debug and `--release`)
- `scripts/diff_fuzz.py`: `550/550` matched `gcc -O2 -fwrapv`
