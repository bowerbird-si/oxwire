use std::path::{Component, Path};

use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::{LitStr, Result};

#[derive(Default)]
pub(super) struct Assets([Option<String>; 3]);

impl Assets {
    fn insert(&mut self, kind: usize, source: &str, span: Span) -> Result<()> {
        let source = source.trim();
        if source.is_empty() {
            return Ok(());
        }
        if kind == 0 && has_top_level_export(source) {
            return Err(syn::Error::new(
                span,
                "Oxwire component scripts run inside `export function run($wire, $js)`; remove top-level `export` or import helpers from a separate module",
            ));
        }
        if self.0[kind].replace(source.to_owned()).is_some() {
            return Err(syn::Error::new(span, "duplicate Oxwire component asset"));
        }
        Ok(())
    }

    pub(super) fn tokens(&self) -> TokenStream {
        // Livewire 4.4.11, SingleFileParser::generateScriptContents (MIT).
        // Static one-line imports are module-level. The client calls run()
        // with this bound to its $wire proxy.
        let mut sources = self.0.clone();
        if let Some(source) = &mut sources[0] {
            *source = wrap_component_script(source);
        }
        let values = sources.each_ref().map(|value| match value {
            Some(value) => quote!(::core::option::Option::Some(#value)),
            None => quote!(::core::option::Option::None),
        });
        quote!([#(#values),*])
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsMode {
    Code,
    SingleQuote,
    DoubleQuote,
    Template,
    BlockComment,
}

fn scan_js_line_state(line: &str, mode: &mut JsMode, brace_depth: &mut usize) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match *mode {
            JsMode::Code => match bytes[i] {
                b'/' if bytes.get(i + 1) == Some(&b'/') => break,
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    *mode = JsMode::BlockComment;
                    i += 2;
                    continue;
                }
                b'\'' => *mode = JsMode::SingleQuote,
                b'"' => *mode = JsMode::DoubleQuote,
                b'`' => *mode = JsMode::Template,
                b'{' => *brace_depth += 1,
                b'}' => *brace_depth = brace_depth.saturating_sub(1),
                _ => {}
            },
            JsMode::SingleQuote => {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'\'' {
                    *mode = JsMode::Code;
                }
            }
            JsMode::DoubleQuote => {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    *mode = JsMode::Code;
                }
            }
            JsMode::Template => {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'`' {
                    *mode = JsMode::Code;
                }
            }
            JsMode::BlockComment => {
                if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    *mode = JsMode::Code;
                    i += 2;
                    continue;
                }
            }
        }
        i += 1;
    }
}

fn has_top_level_export(source: &str) -> bool {
    let mut mode = JsMode::Code;
    let mut brace_depth = 0usize;
    for line in source.lines() {
        if mode == JsMode::Code && brace_depth == 0 {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("export")
                && rest.starts_with(|c: char| c.is_ascii_whitespace() || matches!(c, '{' | '*'))
            {
                return true;
            }
        }
        scan_js_line_state(line, &mut mode, &mut brace_depth);
    }
    false
}

fn wrap_component_script(source: &str) -> String {
    let mut imports = String::new();
    let mut body = String::new();
    let mut mode = JsMode::Code;
    let mut brace_depth = 0usize;
    for line in source.lines() {
        let single_import = mode == JsMode::Code
            && brace_depth == 0
            && line.trim_start().strip_prefix("import ").is_some_and(|rest| {
                let rest = rest.trim_start();
                !rest.starts_with(['(', '.']) && rest.contains(['\'', '"'])
            });
        let place = if single_import { &mut imports } else { &mut body };
        place.push_str(line);
        place.push('\n');
        scan_js_line_state(line, &mut mode, &mut brace_depth);
    }
    format!("{imports}export function run($wire, $js) {{\n{body}}}\n")
}

/// Read an explicitly declared companion file at compile time. Also emit an
/// include_str reference so incremental builds invalidate on content edits.
pub(super) fn file(path: &LitStr) -> Result<(String, TokenStream)> {
    let source = path.value();
    let relative = Path::new(&source);
    let invalid = || syn::Error::new(path.span(), "component file must be inside the crate");
    if relative
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(invalid());
    }
    let base = std::env::var_os("CARGO_MANIFEST_DIR").ok_or_else(invalid)?;
    let base = Path::new(&base)
        .canonicalize()
        .map_err(|error| syn::Error::new(path.span(), error))?;
    let absolute = base.join(relative).canonicalize().map_err(|error| {
        syn::Error::new(
            path.span(),
            format!("cannot read component file {source}: {error}"),
        )
    })?;
    if !absolute.starts_with(&base) {
        return Err(invalid());
    }
    let contents = std::fs::read_to_string(absolute).map_err(|error| {
        syn::Error::new(
            path.span(),
            format!("cannot read component file {source}: {error}"),
        )
    })?;
    Ok((
        contents,
        quote!(
            const _: &::core::primitive::str =
                ::core::include_str!(::core::concat!(::core::env!("CARGO_MANIFEST_DIR"), "/", #path));
        ),
    ))
}

pub(super) fn separate(assets: &mut Assets, kind: usize, path: &LitStr) -> Result<TokenStream> {
    let (source, dependency) = file(path)?;
    assets.insert(kind, &source, path.span())?;
    Ok(dependency)
}

pub(super) fn extract(template: &LitStr, assets: &mut Assets) -> Result<LitStr> {
    let source = template.value();
    let mut output = String::new();
    let (mut scan, mut copy) = (0, 0);
    let mut stack: Vec<String> = Vec::new();
    while let Some(open) = source[scan..].find('<').map(|at| scan + at) {
        // Blade comments, expressions and verbatim text do not contribute
        // HTML tags to the compile-time asset manifest.
        if let Some((at, start, end)) = [
            ("{{--", "--}}"),
            ("{{", "}}"),
            ("{!!", "!!}"),
            ("@verbatim", "@endverbatim"),
        ]
        .into_iter()
        .filter_map(|(start, end)| {
            source[scan..open]
                .find(start)
                .map(|offset| (scan + offset, start, end))
        })
        .min_by_key(|(at, _, _)| *at)
        {
            let from = at + start.len();
            scan = source[from..]
                .find(end)
                .map_or(source.len(), |offset| from + offset + end.len());
            continue;
        }
        let tail = &source[open..];
        if tail.starts_with("<!--") {
            scan = tail.find("-->").map_or(source.len(), |at| open + at + 3);
            continue;
        }
        let closing = tail.starts_with("</");
        let start = 1 + usize::from(closing);
        let name_len = tail[start..]
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || b"-_:".contains(b))
            .count();
        if name_len == 0 {
            scan = open + 1;
            continue;
        }
        let name_end = start + name_len;
        let name = tail[start..name_end].to_ascii_lowercase();
        let Some(end) = tag_end(&tail[name_end..]).map(|end| open + name_end + end) else {
            break;
        };
        let attrs = source[open + name_end..end].trim();
        if closing {
            if stack.last() == Some(&name) {
                stack.pop();
            }
            scan = end + 1;
            continue;
        }
        if matches!(name.as_str(), "script" | "style" | "textarea" | "title") && !attrs.ends_with('/') {
            let raw = &source[end + 1..];
            let close = format!("</{name}");
            let Some(raw_end) = raw
                .to_ascii_lowercase()
                .match_indices(&close)
                .find_map(|(at, _)| {
                    raw[at + close.len()..]
                        .trim_start()
                        .starts_with('>')
                        .then_some(at)
                })
            else {
                if stack.is_empty() && matches!(name.as_str(), "script" | "style") {
                    return Err(syn::Error::new(
                        template.span(),
                        "unterminated Oxwire component asset",
                    ));
                }
                break;
            };
            scan = end + 1 + raw_end + raw[raw_end..].find('>').unwrap_or_default() + 1;
            if stack.is_empty() {
                let kind = match (name.as_str(), attrs) {
                    ("script", "" | "type=\"module\"" | "type='module'") => Some(0),
                    ("style", "") => Some(1),
                    ("style", "global") => Some(2),
                    _ => None,
                };
                if let Some(kind) = kind {
                    assets.insert(kind, &raw[..raw_end], template.span())?;
                    output.push_str(&source[copy..open]);
                    copy = scan;
                }
            }
            continue;
        }
        if !attrs.ends_with('/')
            && !matches!(
                name.as_str(),
                "area"
                    | "base"
                    | "br"
                    | "col"
                    | "embed"
                    | "hr"
                    | "img"
                    | "input"
                    | "link"
                    | "meta"
                    | "param"
                    | "source"
                    | "track"
                    | "wbr"
            )
        {
            stack.push(name);
        }
        scan = end + 1;
    }
    if copy == 0 {
        return Ok(template.clone());
    }
    output.push_str(&source[copy..]);
    Ok(LitStr::new(output.trim(), template.span()))
}

fn tag_end(tail: &str) -> Option<usize> {
    let mut quote = None;
    for (at, byte) in tail.bytes().enumerate() {
        match (quote, byte) {
            (None, b'\'' | b'"') => quote = Some(byte),
            (Some(current), next) if current == next => quote = None,
            (None, b'>') => return Some(at),
            _ => {}
        }
    }
    None
}

pub(super) fn valid_name(input: &str) -> bool {
    let encoded = input.replace('.', "--").replace("::", "---").replace(':', "----");
    encoded.len() <= 250
        && input.replace("::", ":").split(['.', ':']).all(|word| {
            word.split('-').all(|segment| {
                !segment.is_empty()
                    && segment
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            })
        })
}
