use rustc_lexer::TokenKind;

/// A non-whitespace, non-comment lexer token retained for structural matching.
struct Token<'a> {
    /// Lexer token category used by keyword and literal checks.
    kind: TokenKind,
    /// Original token text sliced from the source.
    text: &'a str,
    /// Byte offset where the token starts in the source.
    start: usize,
    /// Zero-based line where the token starts.
    start_line: usize,
    /// Zero-based line where the token ends.
    end_line: usize,
}

/// End marker found for an `unsafe fn` declaration or body.
enum UnsafeFnEnd {
    /// Token index of the opening brace for a function body.
    Body(usize),
    /// Token index of the semicolon for a declaration without a body.
    Semicolon(usize),
}

/// Counts effective safe and unsafe lines in a Rust source string.
///
/// The returned tuple is `(safe_lines, unsafe_lines)`. A line is effective when
/// non-comment code contributes at least one non-whitespace character. Blank
/// lines and comment-only lines are excluded, while a line containing code and
/// a comment counts once.
///
/// An explicit `unsafe` block or `unsafe fn` item marks every effective line
/// from the `unsafe` keyword through the closing brace, or through the
/// declaration semicolon for a bodyless function. Other `unsafe` uses mark only
/// the keyword line. A line covered by multiple regions counts once as unsafe,
/// and text inside comments or literals cannot open an unsafe region.
///
/// # Errors
///
/// Returns an error when a token byte range is invalid, lexer output does not
/// cover the whole source, a block comment is unterminated, or a recognized
/// unsafe block or `unsafe fn` body lacks its closing brace.
pub fn count_lines(source: &str) -> Result<(usize, usize), String> {
    let line_count = count_newlines(source) + 1;
    let mut code_lines = vec![false; line_count];
    let mut tokens = Vec::new();

    let mut offset = 0usize;
    let mut line = 0usize;
    for raw in rustc_lexer::tokenize(source) {
        let start = offset;
        let end = start + raw.len;
        let text = source
            .get(start..end)
            .ok_or_else(|| format!("lexer returned invalid byte range {start}..{end}"))?;
        let start_line = line;
        let end_line = start_line + count_newlines(text);

        match raw.kind {
            TokenKind::Whitespace | TokenKind::LineComment => {}
            TokenKind::BlockComment { terminated, .. } => {
                if !terminated {
                    return Err(format!(
                        "unterminated block comment starting on line {}",
                        start_line + 1
                    ));
                }
            }
            kind => {
                mark_code_lines(text, start_line, &mut code_lines);
                tokens.push(Token {
                    kind,
                    text,
                    start,
                    start_line,
                    end_line,
                });
            }
        }

        offset = end;
        line = end_line;
    }

    if offset != source.len() {
        return Err(format!("lexer consumed {offset} of {} bytes", source.len()));
    }

    let mut unsafe_diff = vec![0i32; line_count + 1];

    for index in 0..tokens.len() {
        if !is_unsafe_keyword(source, &tokens, index) {
            continue;
        }

        let unsafe_line = tokens[index].start_line;
        mark_unsafe_range(&mut unsafe_diff, unsafe_line, unsafe_line);

        if index + 1 >= tokens.len() {
            continue;
        }

        if tokens[index + 1].text == "{" {
            let close = find_matching_brace(&tokens, index + 1).ok_or_else(|| {
                format!(
                    "unterminated unsafe block starting on line {}",
                    unsafe_line + 1
                )
            })?;
            mark_unsafe_range(&mut unsafe_diff, unsafe_line, tokens[close].end_line);
            continue;
        }

        if let Some(fn_index) = unsafe_fn_index(&tokens, index + 1) {
            match find_unsafe_fn_end(&tokens, fn_index) {
                Some(UnsafeFnEnd::Body(open)) => {
                    let close = find_matching_brace(&tokens, open).ok_or_else(|| {
                        format!(
                            "unterminated unsafe fn body starting on line {}",
                            unsafe_line + 1
                        )
                    })?;
                    mark_unsafe_range(&mut unsafe_diff, unsafe_line, tokens[close].end_line);
                }
                Some(UnsafeFnEnd::Semicolon(semi)) => {
                    mark_unsafe_range(&mut unsafe_diff, unsafe_line, tokens[semi].end_line);
                }
                None => {}
            }
        }
    }

    let mut safe_lines = 0usize;
    let mut unsafe_lines = 0usize;
    let mut active_unsafe = 0i32;
    for (line_index, is_code) in code_lines.iter().enumerate() {
        active_unsafe += unsafe_diff[line_index];
        if !*is_code {
            continue;
        }
        if active_unsafe > 0 {
            unsafe_lines += 1;
        } else {
            safe_lines += 1;
        }
    }

    Ok((safe_lines, unsafe_lines))
}

