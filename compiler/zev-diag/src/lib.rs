pub mod codes;

use std::fmt;

pub use codes::DiagCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub line: usize,
    pub col: usize,
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(line: usize, col: usize, start: usize, end: usize) -> Self {
        Self { line, col, start, end }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AstPatch {
    pub op: &'static str,
    pub replacement_code: String,
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub category: &'static str,
    pub file: String,
    pub span: Span,
    pub message: String,
    pub hint: Option<String>,
    pub suggested_ast_patch: Option<AstPatch>,
}

impl Diagnostic {
    pub fn error(
        code: &'static str,
        category: &'static str,
        file: impl Into<String>,
        span: Span,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code,
            severity: Severity::Error,
            category,
            file: file.into(),
            span,
            message: message.into(),
            hint: None,
            suggested_ast_patch: None,
        }
    }

    pub fn from_code(
        dc: DiagCode,
        file: impl Into<String>,
        span: Span,
        message: impl Into<String>,
    ) -> Self {
        Self::error(dc.code, dc.category, file, span, message)
    }

    pub fn is(&self, dc: DiagCode) -> bool {
        self.code == dc.code
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn with_patch(
        mut self,
        op: &'static str,
        replacement_code: impl Into<String>,
    ) -> Self {
        self.suggested_ast_patch = Some(AstPatch {
            op,
            replacement_code: replacement_code.into(),
        });
        self
    }

    pub fn to_json(&self) -> String {
        let hint_json = match &self.hint {
            Some(h) => format!("\"{}\"", escape_json(h)),
            None => "null".to_string(),
        };
        let patch_json = match &self.suggested_ast_patch {
            Some(p) => format!(
                "{{\"op\":\"{}\",\"replacement_code\":\"{}\"}}",
                escape_json(p.op),
                escape_json(&p.replacement_code)
            ),
            None => "null".to_string(),
        };
        format!(
            concat!(
                "{{",
                "\"code\":\"{}\",",
                "\"severity\":\"{}\",",
                "\"category\":\"{}\",",
                "\"span\":{{\"file\":\"{}\",\"line\":{},\"col\":{},\"start\":{},\"end\":{}}},",
                "\"message\":\"{}\",",
                "\"hint\":{},",
                "\"suggested_ast_patch\":{}",
                "}}"
            ),
            escape_json(self.code),
            self.severity.as_str(),
            escape_json(self.category),
            escape_json(&self.file),
            self.span.line,
            self.span.col,
            self.span.start,
            self.span.end,
            escape_json(&self.message),
            hint_json,
            patch_json
        )
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{}[{}]: {}",
            self.severity.as_str(),
            self.code,
            self.message
        )?;
        writeln!(f, " --> {}:{}:{}", self.file, self.span.line, self.span.col)?;
        if let Some(hint) = &self.hint {
            writeln!(f, "  = help: {hint}")?;
        }
        Ok(())
    }
}

pub fn escape_json(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn format_diagnostics_json(
    file: &str,
    diags: &[Diagnostic],
    elapsed_ms: f64,
    items_count: usize,
) -> String {
    let status = if diags.iter().any(|d| d.severity == Severity::Error) {
        "failed"
    } else {
        "ok"
    };
    let diag_list: Vec<String> = diags.iter().map(Diagnostic::to_json).collect();
    format!(
        "{{\"status\":\"{}\",\"file\":\"{}\",\"compile_time_ms\":{:.3},\"items\":{},\"diagnostics\":[{}]}}",
        status,
        escape_json(file),
        elapsed_ms,
        items_count,
        diag_list.join(",")
    )
}
