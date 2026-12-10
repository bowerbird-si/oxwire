//! Token-aware ES module wrapper for Oxwire component scripts.
//!
//! Hoists top-level static `import` declarations above `export function run($wire, $js)`
//! and rejects top-level `export` declarations (which cannot appear inside `run`).

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrevToken {
    ExprAllowed,
    ExprEnded,
    MemberDot,
    ControlHead,
}

const ERR_TOP_LEVEL_EXPORT: &str = "Oxwire component scripts run inside `export function run($wire, $js)`; remove top-level `export` or import helpers from a separate module";
const ERR_INVALID_IMPORT: &str =
    "Oxwire component script contains an incomplete top-level `import` declaration";

/// Validates and wraps a component script body inside `export function run($wire, $js)`.
pub(crate) fn wrap_component_script(source: &str) -> Result<String, String> {
    let normalized = normalize_line_endings(source);
    let trimmed = normalized.trim();
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut paren_stack: Vec<bool> = Vec::new();
    let mut template_stack: Vec<usize> = Vec::new();
    let mut prev = PrevToken::ExprAllowed;
    let mut imports: Vec<String> = Vec::new();
    let mut body = String::with_capacity(trimmed.len());
    let mut copy_from = 0usize;

    while i < bytes.len() {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comment
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i = skip_line_comment(bytes, i);
            continue;
        }

        // Block comment
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment(bytes, i);
            continue;
        }

        // Single or double quoted string
        if b == b'\'' || b == b'"' {
            i = skip_quoted(bytes, i, b);
            prev = PrevToken::ExprEnded;
            continue;
        }

        // Template literal start
        if b == b'`' {
            let (next_i, entered_expr) =
                scan_template_chunk(bytes, i + 1, brace_depth, &mut template_stack, &mut brace_depth);
            i = next_i;
            prev = if entered_expr {
                PrevToken::ExprAllowed
            } else {
                PrevToken::ExprEnded
            };
            continue;
        }

        // Regex literal vs division operator
        if b == b'/' {
            if matches!(prev, PrevToken::ExprAllowed | PrevToken::ControlHead) {
                i = skip_regex(bytes, i);
                prev = PrevToken::ExprEnded;
            } else {
                i += 1;
                if bytes.get(i) == Some(&b'=') {
                    i += 1;
                }
                prev = PrevToken::ExprAllowed;
            }
            continue;
        }

        // Grouping & delimiters
        match b {
            b'{' => {
                brace_depth += 1;
                i += 1;
                prev = PrevToken::ExprAllowed;
                continue;
            }
            b'}' => {
                brace_depth = brace_depth.saturating_sub(1);
                if template_stack.last().copied() == Some(brace_depth) {
                    template_stack.pop();
                    let (next_i, entered_expr) =
                        scan_template_chunk(bytes, i + 1, brace_depth, &mut template_stack, &mut brace_depth);
                    i = next_i;
                    prev = if entered_expr {
                        PrevToken::ExprAllowed
                    } else {
                        PrevToken::ExprEnded
                    };
                } else {
                    i += 1;
                    prev = PrevToken::ExprAllowed;
                }
                continue;
            }
            b'(' => {
                paren_stack.push(prev == PrevToken::ControlHead);
                i += 1;
                prev = PrevToken::ExprAllowed;
                continue;
            }
            b')' => {
                let was_control = paren_stack.pop().unwrap_or(false);
                i += 1;
                prev = if was_control {
                    PrevToken::ExprAllowed
                } else {
                    PrevToken::ExprEnded
                };
                continue;
            }
            b'[' => {
                bracket_depth += 1;
                i += 1;
                prev = PrevToken::ExprAllowed;
                continue;
            }
            b']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                i += 1;
                prev = PrevToken::ExprEnded;
                continue;
            }
            b'.' => {
                if bytes.get(i + 1) == Some(&b'.') && bytes.get(i + 2) == Some(&b'.') {
                    i += 3;
                    prev = PrevToken::ExprAllowed;
                } else {
                    i += 1;
                    prev = PrevToken::MemberDot;
                }
                continue;
            }
            b'?' if bytes.get(i + 1) == Some(&b'.') && !bytes.get(i + 2).is_some_and(u8::is_ascii_digit) => {
                i += 2;
                prev = PrevToken::MemberDot;
                continue;
            }
            b';' | b',' | b':' | b'?' | b'=' | b'!' | b'&' | b'|' | b'^' | b'~' | b'*' | b'%' | b'<'
            | b'>' => {
                i += 1;
                prev = PrevToken::ExprAllowed;
                continue;
            }
            b'+' | b'-' => {
                if bytes.get(i + 1) == Some(&b) {
                    i += 2;
                    // Postfix ++/-- keeps ExprEnded; prefix keeps ExprAllowed.
                    if prev != PrevToken::ExprEnded {
                        prev = PrevToken::ExprAllowed;
                    }
                } else {
                    i += 1;
                    prev = PrevToken::ExprAllowed;
                }
                continue;
            }
            _ => {}
        }

        // Numeric literal
        if b.is_ascii_digit() {
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.')) {
                i += 1;
            }
            prev = PrevToken::ExprEnded;
            continue;
        }

        // Identifier or keyword
        if is_ident_start(b) {
            let start = i;
            i = scan_ident_end(bytes, start);
            let word = &trimmed[start..i];
            let at_top_level = brace_depth == 0
                && paren_stack.is_empty()
                && bracket_depth == 0
                && template_stack.is_empty()
                && prev != PrevToken::MemberDot;

            if at_top_level && word == "export" {
                return Err(ERR_TOP_LEVEL_EXPORT.into());
            }

            if at_top_level && word == "import" {
                let next = skip_ws_and_comments(bytes, i);
                let is_dynamic_or_meta = matches!(bytes.get(next), Some(b'(' | b'.'));
                if !is_dynamic_or_meta {
                    let end = scan_static_import_end(trimmed, bytes, next)?;
                    body.push_str(&trimmed[copy_from..start]);
                    imports.push(trimmed[start..end].trim().to_owned());
                    copy_from = end;
                    i = end;
                    prev = PrevToken::ExprAllowed;
                    continue;
                }
            }

            prev = if prev == PrevToken::MemberDot {
                PrevToken::ExprEnded
            } else {
                match word {
                    "if" | "while" | "for" | "with" => PrevToken::ControlHead,
                    "return" | "throw" | "case" | "delete" | "void" | "typeof" | "yield" | "await" | "in"
                    | "instanceof" | "of" | "new" | "else" | "do" => PrevToken::ExprAllowed,
                    _ => PrevToken::ExprEnded,
                }
            };
            continue;
        }

        // Any other single byte
        i += 1;
        prev = PrevToken::ExprAllowed;
    }

    body.push_str(&trimmed[copy_from..]);
    let imports_block = if imports.is_empty() {
        String::new()
    } else {
        format!("{}\n\n", imports.join("\n"))
    };
    let body_trimmed = body.trim();
    if body_trimmed.is_empty() {
        Ok(format!("{imports_block}export function run($wire, $js) {{\n}}"))
    } else {
        Ok(format!(
            "{imports_block}export function run($wire, $js) {{\n    {body_trimmed}\n}}"
        ))
    }
}

