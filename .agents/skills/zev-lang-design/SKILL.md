---
name: zev-lang-design
description: >-
  Canonical specification of the Zev programming language syntax, type system,
  generics, error handling, integer overflow rules, and attributes. Load when
  designing, parsing, type-checking, documenting, or generating Zev code.
---

# Zev Language Design Specification

Every syntax choice in Zev optimizes for **unambiguous parsing (LL(1))**, **clean diffs**, **high human readability**, and **first-pass accuracy for AI agents**.

## Core Syntax Rules
1. **Braces `{}` for blocks** — never whitespace indentation (prevents patching/generation corruption).
2. **No mandatory semicolons** — newline terminates statements (optional `;` allowed only as single-line separator if ever needed, never canonical).
3. **`name: Type` everywhere** — consistent in `let`/`var`, function parameters, struct fields, and generic bounds.
4. **Explicit mutability** — `let` is immutable binding, `var` is mutable binding.
5. **Square-bracket generics `Vec[T]`** — eliminates `<` vs comparison parsing ambiguity completely.
6. **One canonical form** — one way to declare functions, structs, enums, loops, matches, and imports.
7. **No `null`, no exceptions, no implicit large copies, no hidden heap allocation.**

## Primitive & Built-in Types
- Signed integers: `i8`, `i16`, `i32`, `i64` (default integer literal type when unconstrained: `i64`)
- Unsigned integers: `u8`, `u16`, `u32`, `u64`
- Pointer-sized: `usize`, `isize`
- Floating-point (IEEE-754 SSE/AVX): `f32`, `f64`
- Other primitives: `bool`, `u8` (byte), `()` (unit)
- Views / slices: `slice[T]` (fat pointer: `{ ptr, len }`), `str` (immutable UTF-8 byte slice)
- Sum types: `Option[T]` (`Some(T)` | `None`), `Result[T, E]` (`Ok(T)` | `Err(E)`)

## Overflow & Arithmetic Rules
- Standard integer operators (`+`, `-`, `*`) **check overflow and trap** by default in safe code.
- Explicit wrapping/saturating methods are always available for hot loops and bit math:
  - `.wrap_add(b)`, `.wrap_sub(b)`, `.wrap_mul(b)`
  - `.sat_add(b)`, `.sat_sub(b)`, `.sat_mul(b)`
- Compiler range analysis eliminates overflow checks when proven impossible (e.g. bounded loop counters).

## Error Handling
- No exceptions, no hidden unwinding.
- Fallible functions return `Result[T, E]`.
- `?` postfix operator propagates `Err(e)` early to the caller.
- Optional explicit contracts (`requires`, `ensures`) attach lightweight preconditions/postconditions without forcing full theorem proofs.

## Attributes
- `@entry` — marks program entry point (or default `fn main() -> i64`).
- `@test` — marks inline unit test function run by compiler test mode.
- `@derive(Eq, Hash, Show)` — generates `Struct__method` and `TraitImpl` entries for structs.
- `@inline` / `@noinline` — optimizer hints.
- `@syscall` — restricted to audited `std.sys` for direct OS calls.

## Module Visibility
- Items (`fn`, `struct`, `enum`, `trait`, `extern fn`) and struct fields are **private by default**.
- Mark exported APIs with `pub`; accessing a private item or field from another module is rejected with **`Z1013`**.
- Methods inside `impl Trait for Type` automatically inherit the visibility of their `Trait` (matching Rust).

## Canonical Example
```zev
struct Point {
    x: f64
    y: f64
}

fn distance_sq(a: ref Point, b: ref Point) -> f64 {
    let dx = a.x - b.x
    let dy = a.y - b.y
    return dx * dx + dy * dy
}

fn scale(p: mut Point, factor: f64) {
    p.x *= factor
    p.y *= factor
}

fn divide(a: i64, b: i64) -> Result[i64, str]
    requires b != 0
{
    return Ok(a / b)
}

fn main() -> i64 {
    var p = Point { x: 3.0, y: 4.0 }
    let origin = Point { x: 0.0, y: 0.0 }
    scale(mut p, 2.0)

    let d = distance_sq(ref p, ref origin)
    if d > 50.0 {
        return 0
    }
    return 1
}
```