/// Counts LF bytes in `text`.
///
/// Only `\n` is treated as a line break, matching lexer line accounting. Lone
/// carriage returns are not counted.
fn count_newlines(text: &str) -> usize {
    text.as_bytes()
        .iter()
        .filter(|&&byte| byte == b'\n')
        .count()
}

/// Marks each line spanned by token text that contains non-whitespace.
///
/// `start_line` is zero-based and lines are split on `\n`. Empty or
/// whitespace-only segments inside a multiline token remain unmarked.
fn mark_code_lines(text: &str, start_line: usize, code_lines: &mut [bool]) {
    let mut line = start_line;
    let mut segment_start = 0usize;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            if text[segment_start..index]
                .chars()
                .any(|ch| !ch.is_whitespace())
            {
                code_lines[line] = true;
            }
            line += 1;
            segment_start = index + 1;
        }
    }
    if text[segment_start..].chars().any(|ch| !ch.is_whitespace()) {
        code_lines[line] = true;
    }
}

/// Adds an inclusive line range to a difference array.
///
/// No entry is changed when `start_line` is after `end_line` or out of bounds.
/// Otherwise the range starts at `start_line`, and the closing decrement is
/// written only when `end_line + 1` is inside the array.
fn mark_unsafe_range(diff: &mut [i32], start_line: usize, end_line: usize) {
    if start_line > end_line || start_line >= diff.len() {
        return;
    }
    diff[start_line] += 1;
    if end_line + 1 < diff.len() {
        diff[end_line + 1] -= 1;
    }
}

