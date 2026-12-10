# Contributing to Zev

Thank you for your interest in contributing to Zev!

## Repository Layout

- `compiler/zev-syntax` — Lexer, parser, AST, and formatter
- `compiler/zev-diag` — Diagnostic types and formatting
- `compiler/zev-sema` — Type checker, region/borrow analysis, and semantic checks
- `compiler/zev-codegen` — Native C/LLVM/SPIR-V codegen and `zev_rt` runtime
- `compiler/zev-cli` — Unified `zev` CLI (`build`, `run`, `test`, `bench`, `fmt`, `check`, `doc`, `lsp`)
- `std/` — Standard library (`std/src`)
- `examples/` — Example Zev projects
- `benchmarks/` — Benchmarks

## Local Verification

Before opening a pull request, run:

```bash
cargo check --workspace
cargo clippy --workspace --all-targets
cargo test --workspace
cargo build --bin zev
./target/debug/zev test std
./target/debug/zev run examples/hello_errors/src/main.zev
```

## Guidelines

- Keep compiler changes minimal and well-tested.
- Format Rust files with `cargo fmt` and `.zev` files with `zev fmt`.