## Grammar Checklist for Lexer & Parser
- Keywords: `pub`, `fn`, `let`, `var`, `struct`, `enum`, `trait`, `impl`, `if`, `else`, `while`, `for`, `in`, `match`, `return`, `break`, `continue`, `region`, `ref`, `mut`, `move`, `requires`, `ensures`, `unsafe`, `import`, `extern`, `as`, `true`, `false`
- Operators: `+`, `-`, `*`, `/`, `%`, `&`, `|`, `^`, `<<`, `>>`, `~` (bitwise NOT), `+=`, `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=`, `<<=`, `>>=`, `==`, `!=`, `<`, `<=`, `>`, `>=`, `&&`, `||`, `!`, `?`
- Indexing: `v[i]`, `v[i] = x`, `v[i] op= x` (desugars to `vec_get`/`vec_set`)
- Explicit `return` statements (no implicit last-expression returns — keeps diffs and AI generation unambiguous).
- Methods & static traits: `impl Type { ... }`, `impl[T: Trait] Type[T] { ... }`, and `impl Trait for Type { ... }` lowered to `Type__method` (with generic `impl` monomorphization), `ref self` / `mut self` / `self` receiver shorthand + `Self` alias, user-defined associated functions (`Type.fn(...)`), and generic bounds `[T: Trait]` (no `dyn Trait` / vtables).
- Built-in dot methods: `Vec[T]` (`.len()`, `.cap()`, `.is_empty()`, `.push()`, `.pop()`, `.clear()`, `.first()`, `.last()`, `.get(i)`), `StrBuf` (`.len()`, `.clear()`, `.as_str()`, `.push_str()`, `.push_byte()`), `str` (`.len()`, `.is_empty()`, `.byte_at(i)`).
- Comments: `//` line comments, `/* ... */` nestable block comments
- Every AST node carries a `Span { start: u32, end: u32 }` for clear, source-accurate diagnostics.
- Parse errors must include exact line/column, expected token, found token, and a concise fix hint.

## Sum Types & Pattern Matching
- `Option[T]` and `Result[T, E]` support:
  - 1-word scalar payloads (`rax:rdx` / `x0:x1`, `IrType::Pair`)
  - `str` payloads (`rax:rdx:rcx` / `x0:x1:x2`, `IrType::Triple`)
  - `Struct` payloads (caller-allocated `sret` hidden first pointer param, works uniformly across all 5 targets)
- Native exhaustive matching uses qualified variants: `Option.Some(v)`, `Option.None`, `Result.Ok(v)`, `Result.Err(e)`.
- Nested `Option[Option[T]]` is currently rejected with `Z0103`.

## Competitive Positioning & Future Design Notes (vs. Blood / Rust)
Blood (`https://blood-lang.org/`, early pre-alpha) targets *"Rust without lifetimes + typed effects + large stdlib (via LLVM `--release`)"*.

**Zev's core moat (do NOT compromise):**
- **Zero external compiler dependencies** (`std`-only Rust, no LLVM) and **standalone tiny native binaries** (~4–25 KB, no libc required for pure Zev).
- **Direct native emission** across 5 targets (Linux/macOS x86-64 & ARM64, Windows x86-64).
- **Lexical `region` bump arenas** — compile-time memory safety with no GC and no `'a` lifetime annotations.
- **Byte-for-byte self-hosted bootstrap** (`stage2 == stage2b`).

**High-leverage ideas worth adopting (when staying zero-dep):**
1. **Standard `std/` vs `packages/` split:** keep everyday batteries in `std/`, protocols/crypto/heavy libs (`http`, `crypto`, `regex`, `csv`, `tls`, `kv`, `ws`, `redis`, `gzip`, `tar`, `sqlite`) in `packages/`.
2. **Clean collection constructors (target):** `Vec[i64].new(r)` / `Vec[i64].with_cap(r, 4)`, `Map[i64, i64].new(r)`, `StrBuf.with_cap(r, 64)`.
3. **String interpolation (target):** `"$x\n"`.
4. **Content-addressed incremental check cache** (`.zev/store` or per-function hash cache).
5. **Lightweight opt-in effect/capability stubs** in `zev test` (no viral `needs { ... }` coloring on every signature).
6. **Property-based testing (`@prop` with shrinking)** in `zev test`.
7. **Direct WebAssembly backend (`.wasm`)** as a 6th zero-dependency target (no LLVM).
