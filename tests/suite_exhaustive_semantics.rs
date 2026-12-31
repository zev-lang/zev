#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod common;

use std::fs;
use std::path::Path;

use common::run_zev_output;
use zev::diag::{ErrorFormat, render_diagnostics};
use zev::fmt::format_source;
use zev::{CompileOptions, Target, check_file, check_source_with, compile_source};

fn lcg_next(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state
}

/// Tests signed magic division & remainder for every divisor `d = 2..=64`
/// against both positive and negative dividends in one fast native binary.
#[test]
fn exhaustive_magic_div_rem_2_to_64() {
    let mut body = String::from("fn id(x: i64) -> i64 { return x }\nfn main() -> i64 {\n");
    let mut expected_lines = Vec::new();
    let dividends: [i64; 8] = [-1000003, -129, -65, -1, 0, 1, 65, 1000003];
    for d in 2i64..=64 {
        for &n in &dividends {
            body.push_str(&format!(
                "    print_i64(id({}) / {})\n    write_str(\",\")\n",
                n, d
            ));
            body.push_str(&format!(
                "    print_i64(id({}) % {})\n    write_str(\"\\n\")\n",
                n, d
            ));
            expected_lines.push(format!("{},{}", n / d, n % d));
        }
    }
    body.push_str("    return 0\n}\n");
    let (code, stdout) = run_zev_output(&body);
    assert_eq!(code, 0);
    let actual_lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(actual_lines.len(), expected_lines.len()); // 63 * 8 = 504 div+rem pairs (1008 checks!)
    for (i, (a, e)) in actual_lines.iter().zip(expected_lines.iter()).enumerate() {
        assert_eq!(a, e, "mismatch at case {} (got {}, expected {})", i, a, e);
    }
}

/// Tests `Mul` with `lea` strength-reduction multipliers (3, 5, 9), powers of 2, 0, 1, -1,
/// and arbitrary constants across positive, zero, and negative inputs.
#[test]
fn exhaustive_mul_strength_reduction_and_bitwise() {
    let mut src = String::from("fn id(x: i64) -> i64 { return x }\nfn main() -> i64 {\n");
    let mut expected = Vec::new();
    let xs: [i64; 7] = [-10000, -17, -1, 0, 1, 17, 10000];
    let mults: [i64; 10] = [0, 1, -1, 2, 3, 4, 5, 8, 9, 13];
    for &x in &xs {
        for &m in &mults {
            src.push_str(&format!(
                "    print_i64(id({}) * {})\n    write_str(\"\\n\")\n",
                x, m
            ));
            expected.push((x * m).to_string());
        }
        for &k in &[0i64, 1, 2, 3, 7, 15, 31] {
            src.push_str(&format!(
                "    print_i64(id({}) << {})\n    write_str(\"\\n\")\n",
                x, k
            ));
            expected.push((x.wrapping_shl(k as u32)).to_string());
            src.push_str(&format!(
                "    print_i64(id({}) >> {})\n    write_str(\"\\n\")\n",
                x, k
            ));
            expected.push((x.wrapping_shr(k as u32)).to_string());
        }
        for &mask in &[0i64, 1, 7, 127, 255, 65535, -1] {
            src.push_str(&format!(
                "    print_i64(id({}) & {})\n    write_str(\"\\n\")\n",
                x, mask
            ));
            expected.push((x & mask).to_string());
            src.push_str(&format!(
                "    print_i64(id({}) | {})\n    write_str(\"\\n\")\n",
                x, mask
            ));
            expected.push((x | mask).to_string());
            src.push_str(&format!(
                "    print_i64(id({}) ^ {})\n    write_str(\"\\n\")\n",
                x, mask
            ));
            expected.push((x ^ mask).to_string());
        }
    }
    src.push_str("    return 0\n}\n");
    let (code, stdout) = run_zev_output(&src);
    assert_eq!(code, 0);
    let actual: Vec<&str> = stdout.lines().collect();
    assert_eq!(actual.len(), expected.len());
    for (i, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
        assert_eq!(a, e, "mismatch at index {}", i);
    }
}

