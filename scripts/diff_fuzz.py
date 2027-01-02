#!/usr/bin/env python3
"""Differential fuzzer comparing Zev (debug & --release) against GCC (-O2 -fwrapv).

Generates seeded random programs using identical signed 64-bit semantics
(arithmetic, bitwise, bounded shifts, non-zero div/rem, comparisons, branches,
and bounded while loops). Prints the exact seed and reproducer on mismatch.

Usage:
    python3 scripts/diff_fuzz.py --count 100 --seed 1
"""
import argparse
import pathlib
import random
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
ZEV_DEFAULT = ROOT / "target" / "release" / "zev"


def gen_expr(rng, vars_, depth):
    if depth <= 0 or rng.random() < 0.35:
        if rng.random() < 0.65:
            name = rng.choice(vars_)
            return name, name
        val = rng.randint(-1000, 1000)
        return str(val), f"{val}LL"

    kind = rng.choice(["add", "sub", "mul", "bit", "shift", "div", "cmp"])
    if kind in ("add", "sub"):
        op = "+" if kind == "add" else "-"
        za, ca = gen_expr(rng, vars_, depth - 1)
        zb, cb = gen_expr(rng, vars_, depth - 1)
        return f"(({za}) {op} ({zb}))", f"(({ca}) {op} ({cb}))"
    if kind == "mul":
        za, ca = gen_expr(rng, vars_, depth - 1)
        k = rng.randint(-97, 97)
        return f"(({za}) * {k})", f"(({ca}) * {k}LL)"
    if kind == "bit":
        op = rng.choice(["&", "|", "^"])
        za, ca = gen_expr(rng, vars_, depth - 1)
        zb, cb = gen_expr(rng, vars_, depth - 1)
        return f"(({za}) {op} ({zb}))", f"(({ca}) {op} ({cb}))"
    if kind == "shift":
        op = rng.choice(["<<", ">>"])
        za, ca = gen_expr(rng, vars_, depth - 1)
        s = rng.randint(0, 15)
        if op == "<<":
            # Mask operand to keep shifts well-defined in C.
            return f"((({za}) & 65535) << {s})", f"((({ca}) & 65535LL) << {s})"
        return f"(({za}) >> {s})", f"(({ca}) >> {s})"
    if kind == "div":
        op = rng.choice(["/", "%"])
        za, ca = gen_expr(rng, vars_, depth - 1)
        d = rng.randint(1, 63)
        if rng.random() < 0.35:
            d = -d
        return f"(({za}) {op} {d})", f"(({ca}) {op} {d}LL)"
    # cmp -> 0 or 1
    op = rng.choice(["==", "!=", "<", "<=", ">", ">="])
    za, ca = gen_expr(rng, vars_, depth - 1)
    zb, cb = gen_expr(rng, vars_, depth - 1)
    return (
        f"(if ({za}) {op} ({zb}) {{ 1 }} else {{ 0 }})",
        f"((({ca}) {op} ({cb})) ? 1LL : 0LL)",
    )


