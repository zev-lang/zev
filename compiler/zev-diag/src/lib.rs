pub mod codes;

use std::collections::HashMap;
use std::fmt;
use std::fs;

pub use codes::{DiagCode, ALL_CODES, lookup_code};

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

    pub fn warning(
        code: &'static str,
        category: &'static str,
        file: impl Into<String>,
        span: Span,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code,
            severity: Severity::Warning,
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

    /// Render this diagnostic with `miette` graphical source snippets when source text is available.
    pub fn render(&self, source: Option<&str>) -> String {
        let loaded;
        let src = match source {
            Some(s) => Some(s),
            None => {
                loaded = fs::read_to_string(&self.file).ok();
                loaded.as_deref()
            }
        };

        let Some(src) = src else {
            return self.to_string();
        };

        let mut diag = miette::MietteDiagnostic::new(self.message.clone())
            .with_code(self.code)
            .with_severity(match self.severity {
                Severity::Error => miette::Severity::Error,
                Severity::Warning => miette::Severity::Warning,
            });

        if let Some(help) = self
            .hint
            .as_deref()
            .or_else(|| lookup_code(self.code).and_then(|c| c.help))
        {
            diag = diag.with_help(help.to_string());
        }

        if let Some((offset, len)) = span_range_in_source(src, self.span) {
            let label = lookup_code(self.code)
                .map(|c| c.title.to_string())
                .unwrap_or_else(|| self.category.to_string());
            diag = diag.with_label(miette::LabeledSpan::at(offset..offset + len, label));
        }

        let report = miette::Report::new(diag)
            .with_source_code(miette::NamedSource::new(&self.file, src.to_string()));
        let mut out = String::new();
        let handler = miette::GraphicalReportHandler::new();
        if handler.render_report(&mut out, report.as_ref()).is_ok() {
            out
        } else {
            self.to_string()
        }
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

fn span_range_in_source(src: &str, span: Span) -> Option<(usize, usize)> {
    if src.is_empty() {
        return None;
    }
    let start = span.start.min(src.len().saturating_sub(1));
    let mut end = span.end.min(src.len());
    if end <= start {
        // Advance at least one UTF-8 character so miette highlights a visible token.
        let ch_len = src[start..].chars().next().map_or(0, char::len_utf8);
        end = (start + ch_len).min(src.len());
    }
    Some((start, end.saturating_sub(start)))
}

/// Render a slice of diagnostics to stderr, caching file reads per file path.
pub fn render_diagnostics(diags: &[Diagnostic]) {
    let mut file_cache: HashMap<&str, Option<String>> = HashMap::new();
    for d in diags {
        let source = file_cache
            .entry(d.file.as_str())
            .or_insert_with(|| fs::read_to_string(&d.file).ok())
            .as_deref();
        eprint!("{}", d.render(source));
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
        if let Some(hint) = self
            .hint
            .as_deref()
            .or_else(|| lookup_code(self.code).and_then(|c| c.help))
        {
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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn all_diag_codes_are_unique() {
        let mut seen = HashSet::new();
        for dc in ALL_CODES {
            assert!(seen.insert(dc.code), "duplicate diagnostic code: {}", dc.code);
            assert!(lookup_code(dc.code).is_some());
        }
    }

    #[test]
    fn miette_render_includes_code_message_and_snippet() {
        let src = "let x: i64 = \"hello\"\n";
        let d = Diagnostic::from_code(
            codes::TYPE_MISMATCH,
            "main.zev",
            Span::new(1, 14, 13, 20),
            "expected `i64`, found `str`",
        )
        .with_hint("Change the type annotation to `str`.");
        let rendered = d.render(Some(src));
        assert!(rendered.contains("E0202"), "rendered:\n{rendered}");
        assert!(rendered.contains("expected `i64`, found `str`"), "rendered:\n{rendered}");
        assert!(rendered.contains("main.zev"), "rendered:\n{rendered}");
        assert!(rendered.contains("Change the type annotation"), "rendered:\n{rendered}");
    }
}
