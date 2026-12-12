# Zev Programming Language

> **A clean, memory-safe systems language with call-site ownership intents, scoped regions, structured concurrency, and native LLVM codegen.**

Zev is a statically typed systems programming language designed for **clarity**, **compile-time memory safety without lifetime annotations**, **value-based error handling (`T ! E`)**, and **native performance** via LLVM.

---

## Quick Start

```bash
# Build & install the Zev CLI
cargo install --path compiler/zev-cli

# Create and run a new project (uses zev.mod)
zev new my_app
cd my_app
zev run
zev test
zev build --release
```

---

## Quick Taste

```zev
use std.io

enum ParseError {
    NegativeInput
    TooLarge
}

fn validate_port(port: i32) -> i32 ! ParseError {
    if port < 0 {
        return err(ParseError.NegativeInput)
    }
    if port > 65535 {
        return err(ParseError.TooLarge)
    }
    return ok(port)
}

fn main() {
    defer io.println("cleanup complete")

    match validate_port(8080) {
        ok(v) => io.println(v),
        err(_) => io.println("invalid port"),
    }
}

@test
fn test_validate_port() {
    match validate_port(8080) {
        ok(v) => assert(v == 8080),
        err(_) => assert(false),
    }
}
```

---

## Toolchain (`zev`)

- `zev new <dir> [--lib] [--workspace]` — create a new Zev project with `zev.mod`
- `zev init [dir] [--lib] [--workspace]` — initialize a project in an existing directory
- `zev build [path] [--lib] [--release|--debug] [--emit-llvm] [-l <lib>] [-o <out>]` — compile a native binary, library, or LLVM IR
- `zev run [path] [-- <args>...]` — compile and execute a Zev program
- `zev check [path] [--json]` — run semantic and memory-safety checks
- `zev test [path]` — discover and run `@test` functions
- `zev bench [path]` — run `@bench` benchmarks in release mode
- `zev fmt [file] [--check] [--stdout] [--json]` — format `.zev` source files
- `zev doc [path] [-o <out>] [--stdout]` — generate Markdown docs from `///` comments
- `zev explain <code>` — explain a compiler diagnostic code (e.g. `E0202`)
- `zev add <spec>` / `zev update` / `zev clean` — manage `zev.mod` / `zev.lock` dependencies and build artifacts
- `zev lsp` / `zev serve` — start the Language Server Protocol server or JSON-RPC daemon

---

## Language & Stdlib (`v0.1.0`)

- **Memory Safety without `<'a>`:** Call-site ownership intents (`mut x`, `move x`), deterministic `Drop` + `defer`, scoped `region` arenas with `view<R>`, and explicit `unsafe` boundaries for raw pointers and FFI.
- **Types & Error Handling:** Static type inference, `<T>` generics and traits (`trait`, `impl`), algebraic `enum`s with `match`, and `T ! E` error unions with `?` propagation. Integer arithmetic traps on overflow in debug builds and wraps in `--release`.
- **Concurrency & Hardware:** Structured `task.scope` concurrency, typed `Channel<T>`, `Simd<N, T>`, and experimental/opt-in `@gpu` compute kernels with CPU-fallback runtime.
- **Standard Library (`std/`, 32 modules):** `algo`, `binaryheap`, `bytes`, `cli`, `cmp`, `console`, `encoding`, `env`, `ffi`, `fmt`, `fs`, `hash`, `hashmap`, `hashset`, `io`, `iter`, `json`, `log`, `math`, `mem`, `net`, `option`, `os`, `path`, `pkg`, `process`, `rand`, `str`, `sync`, `time`, `vec`, `vecdeque`.
- **Examples:** See [`examples/`](examples/) (`hello_errors`, `cli_tool`, `http_json_server`, `concurrent_workers`, `simd_vector_math`, `zev_showcase`, and more).
- **Editor Support:** VS Code extension in [`../editors/vscode-zev`](../editors/vscode-zev) powered by `zev lsp`.

---

## Testing

```bash
# Run compiler workspace tests
cargo test --workspace

# Run Zev standard library tests
cargo run --bin zev -- test std
```

## License

See [LICENSE](LICENSE).
