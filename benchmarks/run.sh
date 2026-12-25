#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

cargo build --release -q --manifest-path "$ROOT/Cargo.toml"

echo "=== Compile Time (fib) ==="
/usr/bin/time -f "zev:   %es" "$ROOT/target/release/zev" build "$ROOT/benchmarks/fib.zev" -o "$TMP/fib_zev" --release
/usr/bin/time -f "gcc:   %es" gcc -O3 -march=x86-64-v3 "$ROOT/benchmarks/fib.c" -o "$TMP/fib_c"
/usr/bin/time -f "rustc: %es" rustc -O -C target-cpu=x86-64-v3 "$ROOT/benchmarks/fib.rs" -o "$TMP/fib_rs"

echo "=== Binary Size (fib) ==="
ls -lh "$TMP/fib_zev" "$TMP/fib_c" "$TMP/fib_rs"

echo "=== Runtime: fib(38) ==="
/usr/bin/time -f "zev:   %es (exit=%x)" "$TMP/fib_zev" || true
/usr/bin/time -f "gcc:   %es (exit=%x)" "$TMP/fib_c" || true
/usr/bin/time -f "rustc: %es (exit=%x)" "$TMP/fib_rs" || true

echo "=== Runtime: loop_sum(100M) ==="
"$ROOT/target/release/zev" build "$ROOT/benchmarks/loop_sum.zev" -o "$TMP/loop_zev" --release
/usr/bin/time -f "zev:   %es (exit=%x)" "$TMP/loop_zev" || true