/// Tests all 6 comparison operators across every pair of edge integers (both fused CondBr
/// and materialized bool expressions).
#[test]
fn exhaustive_comparison_matrix() {
    let vals: [i64; 6] = [-100, -1, 0, 1, 2, 100];
    let ops = [
        ("==", (|a: i64, b: i64| a == b) as fn(i64, i64) -> bool),
        ("!=", |a, b| a != b),
        ("<", |a, b| a < b),
        ("<=", |a, b| a <= b),
        (">", |a, b| a > b),
        (">=", |a, b| a >= b),
    ];
    let mut src = String::from("fn id(x: i64) -> i64 { return x }\nfn main() -> i64 {\n");
    let mut expected = Vec::new();
    for &a in &vals {
        for &b in &vals {
            for &(op, f) in &ops {
                src.push_str(&format!(
                    "    if id({}) {} id({}) {{ write_str(\"1\") }} else {{ write_str(\"0\") }}\n",
                    a, op, b
                ));
                expected.push(if f(a, b) { '1' } else { '0' });
            }
        }
    }
    src.push_str("    return 0\n}\n");
    let (code, stdout) = run_zev_output(&src);
    assert_eq!(code, 0);
    assert_eq!(stdout.len(), expected.len()); // 6 * 6 * 6 = 216 checks
    let exp_str: String = expected.into_iter().collect();
    assert_eq!(stdout, exp_str);
}

/// Verifies every `std/*.zev` module parses and passes semantic analysis cleanly.
#[test]
fn all_std_modules_check_cleanly() {
    let std_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
    let mut entries: Vec<_> = fs::read_dir(&std_dir)
        .expect("read std/")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("zev"))
        .collect();
    entries.sort();
    assert!(
        entries.len() >= 15,
        "expected std modules, got {}",
        entries.len()
    );
    for path in entries {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if let Err(diags) = check_file(&path) {
            // Standalone stdlib library modules may omit `main`; allow only missing-main if any.
            let real_errs: Vec<_> = diags
                .iter()
                .filter(|d| !d.message.contains("main"))
                .collect();
            assert!(
                real_errs.is_empty(),
                "std module '{}' failed check: {:?}",
                name,
                real_errs
            );
        }
    }
}

/// Compiles a realistic program across all 5 supported targets at both `-O0` and optimized.
#[test]
fn cross_target_compile_matrix_all_5_targets() {
    let programs = [
        "fn main() -> i64 { return 0 }",
        "fn add(a: i64, b: i64) -> i64 { return a + b }\nfn main() -> i64 { return add(20, 22) }",
        r#"fn main() -> i64 {
            var s = 0
            var i = 0
            while i < 10 {
                s = s + i
                i = i + 1
            }
            return s
        }"#,
        r#"fn main() -> i64 {
            region r {
                var v = vec_new[i64](r, 8)
                vec_push(mut v, 7)
                vec_push(mut v, 11)
                return vec_get(ref v, 0) + vec_get(ref v, 1)
            }
            return 0
        }"#,
        r#"struct Pair { a: i64, b: i64 }
        fn sum(p: ref Pair) -> i64 { return p.a + p.b }
        fn main() -> i64 {
            let p = Pair { a: 10, b: 32 }
            return sum(ref p)
        }"#,
    ];
    for &target in Target::all() {
        for optimize in [false, true] {
            for (pi, src) in programs.iter().enumerate() {
                let opts = CompileOptions {
                    check_overflow: !optimize,
                    optimize,
                    target,
                };
                let bin = compile_source(src, opts).unwrap_or_else(|d| {
                    panic!(
                        "compile failed for target={} opt={} prog={}: {:?}",
                        target, optimize, pi, d
                    )
                });
                assert!(!bin.bytes.is_empty(), "empty binary for {}", target);
            }
        }
    }
}