def gen_program(rng):
    vars_ = ["a", "b", "c", "d"]
    inits = {v: rng.randint(-200, 200) for v in vars_}
    z_lines = [
        "fn run_case() -> i64 {",
        *[f"    var {v}: i64 = {inits[v]}" for v in vars_],
        "    var i: i64 = 0",
    ]
    c_lines = [
        "#include <stdint.h>",
        "#include <stdio.h>",
        "static int64_t run_case(void) {",
        *[f"    int64_t {v} = {inits[v]}LL;" for v in vars_],
        "    int64_t i = 0;",
    ]

    n_stmts = rng.randint(4, 10)
    for _ in range(n_stmts):
        choice = rng.choice(["assign", "if", "loop"])
        if choice == "assign":
            tgt = rng.choice(vars_)
            ze, ce = gen_expr(rng, vars_, rng.randint(1, 3))
            z_lines.append(f"    {tgt} = {ze}")
            c_lines.append(f"    {tgt} = {ce};")
        elif choice == "if":
            op = rng.choice(["==", "!=", "<", "<=", ">", ">="])
            zl, cl = gen_expr(rng, vars_, 2)
            zr, cr = gen_expr(rng, vars_, 2)
            t1 = rng.choice(vars_)
            t2 = rng.choice(vars_)
            z1, c1 = gen_expr(rng, vars_, 2)
            z2, c2 = gen_expr(rng, vars_, 2)
            z_lines.append(f"    if ({zl}) {op} ({zr}) {{")
            z_lines.append(f"        {t1} = {z1}")
            z_lines.append("    } else {")
            z_lines.append(f"        {t2} = {z2}")
            z_lines.append("    }")
            c_lines.append(f"    if (({cl}) {op} ({cr})) {{")
            c_lines.append(f"        {t1} = {c1};")
            c_lines.append("    } else {")
            c_lines.append(f"        {t2} = {c2};")
            c_lines.append("    }")
        else:
            iters = rng.randint(1, 8)
            tgt = rng.choice(vars_)
            ze, ce = gen_expr(rng, vars_, 2)
            z_lines.append("    i = 0")
            z_lines.append(f"    while i < {iters} {{")
            z_lines.append(f"        {tgt} = {ze}")
            z_lines.append("        i = i + 1")
            z_lines.append("    }")
            c_lines.append("    i = 0;")
            c_lines.append(f"    while (i < {iters}) {{")
            c_lines.append(f"        {tgt} = {ce};")
            c_lines.append("        i = i + 1;")
            c_lines.append("    }")

    z_lines += [
        "    return (a ^ b) + (c ^ d)",
        "}",
        "fn main() -> i64 {",
        "    println(run_case())",
        "    return 0",
        "}",
    ]
    c_lines += [
        "    return (a ^ b) + (c ^ d);",
        "}",
        "int main(void) {",
        '    printf("%lld\\n", (long long)run_case());',
        "    return 0;",
        "}",
    ]
    return "\n".join(z_lines) + "\n", "\n".join(c_lines) + "\n"


def run_cmd(cmd, timeout=15):
    return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--count", type=int, default=100)
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--zev", default=str(ZEV_DEFAULT))
    args = ap.parse_args()

    rng = random.Random(args.seed)
    passed = 0

    with tempfile.TemporaryDirectory() as tmp:
        td = pathlib.Path(tmp)
        for idx in range(args.count):
            case_seed = rng.randrange(1 << 30)
            case_rng = random.Random(case_seed)
            z_src, c_src = gen_program(case_rng)

            z_file = td / "case.zev"
            c_file = td / "case.c"
            z_dbg = td / "case_dbg"
            z_rel = td / "case_rel"
            c_bin = td / "case_c"
            z_file.write_text(z_src)
            c_file.write_text(c_src)

            rc = run_cmd(["gcc", "-O2", "-fwrapv", str(c_file), "-o", str(c_bin)])
            if rc.returncode != 0:
                print(f"[case {idx} seed={case_seed}] gcc build failed:\n{rc.stderr}")
                return 1
            c_out = run_cmd([str(c_bin)])

            for mode, out_bin, extra in [
                ("debug", z_dbg, []),
                ("release", z_rel, ["--release"]),
            ]:
                rb = run_cmd([args.zev, "build", *extra, str(z_file), "-o", str(out_bin)])
                if rb.returncode != 0:
                    print(f"[case {idx} seed={case_seed}] zev ({mode}) build failed:\n{rb.stderr}")
                    print("--- case.zev ---\n" + z_src)
                    return 1
                z_out = run_cmd([str(out_bin)])
                # Debug builds intentionally trap on signed i64 overflow (SIGILL = -4).
                if mode == "debug" and z_out.returncode == -4:
                    continue
                if z_out.returncode != c_out.returncode or z_out.stdout != c_out.stdout:
                    print(
                        f"MISMATCH [case {idx} seed={case_seed} mode={mode}]: "
                        f"gcc=(rc={c_out.returncode}, out={c_out.stdout!r}) vs "
                        f"zev=(rc={z_out.returncode}, out={z_out.stdout!r})"
                    )
                    print("--- case.zev ---\n" + z_src)
                    print("--- case.c ---\n" + c_src)
                    return 1
            passed += 1

    print(f"OK: {passed}/{args.count} differential fuzz cases matched gcc (debug + release, seed={args.seed})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
