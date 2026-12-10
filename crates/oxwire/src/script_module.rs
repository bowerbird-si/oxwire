//! Token-aware ES module wrapper for Oxwire component scripts.
//!
//! Hoists top-level static `import` declarations above `export function run($wire, $js)`
//! and rejects top-level `export` declarations (which cannot appear inside `run`).

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrevToken {
    /// Start of a statement or block; `{` opens a block and `/` starts a regex.
    StmtStart,
    /// Expression operator/prefix position; `{` opens an object literal and `/` starts a regex.
    ExprOp,
    /// End of an expression; `/` starts division.
    ExprEnded,
    /// Immediately after `.` or `?.`; next identifier is a property name.
    MemberDot,
    /// Immediately after `if`, `while`, `with`, `catch`, `switch`; `(` opens a control header.
    ControlHead,
    /// Immediately after `for`; `(` opens a `for (...)` header where contextual `of` allows a regex.
    ForHead,
    /// Immediately after `const`, `let`, or `var`; the next identifier is a binding name, not `of`.
    VarDecl,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParenKind {
    Normal,
    Control,
    ForHeader {
        saw_semicolon: bool,
        brace_depth: usize,
        bracket_depth: usize,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BraceKind {
    /// Statement block (`{ ... }`, function/class declaration body, arrow block body).
    Block,
    /// Object literal (`{ k: v }`): `:` separates property key/value; `}` ends an expression.
    ObjectLiteral,
    /// Function or class expression body (`const f = function () {}`): statements inside, expression end on `}`.
    ExprBody,
}

const ERR_TOP_LEVEL_EXPORT: &str = "Oxwire component scripts run inside `export function run($wire, $js)`; remove top-level `export` or import helpers from a separate module";
const ERR_INVALID_IMPORT: &str =
    "Oxwire component script contains an incomplete top-level `import` declaration";

/// Validates and wraps a component script body inside `export function run($wire, $js)`.
pub(crate) fn wrap_component_script(source: &str) -> Result<String, String> {
    let normalized = normalize_line_endings(source);
    let trimmed = trim_js_whitespace(&normalized);
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    let mut brace_depth = 0usize;
    let mut brace_kinds: Vec<BraceKind> = Vec::new();
    let mut bracket_depth = 0usize;
    let mut paren_stack: Vec<ParenKind> = Vec::new();
    let mut template_stack: Vec<usize> = Vec::new();
    let mut pending_expr_bodies: Vec<(usize, usize, usize)> = Vec::new();
    let mut ternary_scopes: Vec<(usize, usize, usize)> = Vec::new();
    let mut prev = PrevToken::StmtStart;
    let mut has_body_code = false;
    let mut imports: Vec<String> = Vec::new();
    let mut body = String::with_capacity(trimmed.len());
    let mut copy_from = 0usize;

    while i < bytes.len() {
        let ch = next_char(trimmed, i);

        // JS whitespace (ASCII + Unicode whitespace + BOM + LS/PS)
        if is_js_whitespace(ch) {
            i += ch.len_utf8();
            continue;
        }

        // Line comment (`//` terminated by LF, U+2028, or U+2029)
        if ch == '/' && bytes.get(i + 1) == Some(&b'/') {
            i = skip_line_comment(trimmed, i);
            continue;
        }

        // Block comment
        if ch == '/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment(bytes, i);
            continue;
        }

        // Single or double quoted string
        if ch == '\'' || ch == '"' {
            i = skip_quoted(bytes, i, ch as u8);
            prev = PrevToken::ExprEnded;
            has_body_code = true;
            continue;
        }

        // Template literal start
        if ch == '`' {
            let (next_i, entered_expr) =
                scan_template_chunk(bytes, i + 1, brace_depth, &mut template_stack, &mut brace_depth);
            i = next_i;
            prev = if entered_expr {
                PrevToken::ExprOp
            } else {
                PrevToken::ExprEnded
            };
            has_body_code = true;
            continue;
        }

        // Regex literal vs division operator
        if ch == '/' {
            if matches!(
                prev,
                PrevToken::StmtStart | PrevToken::ExprOp | PrevToken::ControlHead | PrevToken::ForHead
            ) {
                i = skip_regex(trimmed, i);
                prev = PrevToken::ExprEnded;
            } else {
                i += 1;
                if bytes.get(i) == Some(&b'=') {
                    i += 1;
                }
                prev = PrevToken::ExprOp;
            }
            has_body_code = true;
            continue;
        }

        // Grouping & delimiters
        match ch {
            '{' => {
                let scope = (brace_depth, paren_stack.len(), bracket_depth);
                let kind = if pending_expr_bodies.last().copied() == Some(scope) {
                    pending_expr_bodies.pop();
                    BraceKind::ExprBody
                } else if prev == PrevToken::ExprOp {
                    BraceKind::ObjectLiteral
                } else {
                    BraceKind::Block
                };
                brace_kinds.push(kind);
                brace_depth += 1;
                i += 1;
                prev = match kind {
                    BraceKind::ObjectLiteral => PrevToken::ExprOp,
                    BraceKind::Block | BraceKind::ExprBody => PrevToken::StmtStart,
                };
                has_body_code = true;
                continue;
            }
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
                if template_stack.last().copied() == Some(brace_depth) {
                    template_stack.pop();
                    let (next_i, entered_expr) =
                        scan_template_chunk(bytes, i + 1, brace_depth, &mut template_stack, &mut brace_depth);
                    i = next_i;
                    prev = if entered_expr {
                        PrevToken::ExprOp
                    } else {
                        PrevToken::ExprEnded
                    };
                } else {
                    let kind = brace_kinds.pop().unwrap_or(BraceKind::Block);
                    prune_scopes(
                        &mut pending_expr_bodies,
                        &mut ternary_scopes,
                        brace_depth,
                        paren_stack.len(),
                        bracket_depth,
                    );
                    i += 1;
                    prev = match kind {
                        BraceKind::ObjectLiteral | BraceKind::ExprBody => PrevToken::ExprEnded,
                        BraceKind::Block => PrevToken::StmtStart,
                    };
                }
                has_body_code = true;
                continue;
            }
            '(' => {
                let kind = match prev {
                    PrevToken::ControlHead => ParenKind::Control,
                    PrevToken::ForHead => ParenKind::ForHeader {
                        saw_semicolon: false,
                        brace_depth,
                        bracket_depth,
                    },
                    _ => ParenKind::Normal,
                };
                paren_stack.push(kind);
                i += 1;
                prev = PrevToken::ExprOp;
                has_body_code = true;
                continue;
            }
            ')' => {
                let kind = paren_stack.pop().unwrap_or(ParenKind::Normal);
                prune_scopes(
                    &mut pending_expr_bodies,
                    &mut ternary_scopes,
                    brace_depth,
                    paren_stack.len(),
                    bracket_depth,
                );
                i += 1;
                prev = match kind {
                    ParenKind::Control | ParenKind::ForHeader { .. } => PrevToken::StmtStart,
                    ParenKind::Normal => PrevToken::ExprEnded,
                };
                has_body_code = true;
                continue;
            }
            '[' => {
                bracket_depth += 1;
                i += 1;
                prev = PrevToken::ExprOp;
                has_body_code = true;
                continue;
            }
            ']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                prune_scopes(
                    &mut pending_expr_bodies,
                    &mut ternary_scopes,
                    brace_depth,
                    paren_stack.len(),
                    bracket_depth,
                );
                i += 1;
                prev = PrevToken::ExprEnded;
                has_body_code = true;
                continue;
            }
            '.' => {
                if bytes.get(i + 1) == Some(&b'.') && bytes.get(i + 2) == Some(&b'.') {
                    i += 3;
                    prev = PrevToken::ExprOp;
                } else {
                    i += 1;
                    prev = PrevToken::MemberDot;
                }
                has_body_code = true;
                continue;
            }
            '?' if bytes.get(i + 1) == Some(&b'.') && !bytes.get(i + 2).is_some_and(u8::is_ascii_digit) => {
                i += 2;
                prev = PrevToken::MemberDot;
                has_body_code = true;
                continue;
            }
            ';' => {
                i += 1;
                let scope = (brace_depth, paren_stack.len(), bracket_depth);
                while pending_expr_bodies.last().copied() == Some(scope) {
                    pending_expr_bodies.pop();
                }
                if let Some(ParenKind::ForHeader {
                    saw_semicolon,
                    brace_depth: for_brace,
                    bracket_depth: for_bracket,
                }) = paren_stack.last_mut()
                    && brace_depth == *for_brace
                    && bracket_depth == *for_bracket
                {
                    *saw_semicolon = true;
                }
                prev = PrevToken::StmtStart;
                has_body_code = true;
                continue;
            }
            ':' => {
                i += 1;
                let scope = (brace_depth, paren_stack.len(), bracket_depth);
                if ternary_scopes.last().copied() == Some(scope) {
                    ternary_scopes.pop();
                    prev = PrevToken::ExprOp;
                } else if brace_kinds.last().copied() == Some(BraceKind::ObjectLiteral) {
                    prev = PrevToken::ExprOp;
                } else {
                    // Statement label (`ready: {}`) or `case`/`default:` begins a statement.
                    prev = PrevToken::StmtStart;
                }
                has_body_code = true;
                continue;
            }
            '?' => {
                if bytes.get(i + 1) == Some(&b'?') {
                    i += 2;
                    if bytes.get(i) == Some(&b'=') {
                        i += 1;
                    }
                } else {
                    i += 1;
                    ternary_scopes.push((brace_depth, paren_stack.len(), bracket_depth));
                }
                prev = PrevToken::ExprOp;
                has_body_code = true;
                continue;
            }
            '=' if bytes.get(i + 1) == Some(&b'>') => {
                i += 2;
                prev = PrevToken::StmtStart;
                has_body_code = true;
                continue;
            }
            ',' | '=' | '!' | '&' | '|' | '^' | '~' | '*' | '%' | '<' | '>' => {
                i += 1;
                prev = PrevToken::ExprOp;
                has_body_code = true;
                continue;
            }
            '+' | '-' => {
                if bytes.get(i + 1) == Some(&(ch as u8)) {
                    i += 2;
                    if prev != PrevToken::ExprEnded {
                        prev = PrevToken::ExprOp;
                    }
                } else {
                    i += 1;
                    prev = PrevToken::ExprOp;
                }
                has_body_code = true;
                continue;
            }
            _ => {}
        }

        // Numeric literal
        if ch.is_ascii_digit() {
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.')) {
                i += 1;
            }
            prev = PrevToken::ExprEnded;
            has_body_code = true;
            continue;
        }

        // Identifier or keyword (including `\uXXXX` / `\u{...}` identifier escapes)
        if is_ident_start_at(trimmed, i) {
            let start = i;
            i = scan_ident_end(trimmed, start);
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
                let next = skip_ws_and_comments(trimmed, i);
                let is_dynamic_or_meta = matches!(bytes.get(next), Some(b'(' | b'.'));
                if !is_dynamic_or_meta {
                    let end = scan_static_import_end(trimmed, next)?;
                    body.push_str(&trimmed[copy_from..start]);
                    if has_body_code {
                        // Preserve a statement boundary so removing a mid-file import
                        // cannot merge adjacent lines via ASI (e.g. `a()\nimport ...\n(b)()`).
                        body.push(';');
                    }
                    imports.push(trim_js_whitespace(&trimmed[start..end]).to_owned());
                    copy_from = end;
                    i = end;
                    prev = PrevToken::StmtStart;
                    continue;
                }
            }

            let is_object_key = brace_kinds.last().copied() == Some(BraceKind::ObjectLiteral)
                && bytes.get(skip_ws_and_comments(trimmed, i)) == Some(&b':');
            if !is_object_key && prev == PrevToken::ExprOp && matches!(word, "function" | "class") {
                pending_expr_bodies.push((brace_depth, paren_stack.len(), bracket_depth));
            }
            let in_for_of_clause = matches!(
                paren_stack.last().copied(),
                Some(ParenKind::ForHeader {
                    saw_semicolon: false,
                    brace_depth: for_brace,
                    bracket_depth: for_bracket,
                }) if brace_depth == for_brace && bracket_depth == for_bracket
            ) && matches!(prev, PrevToken::ExprEnded | PrevToken::StmtStart);
            prev = if prev == PrevToken::MemberDot || is_object_key {
                PrevToken::ExprEnded
            } else {
                match word {
                    "async" if followed_on_same_line_by_word(trimmed, i, "function") => prev,
                    "const" | "let" | "var" => PrevToken::VarDecl,
                    "for" => PrevToken::ForHead,
                    "if" | "while" | "with" | "catch" | "switch" => PrevToken::ControlHead,
                    "else" | "do" | "try" | "finally" => PrevToken::StmtStart,
                    "of" if in_for_of_clause => PrevToken::ExprOp,
                    "return" | "throw" | "case" | "delete" | "void" | "typeof" | "yield" | "await" | "in"
                    | "instanceof" | "new" => PrevToken::ExprOp,
                    _ => PrevToken::ExprEnded,
                }
            };
            has_body_code = true;
            continue;
        }

        // Any other single character
        i += ch.len_utf8();
        prev = PrevToken::ExprOp;
        has_body_code = true;
    }

    body.push_str(&trimmed[copy_from..]);
    let imports_block = if imports.is_empty() {
        String::new()
    } else {
        format!("{}\n\n", imports.join("\n"))
    };
    let body_trimmed = trim_js_whitespace(&body);
    if body_trimmed.is_empty() {
        Ok(format!("{imports_block}export function run($wire, $js) {{\n}}"))
    } else {
        Ok(format!(
            "{imports_block}export function run($wire, $js) {{\n    {body_trimmed}\n}}"
        ))
    }
}