/// Reports whether a token is a real `unsafe` keyword rather than a raw
/// identifier.
///
/// The token must have identifier kind and exact text `unsafe`, with no `r#`
/// prefix in the source bytes directly before it.
fn is_unsafe_keyword(source: &str, tokens: &[Token<'_>], index: usize) -> bool {
    let token = &tokens[index];
    if token.text != "unsafe" || !matches!(&token.kind, TokenKind::Ident) {
        return false;
    }

    let bytes = source.as_bytes();
    let is_raw_ident =
        token.start >= 2 && bytes[token.start - 2] == b'r' && bytes[token.start - 1] == b'#';
    !is_raw_ident
}

/// Returns the `fn` token index when `start` begins the `fn` or `extern` part
/// of an `unsafe fn` header.
///
/// Accepts `fn` directly or `extern` followed by an optional string literal
/// and then `fn`.
fn unsafe_fn_index(tokens: &[Token<'_>], start: usize) -> Option<usize> {
    let first = tokens.get(start)?;
    if first.text == "fn" {
        return Some(start);
    }
    if first.text != "extern" {
        return None;
    }

    let mut index = start + 1;
    let next = tokens.get(index)?;
    if next.text != "fn" {
        if !matches!(&next.kind, TokenKind::Literal { .. }) {
            return None;
        }
        index += 1;
    }

    if tokens.get(index).is_some_and(|token| token.text == "fn") {
        Some(index)
    } else {
        None
    }
}

/// Reports whether a token can serve as a function name during matching.
///
/// Accepts identifier tokens, the `$` token, or token text starting with `r#`
/// whose remainder is non-empty and contains no double quote.
fn looks_like_fn_name(token: &Token<'_>) -> bool {
    if matches!(&token.kind, TokenKind::Ident) || token.text == "$" {
        return true;
    }
    token
        .text
        .strip_prefix("r#")
        .is_some_and(|name| !name.is_empty() && !name.contains('"'))
}

/// Finds the body brace or declaration semicolon following an `unsafe fn` name.
///
/// Tracks parenthesis, bracket, brace, and generic angle nesting. Generic
/// angles are tracked only at the top level, and a `>` immediately following
/// `-` or `=` is treated as an arrow tail rather than a closing angle.
///
/// Returns `None` when no valid function name follows `fn`, when a closing
/// parenthesis, bracket, or brace is unbalanced, or when neither a body brace
/// nor a semicolon is found.
fn find_unsafe_fn_end(tokens: &[Token<'_>], fn_index: usize) -> Option<UnsafeFnEnd> {
    let name_index = fn_index.checked_add(1)?;
    if !looks_like_fn_name(tokens.get(name_index)?) {
        return None;
    }

    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut angle_depth = 0usize;

    for index in (name_index + 1)..tokens.len() {
        match tokens[index].text {
            "(" => paren_depth += 1,
            ")" => {
                if paren_depth == 0 {
                    return None;
                }
                paren_depth -= 1;
            }
            "[" => bracket_depth += 1,
            "]" => {
                if bracket_depth == 0 {
                    return None;
                }
                bracket_depth -= 1;
            }
            "{" => {
                if paren_depth == 0 && bracket_depth == 0 && brace_depth == 0 && angle_depth == 0 {
                    return Some(UnsafeFnEnd::Body(index));
                }
                brace_depth += 1;
            }
            "}" => {
                if brace_depth == 0 {
                    return None;
                }
                brace_depth -= 1;
            }
            "<" if paren_depth == 0 && bracket_depth == 0 && brace_depth == 0 => {
                angle_depth += 1;
            }
            ">" if paren_depth == 0 && bracket_depth == 0 && brace_depth == 0 => {
                if angle_depth > 0 && !is_arrow_tail(tokens, index) {
                    angle_depth -= 1;
                }
            }
            ";" if paren_depth == 0
                && bracket_depth == 0
                && brace_depth == 0
                && angle_depth == 0 =>
            {
                return Some(UnsafeFnEnd::Semicolon(index));
            }
            _ => {}
        }
    }

    None
}

/// Reports whether a `>` token is the tail of `->` or `=>`.
///
/// Arrow tails must not reduce the generic angle depth tracked by
/// [`find_unsafe_fn_end`].
fn is_arrow_tail(tokens: &[Token<'_>], index: usize) -> bool {
    index > 0 && matches!(tokens[index - 1].text, "-" | "=")
}

/// Finds the closing brace matching the `{` at `open_index`.
///
/// Scans forward while tracking nested braces and returns the token index where
/// depth returns to zero. Returns `None` if the brace is unmatched.
fn find_matching_brace(tokens: &[Token<'_>], open_index: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open_index) {
        match token.text {
            "{" => depth += 1,
            "}" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::count_lines;

    #[test]
    fn ignores_unsafe_in_strings_and_nested_comments() {
        let source = r##"fn main() {
    let text = "unsafe { }";
    /* outer
       /* nested unsafe { */
       still comment
    */
    let raw = r#"unsafe { }"#;
    // unsafe {
}
"##;

        assert_eq!(count_lines(source), Ok((4, 0)));
    }

    #[test]
    fn deduplicates_nested_unsafe_blocks_and_mixed_lines() {
        let source = r"fn main() {
    let outer = unsafe {
        unsafe { work() };
        finish()
    };
    let mixed = unsafe { work() }; let safe = 1;
    let plain = 2;
}
";

        assert_eq!(count_lines(source), Ok((3, 5)));
    }

    #[test]
    fn counts_multiline_unsafe_fn_signature_and_body() {
        let source = r#"unsafe extern "C" fn convert<T>(
    value: T,
) -> T
where
    T: Copy,
{
    value
}

trait Ops {
    unsafe fn declared(&self);
}
"#;

        assert_eq!(count_lines(source), Ok((2, 9)));
    }

    #[test]
    fn marks_only_keyword_line_for_other_unsafe_declarations() {
        let source = r#"unsafe trait Marker {}

unsafe impl Marker for Thing {}

unsafe extern "C" {
    fn external();
}

#[unsafe(export_name = "entry")]
fn entry() {}

type Callback = unsafe fn();

fn safe() {}
"#;

        assert_eq!(count_lines(source), Ok((4, 5)));
    }

    #[test]
    fn returns_zero_for_no_effective_code() {
        assert_eq!(count_lines(""), Ok((0, 0)));
        assert_eq!(count_lines(" \t\r\n\n"), Ok((0, 0)));

        let comments = r"// line comment
/// doc comment
/* block
   /* nested */
*/
";
        assert_eq!(count_lines(comments), Ok((0, 0)));
    }
}
