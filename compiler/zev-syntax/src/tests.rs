use crate::{format_program, Lexer, Parser, TokenKind};

fn lex_ok(src: &str) -> Vec<crate::Token> {
    let (tokens, diags) = Lexer::new("test.zev", src).tokenize();
    assert!(diags.is_empty(), "unexpected lex diagnostics: {diags:?}");
    tokens
}

fn parse_ok(src: &str) -> crate::ast::Program {
    let tokens = lex_ok(src);
    let (prog, diags) = Parser::new("test.zev", &tokens).parse_program();
    assert!(diags.is_empty(), "unexpected parse diagnostics: {diags:?}");
    prog
}

#[test]
fn empty_and_whitespace_inputs_do_not_panic() {
    let _ = parse_ok("");
    let _ = parse_ok("   \n\t\n  ");
    let _ = parse_ok("// only a comment\n/* block */");
    // Direct Parser::new on empty token slice must not panic
    let (prog, diags) = Parser::new("empty.zev", &[]).parse_program();
    assert!(prog.items.is_empty());
    assert!(diags.is_empty());
}

#[test]
fn newlines_preserved_inside_block_nested_in_parens() {
    let src = r#"
fn main() {
    foo(|| {
        return
        x + 1
    })
}
"#;
    let prog = parse_ok(src);
    let formatted = format_program(&prog);
    // `return` must remain a bare return, not `return x + 1`
    assert!(
        !formatted.contains("return x + 1"),
        "newline after `return` inside `foo(|| {{ ... }})` was suppressed:\n{formatted}"
    );
}

#[test]
fn trailing_line_comment_does_not_break_multiline_expr() {
    let src = r#"
fn main() -> i32 {
    let x = 1 + // add two
    2
    return x
}
"#;
    let prog = parse_ok(src);
    assert_eq!(prog.items.len(), 1);
}

#[test]
fn empty_char_literal_produces_single_clean_error() {
    let (tokens, diags) = Lexer::new("test.zev", "let c = ''\nlet x = 1\n").tokenize();
    assert!(!diags.is_empty(), "expected error for empty char literal ''");
    // The next line `let x = 1` should still lex cleanly
    assert!(
        tokens.iter().any(|t| matches!(&t.kind, TokenKind::Ident(s) if s == "x")),
        "subsequent line desynchronized after '': {tokens:?}"
    );
}

#[test]
fn rejects_malformed_radix_and_exponent_literals() {
    for bad in ["0x", "0b", "0o", "0b12", "0o89", "1e", "1e+"] {
        let (_tokens, diags) = Lexer::new("test.zev", bad).tokenize();
        assert!(
            !diags.is_empty(),
            "expected lex error for malformed literal `{bad}`"
        );
    }
    let (tokens, diags) = Lexer::new("test.zev", "0x10_f32").tokenize();
    assert!(
        !diags.is_empty()
            || !matches!(tokens.first().map(|t| &t.kind), Some(TokenKind::FloatLit(_))),
        "hex literal `0x10_f32` should not be lexed as FloatLit"
    );
}

#[test]
fn chained_tuple_field_access_parses() {
    let src = r#"
fn main() -> i32 {
    let t = ((1, 2), 3)
    return t.0.1
}
"#;
    let prog = parse_ok(src);
    assert_eq!(prog.items.len(), 1);
}

#[test]
fn formatter_preserves_operator_precedence_and_parens() {
    let cases = [
        ("-(a + b)", "-(a + b)"),
        ("not (a and b)", "not (a and b)"),
        ("(1 + 2) as i64", "(1 + 2) as i64"),
        ("(a + b)?", "(a + b)?"),
        ("(a + b)[0]", "(a + b)[0]"),
        ("(|x: i32| x)(1)", "(|x: i32| x)(1)"),
    ];
    for (expr_src, expected_sub) in cases {
        let src = format!("fn f() {{\n    let _ = {expr_src}\n}}\n");
        let prog1 = parse_ok(&src);
        let fmt1 = format_program(&prog1);
        let prog2 = parse_ok(&fmt1);
        let fmt2 = format_program(&prog2);
        assert_eq!(fmt1, fmt2, "fmt not idempotent for `{expr_src}`");
        assert!(
            fmt1.contains(expected_sub),
            "formatted output dropped required parens for `{expr_src}`:\n{fmt1}"
        );
    }
}

#[test]
fn formatter_preserves_single_element_tuple_trailing_comma() {
    let src = r#"
fn f(x: (i32,)) -> (i32,) {
    return (x.0,)
}
"#;
    let prog = parse_ok(src);
    let formatted = format_program(&prog);
    assert!(
        formatted.contains("(i32,)") && formatted.contains("(x.0,)"),
        "1-element tuple trailing comma dropped:\n{formatted}"
    );
}

#[test]
fn utf8_identifiers_and_emoji_strings_do_not_panic() {
    let src = r#"
fn main() {
    let s = "hello 🚀🦀 world"
    // comment with émoji 🎉
    let α = 42
}
"#;
    let tokens = lex_ok(src);
    assert!(!tokens.is_empty());
    let prog = parse_ok(src);
    assert_eq!(prog.items.len(), 1);
}