fn normalize_line_endings(source: &str) -> String {
    if !source.contains('\r') {
        return source.to_owned();
    }
    let mut out = String::with_capacity(source.len());
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            out.push('\n');
            if bytes.get(i + 1) == Some(&b'\n') {
                i += 2;
            } else {
                i += 1;
            }
        } else {
            let ch = source[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || matches!(b, b'_' | b'$') || b >= 0x80
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$') || b >= 0x80
}

fn scan_ident_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && is_ident_continue(bytes[i]) {
        i += 1;
    }
    i
}

fn skip_line_comment(bytes: &[u8], mut i: usize) -> usize {
    i += 2;
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

fn skip_block_comment(bytes: &[u8], mut i: usize) -> usize {
    i += 2;
    while i + 1 < bytes.len() {
        if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            return i + 2;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_quoted(bytes: &[u8], mut i: usize, quote: u8) -> usize {
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

/// Scans template literal characters starting immediately after `` ` `` or `}`.
/// Returns `(next_index, entered_expr)` where `entered_expr` is `true` iff `${`
/// was entered (in which case the pre-`{` brace depth is pushed onto `template_stack`
/// and `brace_depth` is incremented).
fn scan_template_chunk(
    bytes: &[u8],
    mut i: usize,
    current_brace_depth: usize,
    template_stack: &mut Vec<usize>,
    brace_depth: &mut usize,
) -> (usize, bool) {
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'`' {
            return (i + 1, false);
        }
        if bytes[i] == b'$' && bytes.get(i + 1) == Some(&b'{') {
            template_stack.push(current_brace_depth);
            *brace_depth = current_brace_depth + 1;
            return (i + 2, true);
        }
        i += 1;
    }
    (bytes.len(), false)
}

fn skip_regex(bytes: &[u8], mut i: usize) -> usize {
    i += 1; // opening `/`
    let mut in_class = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i = (i + 2).min(bytes.len());
                continue;
            }
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                return i;
            }
            b'\n' => return i,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

fn skip_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i = skip_line_comment(bytes, i);
        } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment(bytes, i);
        } else {
            break;
        }
    }
    i
}

