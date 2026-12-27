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
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub help: Option<String>,
    pub file: Option<String>,
    pub is_warning: bool,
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

    pub fn line_col(&self, source: &str) -> (usize, usize) {
        let start = (self.span.start as usize).min(source.len());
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

    pub fn format_human(&self, file: &str, source: &str) -> String {
        let mut cache = HashMap::new();
        self.format_human_cached(file, source, &mut cache)
    }

    pub fn format_json(&self, file: &str, source: &str) -> String {
        let mut cache = HashMap::new();
        self.format_json_cached(file, source, &mut cache)
    }

    fn resolve_source<'a>(
        &'a self,
        file: &'a str,
        source: &'a str,
        cache: &'a mut HashMap<String, String>,
    ) -> (&'a str, &'a str) {
        if let Some(f) = &self.file
            && f != file
        {
            if let std::collections::hash_map::Entry::Vacant(e) = cache.entry(f.clone())
                && let Ok(txt) = std::fs::read_to_string(f)
            {
                e.insert(txt);
            }
            if let Some(cached) = cache.get(f) {
                return (f.as_str(), cached.as_str());
            }
            return (f.as_str(), source);
        }
        (file, source)
    }

    fn format_human_cached(
        &self,
        file: &str,
        source: &str,
        cache: &mut HashMap<String, String>,
    ) -> String {
        let (eff_file, eff_source) = self.resolve_source(file, source, cache);
        let (line, col) = self.line_col(eff_source);
        let line_text = eff_source.lines().nth(line.saturating_sub(1)).unwrap_or("");
        let kind = if self.is_warning { "warning" } else { "error" };
        let mut out = format!(
            "{}[{}]: {}\n  --> {}:{}:{}\n",
            kind, self.code, self.message, eff_file, line, col
        );
        out.push_str(&format!("{:>4} | {}\n", line, line_text));
        let caret_pos = col.saturating_sub(1);
        let span_len = (self.span.end.saturating_sub(self.span.start) as usize).max(1);
        let caret_len = span_len.min(line_text.len().saturating_sub(caret_pos).max(1));
        out.push_str(&format!(
            "     | {}{}\n",
            " ".repeat(caret_pos),
            "^".repeat(caret_len)
        ));
        if let Some(help) = &self.help {
            out.push_str(&format!("     = help: {}\n", help));
        }
        out
    }

    fn format_json_cached(
        &self,
        file: &str,
        source: &str,
        cache: &mut HashMap<String, String>,
    ) -> String {
        let (eff_file, eff_source) = self.resolve_source(file, source, cache);
        let (line, col) = self.line_col(eff_source);
        let help_json = match &self.help {
            Some(h) => format!("\"{}\"", escape_json(h)),
            None => "null".to_string(),
        };
        format!(
            "{{\"code\":\"{}\",\"file\":\"{}\",\"line\":{},\"col\":{},\"span\":{{\"start\":{},\"end\":{}}},\"message\":\"{}\",\"help\":{}}}",
            escape_json(self.code),
            escape_json(eff_file),
            line,
            col,
            self.span.start,
            self.span.end,
            escape_json(&self.message),
            help_json
        )
    }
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
