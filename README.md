# Zev Language Design Book

> **One clean systems language for humans, AI, and modern hardware (CPU, GPU, NPU).**

Zev is a general-purpose systems programming language designed from the ground up for **clarity**, **compile-time memory safety without lifetime soup**, **structured concurrency**, and **first-class heterogeneous compute** (CPU, SIMD, GPU, NPU) lowered via MLIR and LLVM.

---

## Navigation

| # | Chapter | Focus |
| :--- | :--- | :--- |
| 01 | [Vision & Principles](docs/01-vision-and-principles.md) | Why Zev exists, comparisons, core principles, non-goals |
| 02 | [Syntax & Tokens](docs/02-syntax-and-tokens.md) | `zevc`/`zevd`, keywords, literals, `and`/`or`/`not`, `T ! E` |
| 03 | [Types, Functions & Control Flow](docs/03-types-and-functions.md) | 64-bit types, `@align(64)`, `mut`/`move` intents, `T ! E`/`?`, `defer` |
| 04 | [Memory & Scoped Regions](docs/04-memory-and-regions.md) | Ownership, `view<R>` zero-copy structs (no `<'a>`), `region` arenas, C ABI |
| 05 | [Structured Concurrency](docs/05-concurrency.md) | `task.scope` fibers (`io_uring`/`kqueue`), `Channel<T>`, race freedom |
| 06 | [Hardware: CPU, GPU & NPU](docs/06-hardware-cpu-gpu-npu.md) | `@cpu`/`@gpu`/`@npu`, `Simd`, `DeviceSlice`, `Tensor`, MLIR/LLVM |
| 07 | [Human & AI Compiler Interface](docs/07-human-and-ai-compiler.md) | No token macros, `zevd` JSON-RPC, SMT contracts & `AGENTS.md` |
| 08 | [Roadmap, Proof Projects & Tests](docs/08-roadmap-and-tests.md) | Stage 0–4 build plan, proof projects, required test matrix |
| 09 | [Stdlib & First-Party Packages](docs/09-stdlib-and-first-party.md) | Core `std`, official `zev/*` packages, `zevc`/`zevd` toolchain |
| 10 | [Zev vs. C, Zig & Rust](docs/10-zev-vs-c-zig-rust.md) | Honest comparison matrix, AI-era tradeoffs, adoption path |

### Stage 0 Examples
- [edge_vision_pipeline.zev](examples/edge_vision_pipeline.zev) — Parallel CPU + `@gpu` + `@npu` vision pipeline
- [http_server.zev](examples/http_server.zev) — Zero-copy HTTP server with `region`, `view<R>`, and `task.scope` fibers

---

## Quick Taste

```zev
module app

use std.io

@gpu
fn vec_add(a: DeviceSlice<f32>, b: DeviceSlice<f32>, mut out: DeviceSlice<f32>) {
    let i = gpu.global_id()
    if i < out.len() {
        out[i] = a[i] + b[i]
    }
}

fn process_request(raw: Slice<u8>) -> Response ! Error {
    region scratch = Arena.new(64 * 1024)? {
        let req = parse(raw, scratch)?
        return build_response(req)
    }
}
```

---

## Toolchain & Current Implementation (`zevc` / `zevd`)

### Quick Start
```bash
# Build & install compiler + daemon
cargo install --path zevc --path zevd

# Scaffold a new project (with zev.toml)
zevc init my_app
cd my_app
zevc run
zevc test
zevc build --release
```

### CLI Commands (`zevc`)
- `zevc init [dir] [--lib]` — scaffold a binary or library project with `zev.toml`
- `zevc build [file] [--lib] [--release|--debug] [-l <lib>] [-o <out>] [--emit-c]` — compile native binary or `.so`/`.a`/`.h` C-ABI library
- `zevc run [file]` — compile and execute
- `zevc test [file_or_dir]` — discover and run `@test` functions
- `zevc bench [file_or_dir]` — run `@bench` benchmarks in release mode (`-O3 -march=x86-64-v3`)
- `zevc doc [file_or_dir] [-o <out>] [--stdout]` — generate Markdown docs from `///` comments
- `zevc fmt [file] [--stdout] [--check]` — format `.zev` code while preserving comments
- `zevc check [file] [--json]` — run semantic & memory-safety checks

### Implemented Language & Stdlib Features
- **Generics & Traits:** `<T>` monomorphization, call-site type argument inference, `trait`, `impl Trait for Type`, and `<T: Trait>` bounds (`E0401`–`E0404`)
- **Memory & Concurrency:** `region` arenas, `view<R>`, `T ! E` + `?`, `task.scope`, `Channel<T>`, `Simd<N, T>`
- **Heterogeneous Compute (CPU-fallback runtime):** `@gpu` + `DeviceSlice<T>` (`gpu.global_id`, `dev.upload`/`alloc`/`launch`/`download`) and `@npu` + `Tensor<T, ...>` (`npu.matmul`, `npu.relu`)
- **Standard Library (`std/`):** `algo`, `bytes`, `env`, `map` (`IntMap<V>`), `math`, `mem`, `option` (`Option<T>`), `rand` (`Rng`), `str`, `time`, `vec` (`Vec<T>`)
- **Editor Support:** VS Code extension in [editors/vscode-zev](editors/vscode-zev) powered by `zevd serve`
