/// Canonical, comment-preserving, idempotent formatter for Zev source code.
/// Enforces 4-space brace indentation, strips trailing whitespace, collapses
/// consecutive blank lines, and guarantees a single trailing newline.
pub fn format_source(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut indent: usize = 0;
    let mut prev_blank = true; // suppresses leading blank lines
    let mut in_block_comment: usize = 0;

    for raw_line in source.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            if !prev_blank {
                out.push('\n');
                prev_blank = true;
            }
            continue;
        }

        // Count leading '}' outside comments/strings to dedent the closing line itself.
        let (leading_closes, net_delta, next_block_depth) = scan_braces(trimmed, in_block_comment);

        let is_contract = trimmed.starts_with("requires ") || trimmed.starts_with("ensures ");
        let line_indent =
            indent.saturating_sub(leading_closes) + usize::from(is_contract && indent == 0);
        for _ in 0..line_indent {
            out.push_str("    ");
        }
        out.push_str(trimmed);
        out.push('\n');

        let new_indent = (indent as isize) + net_delta;
        indent = new_indent.max(0) as usize;
        in_block_comment = next_block_depth;
        prev_blank = false;
    }

    // Trim trailing blank line while keeping exactly one final newline.
    while out.ends_with("\n\n") {
        out.pop();
    }
    if out.is_empty() {
        out
    } else {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out
    }
}

/// Returns `(leading_close_braces, net_brace_delta, end_block_comment_depth)`.
fn scan_braces(line: &str, mut block_depth: usize) -> (usize, isize, usize) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    let mut leading_closes = 0usize;
    let mut seen_code = false;
    let mut delta = 0isize;

    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();

        if block_depth > 0 {
            if b == b'/' && next == Some(b'*') {
                block_depth += 1;
                i += 2;
                continue;
            }
            if b == b'*' && next == Some(b'/') {
                block_depth -= 1;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }

        if in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }

        if b == b'/' && next == Some(b'/') {
            break;
        }
        if b == b'/' && next == Some(b'*') {
            block_depth += 1;
            i += 2;
            continue;
        }
        if b == b'"' {
            in_str = true;
            seen_code = true;
            i += 1;
            continue;
        }
        if b == b'{' {
            delta += 1;
            seen_code = true;
        } else if b == b'}' {
            delta -= 1;
            if !seen_code {
                leading_closes += 1;
            }
        } else if !b.is_ascii_whitespace() {
            seen_code = true;
        }
        i += 1;
    }

    (leading_closes, delta, block_depth)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_indentation_and_is_idempotent() {
        let messy = "\n\nfn main() -> i64 {   \nvar x = 1\n\n\nif x == 1 {\nreturn 42   \n}\nreturn 0\n}\n\n";
        let expected = "fn main() -> i64 {\n    var x = 1\n\n    if x == 1 {\n        return 42\n    }\n    return 0\n}\n";
        let formatted = format_source(messy);
        assert_eq!(formatted, expected);
        assert_eq!(format_source(&formatted), formatted);
    }

    #[test]
    fn preserves_braces_in_strings_and_comments() {
        let src = "fn main() -> i64 {\n    write_str(\"{{{\") // } }\n    return 0\n}\n";
        assert_eq!(format_source(src), src);
    }
}
