use std::collections::HashMap;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self {
            start: start as u32,
            end: end as u32,
        }
    }

    pub fn merge(self, other: Span) -> Self {
        Self {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorFormat {
    Human,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagNote {
    pub file: Option<String>,
    pub span: Span,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagFix {
    pub file: Option<String>,
    pub span: Span,
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub help: Option<String>,
    pub file: Option<String>,
    pub is_warning: bool,
    pub notes: Vec<DiagNote>,
    pub fix: Option<DiagFix>,
}

impl Diagnostic {
    pub fn new(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            help: None,
            file: None,
            is_warning: false,
            notes: Vec::new(),
            fix: None,
        }
    }

    pub fn warning(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            help: None,
            file: None,
            is_warning: true,
            notes: Vec::new(),
            fix: None,
        }
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn with_file(mut self, file: impl Into<String>) -> Self {
        self.file = Some(file.into());
        self
    }

    pub fn with_note(mut self, file: Option<String>, span: Span, label: impl Into<String>) -> Self {
        self.notes.push(DiagNote {
            file,
            span,
            label: label.into(),
        });
        self
    }

    pub fn with_fix(
        mut self,
        file: Option<String>,
        span: Span,
        replacement: impl Into<String>,
    ) -> Self {
        self.fix = Some(DiagFix {
            file,
            span,
            replacement: replacement.into(),
        });
        self
    }

    pub fn severity(&self) -> &'static str {
        if self.is_warning { "warning" } else { "error" }
    }

    pub fn line_col(&self, source: &str) -> (usize, usize) {
        line_col_at(source, self.span.start)
    }

    pub fn format_human(&self, file: &str, source: &str) -> String {
        let mut cache = HashMap::new();
        self.format_human_cached(file, source, &mut cache)
    }

    pub fn format_json(&self, file: &str, source: &str) -> String {
        let mut cache = HashMap::new();
        self.format_json_cached(file, source, &mut cache)
    }

    fn format_human_cached(
        &self,
        file: &str,
        source: &str,
        cache: &mut HashMap<String, String>,
    ) -> String {
        cache_file_if_needed(self.file.as_deref(), file, cache);
        for n in &self.notes {
            cache_file_if_needed(n.file.as_deref(), file, cache);
        }
        let (eff_file, eff_source) = lookup_source(self.file.as_deref(), file, source, cache);
        let (line, col) = self.line_col(eff_source);
        let line_text = eff_source.lines().nth(line.saturating_sub(1)).unwrap_or("");
        let kind = self.severity();
        let color = use_ansi_color();
        let (c_sev, c_dim, c_help, c_rst) = if !color {
            ("", "", "", "")
        } else if self.is_warning {
            ("\x1b[1;33m", "\x1b[36m", "\x1b[33m", "\x1b[0m")
        } else {
            ("\x1b[1;31m", "\x1b[36m", "\x1b[32m", "\x1b[0m")
        };
        let gutter_w = line.to_string().len().max(2);
        let pad = " ".repeat(gutter_w);
        let mut out = format!(
            "{}{}[{}]{}: {}\n{}{} ╭─[ {}:{}:{} ]{}\n{}{} │{}\n",
            c_sev,
            kind,
            self.code,
            c_rst,
            self.message,
            pad,
            c_dim,
            eff_file,
            line,
            col,
            c_rst,
            pad,
            c_dim,
            c_rst,
        );
        out.push_str(&format!(
            "{}{:>w$} │{} {}\n",
            c_dim,
            line,
            c_rst,
            line_text,
            w = gutter_w
        ));
        let caret_pos = col.saturating_sub(1);
        let span_len = (self.span.end.saturating_sub(self.span.start) as usize).max(1);
        let caret_len = span_len.min(line_text.len().saturating_sub(caret_pos).max(1));
        let underline = "─".repeat(caret_len);
        out.push_str(&format!(
            "{}{} │{} {}{}{}{}\n",
            pad,
            c_dim,
            c_rst,
            " ".repeat(caret_pos),
            c_sev,
            underline,
            c_rst
        ));
        if let Some(help) = &self.help {
            let mid = caret_pos + caret_len / 2;
            out.push_str(&format!(
                "{}{} │{} {}{}╰─ {}{}\n",
                pad,
                c_dim,
                c_rst,
                " ".repeat(mid),
                c_help,
                help,
                c_rst
            ));
        }
        for note in &self.notes {
            let (nf, nsrc) = lookup_source(note.file.as_deref(), eff_file, eff_source, cache);
            let (nl, nc) = line_col_at(nsrc, note.span.start);
            out.push_str(&format!(
                "{}{} │{} {}note:{} {} ({}:{}:{})\n",
                pad, c_dim, c_rst, c_dim, c_rst, note.label, nf, nl, nc
            ));
        }
        out.push_str(&format!("{}{}─╯{}\n", c_dim, "─".repeat(gutter_w), c_rst));
        out
    }

    fn format_json_cached(
        &self,
        file: &str,
        source: &str,
        cache: &mut HashMap<String, String>,
    ) -> String {
        cache_file_if_needed(self.file.as_deref(), file, cache);
        for n in &self.notes {
            cache_file_if_needed(n.file.as_deref(), file, cache);
        }
        let (eff_file, eff_source) = lookup_source(self.file.as_deref(), file, source, cache);
        let (line, col) = self.line_col(eff_source);
        let snippet = eff_source.lines().nth(line.saturating_sub(1)).unwrap_or("");
        let help_json = match &self.help {
            Some(h) => format!("\"{}\"", escape_json(h)),
            None => "null".to_string(),
        };
        let notes_json: Vec<String> = self
            .notes
            .iter()
            .map(|n| {
                let (nf, nsrc) = lookup_source(n.file.as_deref(), eff_file, eff_source, cache);
                let (nl, nc) = line_col_at(nsrc, n.span.start);
                format!(
                    "{{\"file\":\"{}\",\"line\":{},\"col\":{},\"span\":{{\"start\":{},\"end\":{}}},\"label\":\"{}\"}}",
                    escape_json(nf),
                    nl,
                    nc,
                    n.span.start,
                    n.span.end,
                    escape_json(&n.label)
                )
            })
            .collect();
        let fix_json = match &self.fix {
            Some(fx) => {
                let ff = fx.file.as_deref().unwrap_or(eff_file);
                format!(
                    "{{\"file\":\"{}\",\"span\":{{\"start\":{},\"end\":{}}},\"replacement\":\"{}\"}}",
                    escape_json(ff),
                    fx.span.start,
                    fx.span.end,
                    escape_json(&fx.replacement)
                )
            }
            None => "null".to_string(),
        };
        format!(
            "{{\"severity\":\"{}\",\"code\":\"{}\",\"file\":\"{}\",\"line\":{},\"col\":{},\"span\":{{\"start\":{},\"end\":{}}},\"snippet\":\"{}\",\"message\":\"{}\",\"help\":{},\"notes\":[{}],\"fix\":{}}}",
            self.severity(),
            escape_json(self.code),
            escape_json(eff_file),
            line,
            col,
            self.span.start,
            self.span.end,
            escape_json(snippet),
            escape_json(&self.message),
            help_json,
            notes_json.join(","),
            fix_json
        )
    }
}

fn line_col_at(source: &str, byte_offset: u32) -> (usize, usize) {
    let start = (byte_offset as usize).min(source.len());
    let mut line = 1;
    let mut col = 1;
    for b in source[..start].bytes() {
        if b == b'\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

fn use_ansi_color() -> bool {
    use std::io::IsTerminal;
    std::env::var_os("NO_COLOR").is_none() && std::io::stderr().is_terminal()
}

fn cache_file_if_needed(
    target_file: Option<&str>,
    default_file: &str,
    cache: &mut HashMap<String, String>,
) {
    if let Some(f) = target_file
        && f != default_file
        && !cache.contains_key(f)
        && let Ok(txt) = std::fs::read_to_string(f)
    {
        cache.insert(f.to_string(), txt);
    }
}

fn lookup_source<'a>(
    target_file: Option<&'a str>,
    default_file: &'a str,
    default_source: &'a str,
    cache: &'a HashMap<String, String>,
) -> (&'a str, &'a str) {
    if let Some(f) = target_file
        && f != default_file
    {
        if let Some(cached) = cache.get(f) {
            return (f, cached.as_str());
        }
        return (f, default_source);
    }
    (default_file, default_source)
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

pub fn render_diagnostics(
    diags: &[Diagnostic],
    file: &str,
    source: &str,
    format: ErrorFormat,
) -> String {
    let mut cache = HashMap::new();
    match format {
        ErrorFormat::Human => diags
            .iter()
            .map(|d| d.format_human_cached(file, source, &mut cache))
            .collect::<Vec<_>>()
            .join("\n"),
        ErrorFormat::Json => {
            let items: Vec<String> = diags
                .iter()
                .map(|d| d.format_json_cached(file, source, &mut cache))
                .collect();
            format!("[{}]", items.join(","))
        }
    }
}

pub(crate) fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

pub struct DiagExplain {
    pub code: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub before: &'static str,
    pub after: &'static str,
}

impl DiagExplain {
    pub fn format_human(&self) -> String {
        let mut out = format!("{} — {}\n\n{}\n", self.code, self.title, self.summary);
        if !self.before.is_empty() || !self.after.is_empty() {
            out.push_str(&format!(
                "\nBefore:\n  {}\n\nAfter:\n  {}\n",
                self.before, self.after
            ));
        }
        out
    }

    pub fn format_json(&self) -> String {
        format!(
            "{{\"code\":\"{}\",\"title\":\"{}\",\"summary\":\"{}\",\"before\":\"{}\",\"after\":\"{}\"}}",
            escape_json(self.code),
            escape_json(self.title),
            escape_json(self.summary),
            escape_json(self.before),
            escape_json(self.after)
        )
    }
}

pub fn explain_code(code: &str) -> Option<DiagExplain> {
    let (title, summary, before, after) = match code {
        "Z0001" => (
            "Unexpected character",
            "The lexer encountered a byte or character that is not valid Zev syntax.",
            "let x = @",
            "let x = 1",
        ),
        "Z0002" => (
            "Unterminated string literal",
            "A string literal started with '\"' was not closed before the end of line or file.",
            "let s = \"hello",
            "let s = \"hello\"",
        ),
        "Z0003" => (
            "Invalid integer literal",
            "An integer literal is malformed or overflows signed 64-bit i64 range.",
            "let x: u64 = 18446744073709551615 as u64",
            "let x: u64 = (-1) as u64",
        ),
        "Z0004" => (
            "Invalid escape sequence",
            "An unknown escape sequence was used inside a string literal.",
            "let s = \"\\q\"",
            "let s = \"\\n\"",
        ),
        "Z0005" => (
            "Unterminated block comment",
            "A '/*' comment was never closed with '*/'.",
            "/* comment",
            "/* comment */",
        ),
        "Z0101" => (
            "Unexpected token",
            "The parser expected a different token at this position.",
            "fn main( -> i64 { return 0 }",
            "fn main() -> i64 { return 0 }",
        ),
        "Z0102" => (
            "Invalid declaration",
            "Top-level item must be fn, struct, enum, extern, or import.",
            "let x = 1",
            "fn main() -> i64 { let x = 1; return x }",
        ),
        "Z0103" => (
            "Invalid parameter syntax",
            "Function parameters must have the form 'name: Type' or 'name: ref/mut Type'.",
            "fn f(a) -> i64 { return a }",
            "fn f(a: i64) -> i64 { return a }",
        ),
        "Z0104" => (
            "Expected expression",
            "A value expression was expected here.",
            "return 1 +",
            "return 1 + 2",
        ),
        "Z0105" => (
            "Invalid match pattern",
            "Match arms require literals, enum variants (Enum.Variant), Some/None, Ok/Err, or '_'.",
            "match x { -a => 0, _ => 1 }",
            "match x { -1 => 0, _ => 1 }",
        ),
        "Z0106" => (
            "Invalid extern declaration",
            "Extern C declarations must specify a valid function signature.",
            "extern fn foo()",
            "extern \"C\" fn foo() -> i64",
        ),
        "Z1001" => (
            "Duplicate definition",
            "A function, struct, or enum with this name is already defined in scope.",
            "fn f() {} fn f() {}",
            "fn f() {} fn g() {}",
        ),
        "Z1002" => (
            "Missing entry point",
            "Executable programs must define 'fn main() -> i64'. Libraries use src/lib.zev and 'zev test'.",
            "fn helper() -> i64 { return 0 }",
            "fn main() -> i64 { return 0 }",
        ),
        "Z1003" => (
            "Missing return on path",
            "A non-void function can exit without returning a value.",
            "fn f(x: i64) -> i64 { if x > 0 { return 1 } }",
            "fn f(x: i64) -> i64 { if x > 0 { return 1 } return 0 }",
        ),
        "Z1004" => (
            "Undefined name or function",
            "The referenced variable, type, or function was not found in scope.",
            "return missing_var",
            "let x = 0; return x",
        ),
        "Z1005" => (
            "Type mismatch",
            "Expression type does not match the expected type. Zev performs no implicit numeric conversions.",
            "let x: i64 = \"hi\"",
            "let x: str = \"hi\"",
        ),
        "Z1006" => (
            "Argument count mismatch",
            "The function or builtin was called with the wrong number of arguments.",
            "vec_len()",
            "vec_len(ref v)",
        ),
        "Z1007" => (
            "Invalid control flow",
            "'break' or 'continue' can only be used inside a loop, or match is non-exhaustive.",
            "fn main() -> i64 { break; return 0 }",
            "fn main() -> i64 { while true { break } return 0 }",
        ),
        "Z1008" => (
            "Invalid contract expression",
            "'requires' and 'ensures' contracts must evaluate to bool.",
            "fn f(x: i64) -> i64 requires x { return x }",
            "fn f(x: i64) -> i64 requires x >= 0 { return x }",
        ),
        "Z1009" => (
            "Recursive struct cycle",
            "A struct contains itself by value, creating an infinite size.",
            "struct Node { next: Node }",
            "region r { /* allocate nodes in region */ }",
        ),
        "Z1010" => (
            "Import not found",
            "Could not resolve the imported module in local project, std/, or packages/.",
            "import does_not_exist",
            "import std.json",
        ),
        "Z1011" => (
            "Circular import",
            "Module imports must form a DAG with no cycles.",
            "a imports b, b imports a",
            "extract shared code into c.zev",
        ),
        "Z1012" => (
            "Invalid module path",
            "Malformed import declaration or unreadable module file.",
            "import ...",
            "import http",
        ),
        "Z1013" => (
            "Private item accessed outside module",
            "Items and struct fields are private by default. Mark them with 'pub' to export them across modules.",
            "fn helper() -> i64 { return 1 }",
            "pub fn helper() -> i64 { return 1 }",
        ),
        "Z2001" => (
            "Cannot assign to immutable binding",
            "'let' bindings are immutable. Use 'var' if the binding must be reassigned.",
            "let x = 1; x = 2",
            "var x = 1; x = 2",
        ),
        "Z2002" => (
            "Reference stored in struct/enum",
            "Second-class borrows (ref/mut) cannot be stored inside structs or enums.",
            "struct S { r: ref i64 }",
            "struct S { v: i64 }",
        ),
        "Z2003" => (
            "Cannot return local reference",
            "Functions cannot return a borrow pointing to a local variable.",
            "fn f() -> ref i64 { let x = 1; return ref x }",
            "fn f() -> i64 { let x = 1; return x }",
        ),
        "Z2004" => (
            "Conflicting borrow (aliasing)",
            "A 'mut' borrow cannot overlap with another 'ref' or 'mut' borrow of the same variable.",
            "f(mut x, ref x)",
            "let copy = x; f(mut x, ref copy)",
        ),
        "Z2005" => (
            "Cannot mut-borrow immutable binding",
            "A 'let' binding cannot be passed as 'mut'. Declare it with 'var'.",
            "let v = vec_new(r, 4); vec_push(mut v, 1)",
            "var v = vec_new(r, 4); vec_push(mut v, 1)",
        ),
        "Z2006" => (
            "Region escape",
            "A value allocated in a 'region r' cannot escape 'r' via return or outer assignment.",
            "region r { var v = vec_new[i64](r, 4); return v }",
            "region r { var v = vec_new[i64](r, 4); return vec_len(ref v) }",
        ),
        "Z2007" => (
            "Unsafe operation outside unsafe block",
            "Raw-pointer and volatile builtins (str_raw_ptr, ptr_read_*/ptr_write_*, volatile_read_*/volatile_write_*) require an explicit 'unsafe { ... }' block.",
            "let p = str_raw_ptr(s)",
            "var p = 0\nunsafe { p = str_raw_ptr(s) }",
        ),
        "Z2008" => (
            "Capturing closure escape",
            "A capturing closure borrows variables from its defining stack frame and cannot escape (return, struct field, variable reassignment, extern C, or sys_thread_spawn).",
            "fn make(k: i64) -> fn(i64) -> i64 {\n    return |x: i64| x + k\n}",
            "fn apply(x: i64, f: fn(i64) -> i64) -> i64 { return f(x) }\nlet k = 10\nlet y = apply(5, |x: i64| x + k)",
        ),
        "Z2009" => (
            "Unsafe cross-thread argument",
            "Passing region-allocated handles or raw pointers to 'sys_thread_spawn' risks use-after-free or data races if the parent region exits before 'sys_thread_join'.",
            "sys_thread_spawn(worker, str_raw_ptr(s))",
            "let counter = sys_atomic_new(0)?\nlet h = sys_thread_spawn(worker, counter)?",
        ),
        "Z3003" => (
            "Unsupported backend feature",
            "This construct is not yet lowered by the selected target backend.",
            "compile with --target linux-aarch64",
            "compile with --target linux-x86_64",
        ),
        _ => return None,
    };
    Some(DiagExplain {
        code: explain_static_code(code)?,
        title,
        summary,
        before,
        after,
    })
}

fn explain_static_code(code: &str) -> Option<&'static str> {
    Some(match code {
        "Z0001" => "Z0001",
        "Z0002" => "Z0002",
        "Z0003" => "Z0003",
        "Z0004" => "Z0004",
        "Z0005" => "Z0005",
        "Z0101" => "Z0101",
        "Z0102" => "Z0102",
        "Z0103" => "Z0103",
        "Z0104" => "Z0104",
        "Z0105" => "Z0105",
        "Z0106" => "Z0106",
        "Z1001" => "Z1001",
        "Z1002" => "Z1002",
        "Z1003" => "Z1003",
        "Z1004" => "Z1004",
        "Z1005" => "Z1005",
        "Z1006" => "Z1006",
        "Z1007" => "Z1007",
        "Z1008" => "Z1008",
        "Z1009" => "Z1009",
        "Z1010" => "Z1010",
        "Z1011" => "Z1011",
        "Z1012" => "Z1012",
        "Z1013" => "Z1013",
        "Z2001" => "Z2001",
        "Z2002" => "Z2002",
        "Z2003" => "Z2003",
        "Z2004" => "Z2004",
        "Z2005" => "Z2005",
        "Z2006" => "Z2006",
        "Z2007" => "Z2007",
        "Z2008" => "Z2008",
        "Z2009" => "Z2009",
        "Z3003" => "Z3003",
        _ => return None,
    })
}

pub fn zev_llms_doc(full: bool) -> String {
    let base = r#"# Zev Quick Reference (AI Agent Cheat-Sheet)
Memory-safe systems language -> direct native x86-64-v3 / ARM64 (no LLVM, no C compiler, no libc, no GC).

## Write This | Not That
| Write (Zev) | Not (Rust/Go/TS) |
|---|---|
| `let x = 1` / `var y = 2` | `let mut y = 2` |
| `pub fn f()` (private by default) | bare exported fn |
| `Vec[i64].from(r, [1, 2])` / `v.push(42)` | `vec![]` / `Vec::new()` |
| `const MASK: i64 = 0xFFFFFFFF` | `pub let MASK = ...` |
| `a.eq(b)` / `s.slice(lo, hi)` / `sb.as_str()` | `str_eq` / `str_slice` / `sbuf_as_str` |
| `ref T` / `mut T` (no `'a` lifetimes) | `&'a T` / `&mut T` |
| `region r { ... }` (O(1) bulk free) | heap `Box`/`Arc`/GC |
| `Color.Red` / `Option.Some` | `Color::Red` / `Option::Some` |
| `(-1) as u16` (`as` binds tighter than `-`) | `-1 as u16` |
| `println("$x")` / `println("${a + b}")` | `println!("{x}")` |
| `impl Point { fn len(ref self) -> f64 }` | `fn len(&self)` |
| `@derive(Eq, Hash, Show)` | `#[derive(...)]` |
| `//` comments only | `/* ... */` (rejected) |

## Types & Syntax
- Scalars: `i8 i16 i32 i64 isize u8 u16 u32 u64 usize f32 f64 bool str` (no implicit casts; use `as`)
- Containers: `Vec[T]` (scalars, `str`, `Option`, `Result`, `enum`, `struct`), `Slice[T]` (zero-copy view for any `Vec[T]`: `v.slice(lo, hi)`, `s.len()`, `s[i]`), `StrBuf`, `Option[T]`, `Result[T, E]` (1-word, `str`, `enum`, `struct`), `fn(A) -> B`
- Borrows (second-class): `ref x` (implicit on read calls), `mut x` (explicit on regular calls; auto-borrowed on `var`/`mut` method receivers). Never store refs in structs (`Z2002`) or return local refs (`Z2003`).
- Arenas: `region r { var v = Vec[i64].with_cap(r, 8); v.push(42); return v[0] }` (escape is `Z2006`)
- Errors: `Some(v)`/`None`, `Ok(v)`/`Err(e)`, `?` propagation (including `fn main() -> Result[i64, i64]`), `if let Some(v) = x { ... } else { ... }`, exhaustive `match` (`std.fs` provides `ErrorKind`, `error_kind(e)`, `error_msg(e)`)
- Tests: `@test fn test_name() -> i64 { return 0 }` (0 = pass, non-zero = fail)

## CLI (Zero-Arg Defaults Inside Project Dirs)
- `zev new <dir> [--lib]` — scaffold project (`zev.toml`, `.gitignore`, `README.md`, `src/main.zev|lib.zev`; `--lib` adds `CHANGELOG.md`, `LICENSE`)
- `zev run [--release]` — runs `src/main.zev`
- `zev build [--release] [--trace] [--symbols] [-o <out>] [--target <triple>]` — builds standalone binary (`--trace` prints trap stderr; `--symbols` adds ELF `.symtab` for `nm`/`gdb`/`perf`)
- `zev check [file.zev] [--json]` — checks project or single file (libs & test-only files work without `main`; clean `--json` prints `[]`)
- `zev test [file.zev|dir] [--release] [--json]` — runs `@test` functions
- `zev doc [file.zev|std.<mod>|pkg] [--compact|--json]` — extracts API docs without reading whole files
- `zev map [query] [--json]` — searches fn/struct/enum/trait & builtin signatures across project, `std/`, and `packages/`
- `zev show [--sig|--callers] [--json] <sym> [path]` — shows exact definitions and call sites (skips comments/strings/decls)
- `zev fmt [--check] [--stdout]` — formats `.zev` files in place by default
- `zev explain <Zxxxx> [--json]` — explains any diagnostic code with before/after fix
- `zev llms --full` — prints full reference + live builtin signatures

## Project Layout (`zev.toml`)
`[package]` (name, version, description, license) + `[environment]` (`sdk = ">=0.2.0"`). Entry auto-detected: `src/main.zev` or `src/lib.zev`.
"#;
    if !full {
        return base.to_string();
    }

    let mut out = String::from(base);
    out.push_str(r#"
## Method & Container Quick Reference
- `Vec[T]`: `Vec[T].with_cap(r, cap)`, `Vec[T].filled(r, count, val)`, `Vec[T].from(r, [...])`, `v.push(val)`, `v.pop()`, `v.len()`, `v.cap()`, `v.is_empty()`, `v.clear()`, `v.slice(lo, hi)`, `v[i]`, `v[i] = val`
- `Map[K, V]` / `Set[T]`: `Map[K, V].with_cap(r, cap)` / `Set[T].with_cap(r, cap)` (pass explicit defaults for non-primitive types), `m.insert(k, v)`, `m.get(k)`, `m.remove(k)`, `s.insert(k)`, `s.contains(k)`, `s.remove(k)`, `s.count()` (power-of-two capacity)
- `StrBuf`: `StrBuf.with_cap(r, cap)`, `sb.push_str(s)`, `sb.push_byte(b)`, `sb.as_str()`, `sb.len()`, `sb.is_empty()`, `sb.clear()`
- `str`: `s.len()`, `s.is_empty()`, `s.byte_at(i)` (`i64`), `s.slice(start, end)`, `s.eq(other)`, plus `std.str` UFCS (`s.trim()`, `s.starts_with(p)`, `s.ends_with(x)`, `s.contains(n)`). Chaining works on calls, `xs[i].method()`/`xs[i].field`, `unwrap_or(...)`, and rvalue constructors like `Regex.new("...").is_match(s)`. `impl` methods take priority over free functions of the same name.
- Control flow: `if cond { ... } else { ... }`, `if c { a } else { b }`, `while cond { ... }`, `for i in 0..n { ... }`, `match x { ... }`
- Known pitfalls: `as` binds tighter than unary `-`; signed `i64` traps on overflow (use `u64` or `std.bits.wrap_*_u32` for wrapping 32-bit math); `ptr_read_*`/`ptr_write_*`/`str_raw_ptr` require `unsafe { ... }` (`Z2007`); `sys_thread_spawn` rejects region-backed/raw-ptr args outside `unsafe` (`Z2009`); capturing closures (`|x: i64| x + k`) are stack-scoped and cannot escape (`Z2008`).

## Import Resolution Order
1. Local project (`./<name>.zev`)
2. Built-in SDK (`std/<name>.zev`): `algo`, `base64`, `bigint`, `bits`, `char`, `cli`, `core`, `csv` (`Csv`, `Field`), `env`, `fs` (`ErrorKind`, `error_kind`, `error_msg`, `remove_file`, `rename`, `chmod`), `hash`, `io`, `json` (`JsonObj`, `JsonWriter`), `map` (`Map`), `math`, `net`, `path` (`Path`), `process`, `regex` (`Regex`, `Match`), `set` (`Set`), `sha256`, `sort` (`sort_i64`, `sort_by`), `str` (`Split`, `Lines`, `parse_i64`, `trim`, `starts_with`, `ends_with`, `contains`), `time` (`Date`), `toml` (`Toml`), `url` (`Url`), `uuid`
3. First-party packages (`packages/<name>/src/main.zev`): `crypto`, `http`, `kv`, `redis`, `tls`, `ws` (superseded by `std/`: `csv`, `regex`; scaffolds/design: `gzip`, `sqlite`, `tar`, `zevui`)

## Diagnostic Codes (`zev explain <Zxxxx> [--json]`)
- `Z0001..Z0005`: Lexer (char, string, int literal, escape, block comment)
- `Z0101..Z0106`: Parser (token, decl, param, expr, pattern, extern)
- `Z1001..Z1013`: Type/Name/Module (dup, main, return, undef, type, arity, flow, contract, cycle, import, private visibility)
- `Z2001..Z2007`: Safety (immutable assign, ref-in-struct, return local ref, alias, mut-of-let, region escape, unsafe required)
- `Z3003`: Target backend unsupported feature

## JSON Diagnostic Schema (`--json`)
`[{"severity":"error|warning","code":"Zxxxx","file":"...","line":N,"col":N,"span":{"start":S,"end":E},"snippet":"...","message":"...","help":"...|null","notes":[...],"fix":{"file":"...","span":{"start":S,"end":E},"replacement":"..."}|null}]`
Clean `zev check --json` prints `[]` and exits `0`.

## Targets (`--target`)
`linux-x86_64`, `linux-aarch64`, `macos-x86_64`, `macos-aarch64`, `windows-x86_64`, `wasm32`

## Exit Codes
`0` = ok | `1` = compile/test/fmt error | `2` = CLI usage error

## Builtins (auto-generated from `src/builtins.rs`)
"#);
    for b in crate::builtins::ALL {
        out.push_str("- `");
        out.push_str(b.signature);
        out.push_str("`\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_diagnostic_includes_severity_snippet_notes_and_fix() {
        let src = "fn main() -> i64 {\n    let x = 1\n    x = 2\n    return x\n}\n";
        let start = src.find("x = 2").unwrap();
        let let_pos = src.find("let x").unwrap();
        let d = Diagnostic::new(
            "Z2001",
            "cannot assign to immutable 'x'",
            Span::new(start, start + 5),
        )
        .with_help("declare 'x' with 'var'")
        .with_note(
            None,
            Span::new(let_pos, let_pos + 5),
            "immutable binding declared here",
        )
        .with_fix(None, Span::new(let_pos, let_pos + 3), "var");
        let j = d.format_json("main.zev", src);
        assert!(j.contains("\"severity\":\"error\""));
        assert!(j.contains("\"code\":\"Z2001\""));
        assert!(j.contains("\"snippet\":\"    x = 2\""));
        assert!(j.contains("\"notes\":[{\"file\":\"main.zev\""));
        assert!(j.contains("\"replacement\":\"var\""));
        let h = d.format_human("main.zev", src);
        assert!(
            h.contains("error[")
                && h.contains("Z2001")
                && h.contains("cannot assign to immutable 'x'")
        );
        assert!(h.contains("immutable binding declared here (main.zev:2:5)"));
        assert!(h.contains("╰─ declare 'x' with 'var'"));
    }

    #[test]
    fn explain_covers_core_codes() {
        for c in ["Z0003", "Z1002", "Z1005", "Z2001", "Z2004", "Z2006"] {
            let ex = explain_code(c).expect(c);
            assert_eq!(ex.code, c);
            assert!(ex.format_json().contains(c));
        }
        assert!(explain_code("Z9999").is_none());
    }
}