/// Scans a static ES `import` declaration starting at the first token after `import`,
/// returning the byte offset immediately after the declaration (including any
/// `with { ... }` / `assert { ... }` import attributes and optional trailing `;`).
fn scan_static_import_end(source: &str, bytes: &[u8], mut i: usize) -> Result<usize, String> {
    if i >= bytes.len() {
        return Err(ERR_INVALID_IMPORT.into());
    }
    // Side-effect import: `import './mod.js';`
    if matches!(bytes[i], b'\'' | b'"') {
        i = consume_closed_string(bytes, i)?;
    } else {
        // Clause import: scan to `from` outside `{ ... }`, then string specifier.
        let mut import_braces = 0usize;
        let mut found_from = false;
        while i < bytes.len() {
            i = skip_ws_and_comments(bytes, i);
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'{' => {
                    import_braces += 1;
                    i += 1;
                }
                b'}' => {
                    if import_braces == 0 {
                        return Err(ERR_INVALID_IMPORT.into());
                    }
                    import_braces -= 1;
                    i += 1;
                }
                b'\'' | b'"' => {
                    i = consume_closed_string(bytes, i)?;
                }
                b';' => return Err(ERR_INVALID_IMPORT.into()),
                b if is_ident_start(b) => {
                    let start = i;
                    i = scan_ident_end(bytes, start);
                    if import_braces == 0 && &source[start..i] == "from" {
                        let spec = skip_ws_and_comments(bytes, i);
                        if matches!(bytes.get(spec), Some(b'\'' | b'"')) {
                            i = spec;
                            found_from = true;
                            break;
                        }
                    }
                }
                b'*' | b',' => i += 1,
                _ => return Err(ERR_INVALID_IMPORT.into()),
            }
        }
        if !found_from {
            return Err(ERR_INVALID_IMPORT.into());
        }
        i = skip_ws_and_comments(bytes, i);
        if !matches!(bytes.get(i), Some(b'\'' | b'"')) {
            return Err(ERR_INVALID_IMPORT.into());
        }
        i = consume_closed_string(bytes, i)?;
    }

    // Optional ES import attributes: `with { ... }` or legacy `assert { ... }`
    let after_spec = skip_ws_and_comments(bytes, i);
    if after_spec < bytes.len() && is_ident_start(bytes[after_spec]) {
        let word_end = scan_ident_end(bytes, after_spec);
        let word = &source[after_spec..word_end];
        if matches!(word, "with" | "assert") {
            let brace_pos = skip_ws_and_comments(bytes, word_end);
            if bytes.get(brace_pos) == Some(&b'{') {
                i = consume_balanced_braces(bytes, brace_pos)?;
            }
        }
    }

    // Optional trailing semicolon (only across inline ws/comments, never swallowing next statement)
    let mut trail = i;
    while trail < bytes.len() {
        if matches!(bytes[trail], b' ' | b'\t') {
            trail += 1;
        } else if bytes[trail] == b'/' && bytes.get(trail + 1) == Some(&b'*') {
            let end = skip_block_comment(bytes, trail);
            if bytes[trail..end].contains(&b'\n') {
                break;
            }
            trail = end;
        } else {
            break;
        }
    }
    if bytes.get(trail) == Some(&b';') {
        i = trail + 1;
    }
    Ok(i)
}

fn consume_closed_string(bytes: &[u8], start: usize) -> Result<usize, String> {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == quote {
            return Ok(i + 1);
        }
        if bytes[i] == b'\n' {
            return Err(ERR_INVALID_IMPORT.into());
        }
        i += 1;
    }
    Err(ERR_INVALID_IMPORT.into())
}

fn consume_balanced_braces(bytes: &[u8], start: usize) -> Result<usize, String> {
    let mut depth = 0usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return Ok(i);
                }
            }
            b'\'' | b'"' => i = consume_closed_string(bytes, i)?,
            b'/' if bytes.get(i + 1) == Some(&b'/') => i = skip_line_comment(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => i = skip_block_comment(bytes, i),
            _ => i += 1,
        }
    }
    Err(ERR_INVALID_IMPORT.into())
}