fn prune_scopes(
    pending_expr_bodies: &mut Vec<(usize, usize, usize)>,
    ternary_scopes: &mut Vec<(usize, usize, usize)>,
    brace_depth: usize,
    paren_depth: usize,
    bracket_depth: usize,
) {
    let keep =
        |&(b, p, k): &(usize, usize, usize)| b <= brace_depth && p <= paren_depth && k <= bracket_depth;
    pending_expr_bodies.retain(keep);
    ternary_scopes.retain(keep);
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
            let ch = next_char(source, i);
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn next_char(source: &str, i: usize) -> char {
    source[i..].chars().next().unwrap_or('\0')
}

fn is_js_line_terminator(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn is_js_whitespace(ch: char) -> bool {
    ch.is_whitespace() || ch == '\u{FEFF}'
}

fn trim_js_whitespace(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

fn unicode_escape_len(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes.get(i) != Some(&b'\\') || bytes.get(i + 1) != Some(&b'u') {
        return None;
    }
    if bytes.get(i + 2) == Some(&b'{') {
        let mut j = i + 3;
        let digits_start = j;
        while j < bytes.len() && bytes[j].is_ascii_hexdigit() {
            j += 1;
        }
        if j > digits_start && bytes.get(j) == Some(&b'}') {
            return Some(j + 1 - i);
        }
        return None;
    }
    if i + 6 <= bytes.len() && bytes[i + 2..i + 6].iter().all(u8::is_ascii_hexdigit) {
        return Some(6);
    }
    None
}

fn is_ident_start_char(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || matches!(ch, '_' | '$')
        || (!ch.is_ascii() && !is_js_whitespace(ch) && !is_js_line_terminator(ch))
}

fn is_ident_continue_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(ch, '_' | '$')
        || (!ch.is_ascii() && !is_js_whitespace(ch) && !is_js_line_terminator(ch))
}

fn is_ident_start_at(source: &str, i: usize) -> bool {
    if unicode_escape_len(source.as_bytes(), i).is_some() {
        return true;
    }
    is_ident_start_char(next_char(source, i))
}

fn scan_ident_end(source: &str, mut i: usize) -> usize {
    let bytes = source.as_bytes();
    while i < bytes.len() {
        if let Some(len) = unicode_escape_len(bytes, i) {
            i += len;
            continue;
        }
        let ch = next_char(source, i);
        if is_ident_continue_char(ch) {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    i
}

fn skip_line_comment(source: &str, mut i: usize) -> usize {
    i += 2;
    while i < source.len() {
        let ch = next_char(source, i);
        if is_js_line_terminator(ch) {
            break;
        }
        i += ch.len_utf8();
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

fn skip_regex(source: &str, mut i: usize) -> usize {
    let bytes = source.as_bytes();
    i += 1; // opening `/`
    let mut in_class = false;
    while i < bytes.len() {
        let ch = next_char(source, i);
        match ch {
            '\\' => {
                i += 1;
                if i < bytes.len() {
                    let esc = next_char(source, i);
                    if is_js_line_terminator(esc) {
                        return i;
                    }
                    i += esc.len_utf8();
                }
                continue;
            }
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                return i;
            }
            c if is_js_line_terminator(c) => return i,
            _ => {}
        }
        i += ch.len_utf8();
    }
    bytes.len()
}

fn skip_ws_and_comments(source: &str, mut i: usize) -> usize {
    let bytes = source.as_bytes();
    while i < bytes.len() {
        let ch = next_char(source, i);
        if is_js_whitespace(ch) {
            i += ch.len_utf8();
        } else if ch == '/' && bytes.get(i + 1) == Some(&b'/') {
            i = skip_line_comment(source, i);
        } else if ch == '/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment(bytes, i);
        } else {
            break;
        }
    }
    i
}

/// Checks whether the next token on the same JS line (no line terminator between)
/// is the exact identifier `expected` (used for ECMAScript `[no LineTerminator here]`
/// after contextual `async` before `function`).
fn followed_on_same_line_by_word(source: &str, mut i: usize, expected: &str) -> bool {
    let bytes = source.as_bytes();
    while i < bytes.len() {
        let ch = next_char(source, i);
        if is_js_line_terminator(ch) {
            return false;
        }
        if is_js_whitespace(ch) {
            i += ch.len_utf8();
        } else if ch == '/' && bytes.get(i + 1) == Some(&b'*') {
            let end = skip_block_comment(bytes, i);
            if source[i..end].chars().any(is_js_line_terminator) {
                return false;
            }
            i = end;
        } else {
            break;
        }
    }
    if i >= bytes.len() || !is_ident_start_at(source, i) {
        return false;
    }
    let end = scan_ident_end(source, i);
    &source[i..end] == expected
}

/// Scans a static ES `import` declaration starting at the first token after `import`,
/// returning the byte offset immediately after the declaration (including any
/// `with { ... }` / `assert { ... }` import attributes and optional trailing `;`).
fn scan_static_import_end(source: &str, mut i: usize) -> Result<usize, String> {
    let bytes = source.as_bytes();
    if i >= bytes.len() {
        return Err(ERR_INVALID_IMPORT.into());
    }
    // Side-effect import: `import './mod.js';`
    if matches!(bytes[i], b'\'' | b'"') {
        i = consume_closed_string(source, i)?;
    } else {
        // Clause import: scan to `from` outside `{ ... }`, then string specifier.
        let mut import_braces = 0usize;
        let mut found_from = false;
        while i < bytes.len() {
            i = skip_ws_and_comments(source, i);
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
                    i = consume_closed_string(source, i)?;
                }
                b';' => return Err(ERR_INVALID_IMPORT.into()),
                _ if is_ident_start_at(source, i) => {
                    let start = i;
                    i = scan_ident_end(source, start);
                    if import_braces == 0 && &source[start..i] == "from" {
                        let spec = skip_ws_and_comments(source, i);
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
        i = skip_ws_and_comments(source, i);
        if !matches!(bytes.get(i), Some(b'\'' | b'"')) {
            return Err(ERR_INVALID_IMPORT.into());
        }
        i = consume_closed_string(source, i)?;
    }

    // Optional ES import attributes: `with { ... }` or legacy `assert { ... }`
    let after_spec = skip_ws_and_comments(source, i);
    if after_spec < bytes.len() && is_ident_start_at(source, after_spec) {
        let word_end = scan_ident_end(source, after_spec);
        let word = &source[after_spec..word_end];
        if matches!(word, "with" | "assert") {
            let brace_pos = skip_ws_and_comments(source, word_end);
            if bytes.get(brace_pos) == Some(&b'{') {
                i = consume_balanced_braces(source, brace_pos)?;
            }
        }
    }

    // Optional trailing semicolon (only across inline ws/comments, never swallowing next statement)
    let mut trail = i;
    while trail < bytes.len() {
        let ch = next_char(source, trail);
        if is_js_whitespace(ch) && !is_js_line_terminator(ch) {
            trail += ch.len_utf8();
        } else if ch == '/' && bytes.get(trail + 1) == Some(&b'*') {
            let end = skip_block_comment(bytes, trail);
            if source[trail..end].chars().any(is_js_line_terminator) {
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

fn consume_closed_string(source: &str, start: usize) -> Result<usize, String> {
    let bytes = source.as_bytes();
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i < bytes.len() {
                i += next_char(source, i).len_utf8();
            }
            continue;
        }
        if bytes[i] == quote {
            return Ok(i + 1);
        }
        if bytes[i] == b'\n' {
            return Err(ERR_INVALID_IMPORT.into());
        }
        i += next_char(source, i).len_utf8();
    }
    Err(ERR_INVALID_IMPORT.into())
}

fn consume_balanced_braces(source: &str, start: usize) -> Result<usize, String> {
    let bytes = source.as_bytes();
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
            b'\'' | b'"' => i = consume_closed_string(source, i)?,
            b'/' if bytes.get(i + 1) == Some(&b'/') => i = skip_line_comment(source, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => i = skip_block_comment(bytes, i),
            _ => i += next_char(source, i).len_utf8(),
        }
    }
    Err(ERR_INVALID_IMPORT.into())
}