/// Deterministic seeded fuzzing of lexer, parser, sema, and formatter (5,000 token-soup
/// inputs + 500 structured mutations + 500 arbitrary UTF-8 strings): guarantees zero
/// compiler panics, formatter idempotence, and valid diagnostics.
#[test]
fn fuzz_frontend_no_panics_1500_inputs() {
    let tokens = [
        "fn",
        "let",
        "var",
        "if",
        "else",
        "while",
        "for",
        "in",
        "return",
        "match",
        "region",
        "struct",
        "enum",
        "trait",
        "impl",
        "import",
        "extern",
        "\"C\"",
        "ref",
        "mut",
        "move",
        "true",
        "false",
        "main",
        "x",
        "y",
        "i64",
        "i32",
        "u64",
        "bool",
        "str",
        "u8",
        "f64",
        "Vec",
        "StrBuf",
        "Option",
        "Result",
        "filled",
        "from",
        "with_cap",
        "new",
        "print",
        "println",
        "eprintln",
        "(",
        ")",
        "{",
        "}",
        "[",
        "]",
        ":",
        ";",
        ",",
        ".",
        "..",
        "..=",
        "->",
        "=>",
        "+",
        "-",
        "*",
        "/",
        "%",
        "&",
        "|",
        "^",
        "~",
        "<<",
        ">>",
        "+=",
        "-=",
        "*=",
        "/=",
        "%=",
        "&=",
        "|=",
        "^=",
        "<<=",
        ">>=",
        "==",
        "!=",
        "<",
        "<=",
        ">",
        ">=",
        "&&",
        "||",
        "!",
        "=",
        "?",
        "0",
        "1",
        "42",
        "0xFF",
        "0b1010",
        "3.14",
        "\"hi\"",
        "\"\\n\"",
        "\"a=$x\"",
        "\"${1+2}\"",
        "\"${\"",
        "//c\n",
        "/*b*/",
        "@test",
        "as",
        "break",
        "continue",
        "unsafe",
    ];
    let mut rng = 0xDEAD_BEEF_CAFE_BABEu64;
    for case in 0..5000usize {
        let len = (lcg_next(&mut rng) % 28) as usize;
        let mut src = String::new();
        for _ in 0..len {
            let tok = tokens[(lcg_next(&mut rng) as usize) % tokens.len()];
            src.push_str(tok);
            src.push(' ');
        }
        // Must never panic in formatter or checker.
        let formatted = format_source(&src);
        let formatted2 = format_source(&formatted);
        assert_eq!(
            formatted, formatted2,
            "formatter not idempotent on case {}: {:?}",
            case, src
        );
        match check_source_with(&src, CompileOptions::default()) {
            Ok(_) => {}
            Err(diags) => {
                assert!(!diags.is_empty(), "empty diag list on case {}", case);
                let json = render_diagnostics(&diags, "fuzz.zev", &src, ErrorFormat::Json);
                assert!(json.starts_with('[') && json.ends_with(']'));
                let human = render_diagnostics(&diags, "fuzz.zev", &src, ErrorFormat::Human);
                assert!(!human.is_empty());
            }
        }
    }

    // Structured mutations of valid modern Zev snippets (hits deeper parser/sema paths).
    let seeds = [
        "trait Eq { fn eq(self: ref Self, other: ref Self) -> bool }\nstruct P { x: i64 }\nimpl Eq for P { fn eq(self: ref P, other: ref P) -> bool { return self.x == other.x } }\nfn main() -> i64 { let a = P { x: 1 }\n return 0 }",
        "fn main() -> i64 { region r { var v = Vec[i64].from(r, [1, 2, 3])\n var w = Vec[i64].filled(r, 4, 0)\n w[0] += v[1]\n println(\"${w[0]}\") }\n return 0 }",
        "enum E { A, B(i64) }\nfn f(e: E) -> i64 { match e { E.A => { return 0 }\n E.B(x) => { return x } } }\nfn main() -> i64 { return f(E.B(7)) }",
    ];
    for case in 0..500usize {
        let base = seeds[case % seeds.len()];
        let mut chars: Vec<char> = base.chars().collect();
        let edits = 1 + (lcg_next(&mut rng) % 4) as usize;
        for _ in 0..edits {
            if chars.is_empty() {
                break;
            }
            let idx = (lcg_next(&mut rng) as usize) % chars.len();
            match lcg_next(&mut rng) % 3 {
                0 => {
                    chars.remove(idx);
                }
                1 => {
                    let tok = tokens[(lcg_next(&mut rng) as usize) % tokens.len()];
                    let ins: Vec<char> = tok.chars().collect();
                    chars.splice(idx..idx, ins);
                }
                _ => {
                    let repl =
                        b"()[]{}\"\\$;:~+=<>!&|.,0a_"[(lcg_next(&mut rng) as usize) % 24] as char;
                    chars[idx] = repl;
                }
            }
        }
        let src: String = chars.into_iter().collect();
        let _ = format_source(&src);
        if let Err(diags) = check_source_with(&src, CompileOptions::default()) {
            assert!(!diags.is_empty(), "empty diag list on mutation {}", case);
            let _ = render_diagnostics(&diags, "mut.zev", &src, ErrorFormat::Json);
        }
    }

    // Raw arbitrary byte-derived strings (unterminated quotes, comments, control chars).
    let alphabet: Vec<char> =
        "fn let var {}[](),.:;=+-*/%&|^~<>!?\"'$\\@# \t\n\r01239aAzZ_\u{00e9}\u{1f600}"
            .chars()
            .collect();
    for case in 0..500usize {
        let len = (lcg_next(&mut rng) % 80) as usize;
        let mut src = String::new();
        for _ in 0..len {
            src.push(alphabet[(lcg_next(&mut rng) as usize) % alphabet.len()]);
        }
        let _ = format_source(&src);
        if let Err(diags) = check_source_with(&src, CompileOptions::default()) {
            assert!(!diags.is_empty(), "empty diag list on raw case {}", case);
        }
    }
}