#[test]
fn pipeline_operator_desugars_to_calls() {
    let src = r#"
fn main() -> i32 {
    let x = 10
        |> add(5)
        |> double
        |> check?
    return x
}
"#;
    let prog = parse_ok(src);
    let formatted = format_program(&prog);
    assert!(
        formatted.contains("check(double(add(10, 5)))?"),
        "unexpected pipeline desugar:\n{formatted}"
    );
}

#[test]
fn fixes_radix_underscores_fstring_generics_struct_in_if_and_block_comments() {
    let src = r#"
/* keep block comment */
fn main() {
    let a = 0x_FF
    let b = 0x1_a
    let c = 'x'
    let s1 = f"{c == '\''}"
    let s2 = f"\{a}"
    let cmp = x < y >> (1)
    let raw = std.Slice<u8>.from_raw(0 as *u8, 0)
    if check(Point { x: 1 }) {
        let (single,) = (1,)
    }
}
"#;
    let prog = parse_ok(src);
    let formatted = format_program(&prog);
    assert!(
        formatted.contains("/* keep block comment */"),
        "expected block comment preserved:\n{formatted}"
    );
    assert!(
        formatted.contains("let (single,) = (1,)"),
        "expected 1-tuple pattern trailing comma preserved:\n{formatted}"
    );
    assert!(
        formatted.contains("x < (y >> 1)") || formatted.contains("x < y >> 1"),
        "expected shift not misparsed as generic call:\n{formatted}"
    );
}

#[test]
fn bare_filename_resolves_std_from_ancestors_or_exe() {
    let (_prog, diags) = crate::load_program_from_source(
        std::path::Path::new("main.zev"),
        "use std.mem\nfn main() -> usize { return mem.kb(1) }\n",
        &std::collections::HashMap::new(),
    )
    .expect("load_program_from_source should succeed");
    assert!(
        diags.is_empty(),
        "unexpected diagnostics for bare filename std import: {:?}",
        diags
    );
}

#[test]
fn grouped_and_symbol_imports_resolve_with_module_name() {
    let dir = std::env::temp_dir().join(format!("zev_loader_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let math_path = dir.join("math.zev");
    std::fs::write(&math_path, "pub fn add(a: i32, b: i32) -> i32 { return a + b }\n").unwrap();
    let main_path = dir.join("main.zev");
    std::fs::write(
        &main_path,
        "use std.{mem, option}\nuse math.add\nfn main() -> i32 { return add(1, 2) }\n",
    )
    .unwrap();
    let (prog, diags) = crate::load_program_with_imports(&main_path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(diags.is_empty(), "unexpected diags: {diags:?}");
    assert!(prog.uses.iter().any(|u| u.path == ["std", "mem"]));
    assert!(prog.uses.iter().any(|u| u.path == ["std", "option"]));
    assert!(prog.items.iter().any(|it| matches!(
        it,
        crate::ast::Item::Fn(f) if f.name == "add" && f.module_name.as_deref() == Some("math")
    )));
}

#[test]
fn lexer_fstring_generic_receiver_and_fmt_comments() {
    // 1. Multi-char literal produces a single clean error
    let (_toks, lex_diags) = crate::lexer::Lexer::new("test.zev", "'ab'").tokenize();
    assert_eq!(lex_diags.len(), 1, "expected 1 diag for 'ab': {lex_diags:?}");

    // 2. f"{'}'}" parses, while trailing tokens inside interpolation fail
    let _ = parse_ok("fn main() { let s = f\"{'}'}\" }");
    let bad_toks = lex_ok("fn main() { let s = f\"{1 + 2 foo}\" }");
    let (_, bad_diags) = Parser::new("test.zev", &bad_toks).parse_program();
    assert!(!bad_diags.is_empty(), "expected error for trailing tokens in f-string");

    // 3. view<R> with >>, foo.bar<T>.baz, block comments, impl/trait comments, else if true
    let src = r#"trait Show {
    // inside trait
    fn show(self)
}

impl Show for i32 {
    /* inside impl */
    fn show(self) {}
}

fn f(x: Box<view<R> i32>) {
    let a = foo.bar<i32>.baz()
    if false {
        return
    } else if true {
        return
    }
}
"#;
    let prog = parse_ok(src);
    let formatted = crate::format_program(&prog);
    assert!(formatted.contains("foo.bar<i32>.baz()"), "lost receiver:\n{formatted}");
    assert!(formatted.contains("/* inside impl */"), "mangled block comment:\n{formatted}");
    assert!(!formatted.contains("// /* inside impl */"), "prefixed block comment:\n{formatted}");
    assert!(formatted.contains("else if true {"), "collapsed else if true:\n{formatted}");
    let trait_pos = formatted.find("trait Show").unwrap();
    let trait_end = formatted[trait_pos..].find('}').unwrap() + trait_pos;
    let trait_comment = formatted.find("// inside trait").unwrap();
    assert!(trait_comment > trait_pos && trait_comment < trait_end, "comment escaped trait:\n{formatted}");
}
