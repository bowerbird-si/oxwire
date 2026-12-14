use std::{collections::BTreeMap, ops::Range, sync::Arc};

use oxblade::{
    check::{DiagnosticHandle, Fix, HtmlAttribute, HtmlAttributeValue, TemplateCheck, TemplateCheckContext},
    span::Span,
};
use oxwire_core::__private::{Field, Shape};

use crate::{OxwireConfig, Path, PathError, component::Registration};

pub(crate) fn for_components(config: &OxwireConfig) -> TemplateCheck {
    let mut views = BTreeMap::new();
    for entry in inventory::iter::<Registration> {
        if entry.files.is_empty() {
            let view = entry.view_name(&config.view_path);
            let name = view
                .strip_suffix(".blade.html")
                .unwrap_or(&view)
                .replace(['/', '\\'], ".");
            // A shared view has no single owner whose metadata can prove a finding.
            views
                .entry(name)
                .and_modify(|owner| *owner = None)
                .or_insert(Some(entry));
        }
    }
    let max_depth = config.payload.max_path_depth.unwrap_or(usize::MAX);
    Arc::new(move |cx| {
        if let Some(Some(owner)) = views.get(cx.view_name()) {
            check_view(cx, owner, max_depth);
        }
    })
}

fn check_view(cx: &mut TemplateCheckContext<'_, '_>, owner: &Registration, max_depth: usize) {
    let source = cx.source();
    let text_ranges = text_only_ranges(source);
    let attrs = cx.html_attributes();
    let mut input_groups: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
    for (index, attr) in attrs.iter().enumerate() {
        if attr.element.eq_ignore_ascii_case("input")
            && !in_ranges(&text_ranges, attr.element_span.start as usize)
        {
            input_groups
                .entry((attr.element_span.start, attr.element_span.end))
                .or_default()
                .push(index);
        }
    }

    for attr in attrs {
        if in_ranges(&text_ranges, attr.element_span.start as usize) {
            continue;
        }
        let Some(directive) = attr.name.strip_prefix("wire:") else {
            continue;
        };
        let directive = directive.split('.').next().unwrap_or_default();
        let model = directive == "model";
        if non_action_directive(directive) {
            continue;
        }
        let (raw, span) = match attr.value {
            Some(HtmlAttributeValue::Literal { raw, span }) => (raw, span),
            Some(HtmlAttributeValue::Dynamic { span }) => {
                unchecked(cx, span, "Blade determines this value at render time");
                continue;
            }
            _ => continue,
        };
        let value = raw.trim();
        let span = subspan(span, raw.len() - raw.trim_start().len(), value.len());
        if model {
            let group = input_groups
                .get(&(attr.element_span.start, attr.element_span.end))
                .map(Vec::as_slice);
            check_model(cx, owner, attr, group, value, span, max_depth);
        } else if !value.is_empty() {
            if !action_directive(directive) {
                unchecked(cx, span, "This directive can be registered by the application");
            } else if component_tag(attr.element) {
                unchecked(cx, span, "The component tag can change the action's receiver");
            } else {
                check_action(cx, owner, value, span);
            }
        }
    }
}

// Island targeting in Livewire v4.4.11 adds metadata to an action on the
// current component. The island name is never the action name.
fn non_action_directive(name: &str) -> bool {
    name.is_empty()
        || matches!(
            name.split(':').next().unwrap_or_default(),
            "bind"
                | "cloak"
                | "confirm"
                | "current"
                | "data"
                | "dirty"
                | "effects"
                | "id"
                | "ignore"
                | "island"
                | "key"
                | "loading"
                | "navigate"
                | "offline"
                | "ref"
                | "replace"
                | "show"
                | "snapshot"
                | "stream"
                | "target"
                | "text"
                | "transition"
        )
        || matches!(name, "sort:item" | "sort:group" | "sort:group-id")
}

// Livewire's wildcard handler also handles custom DOM events, but only
// when no application directive claims the name.
fn action_directive(name: &str) -> bool {
    matches!(
        name,
        "init"
            | "poll"
            | "intersect"
            | "sort"
            | "click"
            | "dblclick"
            | "submit"
            | "change"
            | "input"
            | "blur"
            | "focus"
            | "focusin"
            | "focusout"
            | "keydown"
            | "keypress"
            | "keyup"
            | "mousedown"
            | "mouseenter"
            | "mouseleave"
            | "mousemove"
            | "mouseout"
            | "mouseover"
            | "mouseup"
            | "pointerdown"
            | "pointerenter"
            | "pointerleave"
            | "pointermove"
            | "pointerout"
            | "pointerover"
            | "pointerup"
            | "pointercancel"
            | "touchstart"
            | "touchmove"
            | "touchend"
            | "touchcancel"
            | "contextmenu"
            | "drag"
            | "dragend"
            | "dragenter"
            | "dragleave"
            | "dragover"
            | "dragstart"
            | "drop"
            | "reset"
            | "scroll"
            | "wheel"
    )
}

fn component_tag(element: &str) -> bool {
    element.contains(':') || element.starts_with("x-")
}

fn check_action(cx: &mut TemplateCheckContext<'_, '_>, owner: &Registration, value: &str, span: Span) {
    let Some(action) = action_name(value) else {
        unchecked(
            cx,
            span,
            "Only a single action name or call can be checked statically",
        );
        return;
    };
    // Livewire v4.4.11's $wire helpers and their registered aliases.
    if matches!(
        action,
        "$refresh"
            | "$commit"
            | "$set"
            | "$toggle"
            | "$dispatch"
            | "$dispatchSelf"
            | "$dispatchTo"
            | "$dispatchEl"
            | "$dispatchRef"
            | "commit"
            | "set"
            | "dispatch"
            | "dispatchSelf"
            | "dispatchTo"
            | "dispatchEl"
            | "dispatchRef"
    ) {
        return;
    }
    let methods = (owner.methods)();
    if methods.iter().any(|method| method.name == action) {
        return;
    }
    if action.starts_with('$')
        || matches!(action, "true" | "false" | "null" | "undefined" | "this" | "JSON")
        || matches!(
            action,
            "on" | "el"
                | "id"
                | "js"
                | "get"
                | "refs"
                | "call"
                | "hook"
                | "watch"
                | "dirty"
                | "effect"
                | "errors"
                | "island"
                | "upload"
                | "entangle"
                | "intercept"
                | "interceptAction"
                | "interceptMessage"
                | "interceptRequest"
                | "removeUpload"
                | "cancelUpload"
                | "uploadMultiple"
                | "__instance"
                | "toJSON"
                | "then"
        )
        // These protocol calls are handled before ordinary public action
        // lookup. Listener, lazy and upload metadata are evaluated at runtime.
        || matches!(
            action,
            "__dispatch" | "__lazyLoad" | "__lazyLoadIsland"
                | "_startUpload" | "_finishUpload" | "_uploadErrored" | "_removeUpload"
        )
        || (owner.client_js)().contains(&action)
        || matches!(
            action,
            "nextPage" | "previousPage" | "resetPage" | "gotoPage" | "setPage"
        )
    {
        unchecked(
            cx,
            span,
            "This action can be resolved by the Livewire client or a runtime feature",
        );
        return;
    }

    let span = subspan(span, 0, action.len());
    let diagnostic = cx
        .error(
            "oxwire-unknown-action",
            span,
            format!("Unknown Oxwire action `{action}` on `{}`", owner.name),
        )
        .note("Declare a public action in the component's #[oxwire::actions] impl");
    suggest(
        diagnostic,
        span,
        near_match(action, methods.iter().map(|method| method.name)).map(str::to_owned),
    );
}

fn action_name(value: &str) -> Option<&str> {
    let mut chars = value.char_indices();
    let (_, first) = chars.next()?;
    if !(first.is_alphabetic() || matches!(first, '$' | '_')) {
        return None;
    }
    let end = chars
        .find(|&(_, ch)| !(ch.is_alphanumeric() || matches!(ch, '_' | '$')))
        .map_or(value.len(), |(offset, _)| offset);
    let args = value[end..].trim_start();
    if args.is_empty() {
        return Some(&value[..end]);
    }
    if !args.starts_with('(') {
        return None;
    }

    // Only identify the callee. Leave argument syntax and evaluation to the client.
    let mut depth = 0;
    let mut quote = None;
    let mut escaped = false;
    for (offset, ch) in args.char_indices() {
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == delimiter {
                quote = None;
            }
        } else {
            match ch {
                '\'' | '"' => quote = Some(ch),
                // Template strings, entities, regexes and comments can change where
                // the call ends. Leave those expressions to the client.
                '`' | '&' | '/' => return None,
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return args[offset + 1..].trim().is_empty().then_some(&value[..end]);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn check_model(
    cx: &mut TemplateCheckContext<'_, '_>,
    owner: &Registration,
    attr: &HtmlAttribute<'_>,
    input_group: Option<&[usize]>,
    value: &str,
    span: Span,
    max_depth: usize,
) {
    if value.starts_with('$') || value.contains('&') {
        unchecked(
            cx,
            span,
            "This path can depend on another component or HTML decoding",
        );
        return;
    }
    let shape = Shape::invoke(owner.shape);
    let path = Path::parse_with_limit(value, max_depth);
    let input = input_group
        .map(|indices| inspect_input(cx.source(), cx.html_attributes(), indices, attr.element_span));
    if let Ok(path) = &path {
        if path
            .segments()
            .first()
            .is_some_and(|root| (owner.computed)().iter().any(|spec| spec.name == *root))
        {
            cx.error(
                "oxwire-protected-model",
                span,
                format!("Cannot bind Oxwire model path `{value}` on `{}` because computed properties are read-only", owner.name),
            );
            return;
        }
        if path.segments().len() == 1
            && let Some(field) = owner.uploads.iter().find(|field| field.name == value)
        {
            if component_tag(attr.element) {
                unchecked(cx, span, "The component tag determines the rendered input type");
                return;
            }
            if let Some(input) = input {
                match input.kind {
                    InputType::File => {
                        if !field.list {
                            match input.multiple {
                                InputMultiple::Absent => return,
                                InputMultiple::Indeterminate(note) => {
                                    unchecked(cx, span, note);
                                    return;
                                }
                                InputMultiple::Present => {
                                    cx.error(
                                        "oxwire-invalid-model",
                                        span,
                                        format!(
                                            "Cannot bind multiple file input to single-file upload `{value}` on `{}`",
                                            owner.name
                                        ),
                                    )
                                    .note("Remove the `multiple` attribute or declare the field as Vec<TemporaryUpload>");
                                    return;
                                }
                            }
                        }
                        return;
                    }
                    InputType::Indeterminate(note) => {
                        unchecked(cx, span, note);
                        return;
                    }
                    InputType::Other => {}
                }
            }
        }
    }
    let result = path.and_then(|path| writable(shape, owner, path.segments()));
    if let Err(error) = result {
        let (code, message, note) = match error {
            PathError::Protected => (
                "oxwire-protected-model",
                "Non-writable Oxwire model path",
                "Choose an unlocked, browser-writable property for this binding",
            ),
            PathError::Unknown | PathError::Index => (
                "oxwire-unknown-model",
                "Unknown Oxwire model path",
                "Use a declared wire property or a writable field of a nested form",
            ),
            _ => (
                "oxwire-invalid-model",
                "Invalid Oxwire model path",
                "Use a dot-separated property path within the configured depth limit",
            ),
        };
        let diagnostic = cx
            .error(code, span, format!("{message} `{value}` on `{}`", owner.name))
            .note(note);
        if error == PathError::Unknown {
            suggest(diagnostic, span, model_fix(shape, owner, value, max_depth));
        }
        return;
    }
    if let Some(input) = input {
        match input.kind {
            InputType::File => {
                cx.error(
                    "oxwire-invalid-model",
                    span,
                    format!(
                        "Cannot bind file input to non-upload Oxwire model path `{value}` on `{}`",
                        owner.name
                    ),
                )
                .note(
                    "Bind file inputs to a #[upload] Option<TemporaryUpload> or Vec<TemporaryUpload> field",
                );
            }
            InputType::Indeterminate(note) => {
                unchecked(cx, span, note);
            }
            InputType::Other => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputType {
    File,
    Other,
    Indeterminate(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputMultiple {
    Present,
    Absent,
    Indeterminate(&'static str),
}

#[derive(Clone, Copy)]
struct InputAttributes {
    kind: InputType,
    multiple: InputMultiple,
}

fn inspect_input(
    source: &str,
    attrs: &[HtmlAttribute<'_>],
    indices: &[usize],
    element_span: Span,
) -> InputAttributes {
    let mut end = element_span.end as usize;
    let mut blade_gap = false;
    let mut input_type = None;
    let mut duplicate_type = false;
    let mut has_multiple = false;
    let mut dynamic_type_attr = false;
    let mut dynamic_multiple_attr = false;

    for &index in indices {
        let Some(attr) = attrs.get(index) else {
            return indeterminate_input("Blade can change the rendered input attributes");
        };
        let start = attr.span.start as usize;
        let attr_end = attr.span.end as usize;
        // Oxblade lists statically named attributes and skips tag directives and spreads.
        // Look between the reported spans for syntax that can change the rendered attributes.
        let Some(gap) = source.get(end..start) else {
            return indeterminate_input("Blade can change the rendered input attributes");
        };
        if !skip_attribute_spacing(gap).is_empty() {
            blade_gap = true;
        }
        end = attr_end;
        if attr.name.eq_ignore_ascii_case("type") {
            if input_type.replace(attr).is_some() {
                duplicate_type = true;
            }
        } else if attr.name.eq_ignore_ascii_case("multiple") {
            has_multiple = true;
        } else if is_alpine_spread(attr.name) {
            dynamic_type_attr = true;
            dynamic_multiple_attr = true;
        } else if is_alpine_bound_attr(attr.name, "type") {
            dynamic_type_attr = true;
        } else if is_alpine_bound_attr(attr.name, "multiple") {
            dynamic_multiple_attr = true;
        }
    }

    let Some(tail) = source.get(end..).map(skip_attribute_spacing) else {
        return indeterminate_input("Blade can change the rendered input attributes");
    };
    if !tail.starts_with('>') && !tail.starts_with("/>") {
        blade_gap = true;
    }

    let kind = if blade_gap {
        InputType::Indeterminate("Blade can change the rendered input attributes")
    } else if duplicate_type {
        InputType::Indeterminate("The input has more than one type attribute")
    } else if dynamic_type_attr {
        InputType::Indeterminate("Alpine can change the effective input type")
    } else {
        match input_type.and_then(|attr| attr.value.map(|value| (attr, value))) {
            Some((attr, HtmlAttributeValue::Literal { raw, span })) => {
                // In HTML5 an unquoted attribute value does not end at `/`, so `type=file/>`
                // parses as `type="file/"` rather than `type="file"`.
                if span.end == attr.span.end && source.as_bytes().get(span.end as usize) == Some(&b'/') {
                    InputType::Other
                } else if raw.contains('&') {
                    InputType::Indeterminate("HTML decoding determines the effective input type")
                } else if raw.eq_ignore_ascii_case("file") {
                    InputType::File
                } else {
                    InputType::Other
                }
            }
            Some((_, HtmlAttributeValue::Dynamic { .. })) | Some(_) => {
                InputType::Indeterminate("Blade determines the effective input type")
            }
            None => InputType::Other,
        }
    };

    let multiple = if blade_gap {
        InputMultiple::Indeterminate("Blade can change the rendered input attributes")
    } else if dynamic_multiple_attr {
        InputMultiple::Indeterminate("Alpine can change whether the input accepts multiple files")
    } else if has_multiple {
        InputMultiple::Present
    } else {
        InputMultiple::Absent
    };

    InputAttributes { kind, multiple }
}

fn indeterminate_input(note: &'static str) -> InputAttributes {
    InputAttributes {
        kind: InputType::Indeterminate(note),
        multiple: InputMultiple::Indeterminate(note),
    }
}

fn is_alpine_spread(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or_default();
    base.eq_ignore_ascii_case("x-bind")
}

fn is_alpine_bound_attr(name: &str, target: &str) -> bool {
    let base = name.split('.').next().unwrap_or_default();
    if let Some(rest) = base.strip_prefix(':') {
        return rest.eq_ignore_ascii_case(target);
    }
    if base.len() > 7
        && base
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("x-bind:"))
    {
        return base
            .get(7..)
            .is_some_and(|rest| rest.eq_ignore_ascii_case(target));
    }
    false
}

fn skip_attribute_spacing(mut source: &str) -> &str {
    loop {
        source = source.trim_start_matches(|ch: char| ch.is_ascii_whitespace());
        let Some((_, rest)) = source
            .strip_prefix("{{--")
            .and_then(|comment| comment.split_once("--}}"))
        else {
            return source;
        };
        source = rest;
    }
}

fn in_ranges(ranges: &[Range<usize>], pos: usize) -> bool {
    let index = ranges.partition_point(|range| range.end <= pos);
    ranges.get(index).is_some_and(|range| range.start <= pos)
}

fn is_text_only_element(name: &str) -> bool {
    name.eq_ignore_ascii_case("textarea")
        || name.eq_ignore_ascii_case("title")
        || name.eq_ignore_ascii_case("script")
        || name.eq_ignore_ascii_case("style")
        || name.eq_ignore_ascii_case("xmp")
        || name.eq_ignore_ascii_case("iframe")
        || name.eq_ignore_ascii_case("noembed")
        || name.eq_ignore_ascii_case("noframes")
        || name.eq_ignore_ascii_case("noscript")
        || name.eq_ignore_ascii_case("plaintext")
}

fn text_only_ranges(source: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let bytes = source.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if let Some(next) = skip_blade_or_comment(source, i) {
            i = next;
            continue;
        }
        if bytes.get(i) == Some(&b'@')
            && let Some(next) = skip_raw_directive(bytes, i)
        {
            i = next;
            continue;
        }
        if bytes.get(i) == Some(&b'<') && bytes.get(i + 1).is_some_and(u8::is_ascii_alphabetic) {
            let elem_start = i + 1;
            let mut elem_end = elem_start + 1;
            while bytes
                .get(elem_end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
            {
                elem_end += 1;
            }
            let valid_after = bytes
                .get(elem_end)
                .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/' | b'{' | b'@' | b'<'));
            if !valid_after {
                i = elem_end;
                continue;
            }
            let Some(element) = source.get(elem_start..elem_end) else {
                break;
            };
            let after_tag = scan_open_tag_end(source, elem_end);
            i = after_tag;
            if is_text_only_element(element) {
                let body_start = i;
                if element.eq_ignore_ascii_case("plaintext") {
                    ranges.push(body_start..bytes.len());
                    break;
                }
                let (body_end, after_close) = find_raw_end_tag(source, body_start, element.as_bytes());
                if body_start < body_end {
                    ranges.push(body_start..body_end);
                }
                i = after_close;
            }
            continue;
        }
        i += 1;
    }

    ranges
}

fn skip_blade_or_comment(source: &str, pos: usize) -> Option<usize> {
    let rest = source.get(pos..)?;
    let bytes = source.as_bytes();
    if let Some(after) = rest.strip_prefix("{{--") {
        return Some(after.find("--}}").map_or(source.len(), |n| pos + 4 + n + 4));
    }
    if rest.starts_with("{{{") {
        return Some(find_echo_close(bytes, pos + 3, b"}}}"));
    }
    if rest.starts_with("{{") {
        return Some(find_echo_close(bytes, pos + 2, b"}}"));
    }
    if rest.starts_with("{!!") {
        return Some(find_echo_close(bytes, pos + 3, b"!!}"));
    }
    if rest.starts_with("<?=") {
        return Some(find_echo_close(bytes, pos + 3, b"?>"));
    }
    if rest.len() >= 5
        && rest
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<?php"))
        && rest
            .as_bytes()
            .get(5)
            .is_none_or(|b| b.is_ascii_whitespace() || *b == b'?')
    {
        return Some(find_echo_close(bytes, pos + 5, b"?>"));
    }
    if let Some(after) = rest.strip_prefix("<!--") {
        return Some(after.find("-->").map_or(source.len(), |n| pos + 4 + n + 3));
    }
    None
}

fn find_echo_close(bytes: &[u8], mut i: usize, closer: &[u8]) -> usize {
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    while let Some(&b) = bytes.get(i) {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            i += 1;
        } else if bytes.get(i..i + closer.len()) == Some(closer) {
            return i + closer.len();
        } else {
            if matches!(b, b'\'' | b'"') {
                quote = Some(b);
            }
            i += 1;
        }
    }
    bytes.len()
}

fn skip_raw_directive(bytes: &[u8], pos: usize) -> Option<usize> {
    if let Some(after) = match_directive_keyword(bytes, pos, b"@verbatim") {
        return Some(find_directive_closer(bytes, after, b"@endverbatim"));
    }
    if let Some(after) = match_directive_keyword(bytes, pos, b"@php") {
        let mut look = after;
        while bytes.get(look).is_some_and(|b| matches!(b, b' ' | b'\t')) {
            look += 1;
        }
        return if bytes.get(look) == Some(&b'(') {
            Some(skip_balanced_parens(bytes, look))
        } else {
            Some(find_directive_closer(bytes, after, b"@endphp"))
        };
    }
    if let Some(after) = match_directive_keyword(bytes, pos, b"@code") {
        let mut look = after;
        while bytes.get(look).is_some_and(|b| matches!(b, b' ' | b'\t')) {
            look += 1;
        }
        return if bytes.get(look) == Some(&b'(') {
            Some(skip_balanced_parens(bytes, look))
        } else {
            Some(find_directive_closer(bytes, after, b"@endcode"))
        };
    }
    None
}

fn match_directive_keyword(bytes: &[u8], pos: usize, keyword: &[u8]) -> Option<usize> {
    if pos > 0 && bytes.get(pos - 1) == Some(&b'@') {
        return None;
    }
    let end = pos.checked_add(keyword.len())?;
    let slice = bytes.get(pos..end)?;
    if !slice.eq_ignore_ascii_case(keyword) {
        return None;
    }
    if bytes
        .get(end)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
    {
        return None;
    }
    Some(end)
}

fn find_directive_closer(bytes: &[u8], mut i: usize, closer: &[u8]) -> usize {
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'@')
            && let Some(end) = match_directive_keyword(bytes, i, closer)
        {
            return end;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_balanced_parens(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    while let Some(&b) = bytes.get(i) {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = Some(b),
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    bytes.len()
}

fn scan_open_tag_end(source: &str, mut i: usize) -> usize {
    let bytes = source.as_bytes();
    while i < bytes.len() {
        if let Some(next) = skip_blade_or_comment(source, i) {
            i = next;
            continue;
        }
        match bytes.get(i) {
            Some(b'>') => return i + 1,
            Some(&quote @ (b'"' | b'\'')) => {
                i += 1;
                while i < bytes.len() {
                    if let Some(next) = skip_blade_or_comment(source, i) {
                        i = next;
                        continue;
                    }
                    if bytes.get(i) == Some(&quote) {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            Some(b'@') => {
                // Skip Blade tag directives such as `@if($a > 0)` without letting `>` close the tag.
                if let Some(next) = skip_tag_directive_parens(bytes, i) {
                    i = next;
                } else {
                    i += 1;
                }
            }
            Some(_) => i += 1,
            None => break,
        }
    }
    bytes.len()
}

fn skip_tag_directive_parens(bytes: &[u8], pos: usize) -> Option<usize> {
    if bytes.get(pos) != Some(&b'@') || bytes.get(pos + 1) == Some(&b'@') {
        return None;
    }
    if !bytes
        .get(pos + 1)
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        return None;
    }
    let mut end = pos + 2;
    while bytes
        .get(end)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
    {
        end += 1;
    }
    if bytes.get(end..end + 2) == Some(b"::")
        && bytes
            .get(end + 2)
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        end += 3;
        while bytes
            .get(end)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            end += 1;
        }
    }
    while bytes.get(end).is_some_and(u8::is_ascii_whitespace) {
        end += 1;
    }
    (bytes.get(end) == Some(&b'(')).then(|| skip_balanced_parens(bytes, end))
}

fn find_raw_end_tag(source: &str, mut i: usize, tag: &[u8]) -> (usize, usize) {
    let bytes = source.as_bytes();
    while i < bytes.len() {
        if let Some(rest) = source.get(i..) {
            if let Some(after) = rest.strip_prefix("{{--") {
                i = after.find("--}}").map_or(bytes.len(), |n| i + 4 + n + 4);
                continue;
            }
            if rest.starts_with("{{{") {
                i = find_echo_close(bytes, i + 3, b"}}}");
                continue;
            }
            if rest.starts_with("{{") {
                i = find_echo_close(bytes, i + 2, b"}}");
                continue;
            }
        }
        if bytes.get(i) == Some(&b'<')
            && bytes.get(i + 1) == Some(&b'/')
            && bytes
                .get(i + 2..i + 2 + tag.len())
                .is_some_and(|name| name.eq_ignore_ascii_case(tag))
            && bytes
                .get(i + 2 + tag.len())
                .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
        {
            let body_end = i;
            let mut close = i + 2 + tag.len();
            while bytes.get(close).is_some_and(|b| *b != b'>') {
                close += 1;
            }
            let after_close = if bytes.get(close) == Some(&b'>') {
                close + 1
            } else {
                bytes.len()
            };
            return (body_end, after_close);
        }
        i += 1;
    }
    (bytes.len(), bytes.len())
}

fn writable(shape: Shape, owner: &Registration, segments: &[&str]) -> Result<(), PathError> {
    if segments.first().is_some_and(|root| owner.reactive.contains(root)) {
        return Err(PathError::Protected);
    }
    shape.check_path(segments)
}

fn model_fix(shape: Shape, owner: &Registration, value: &str, max_depth: usize) -> Option<String> {
    let path = Path::parse_with_limit(value, max_depth).ok()?;
    for (index, segment) in path.segments().iter().enumerate() {
        let parent = shape.shape_at(&path.segments()[..index])?;
        let Some(fields) = struct_fields(parent) else {
            continue;
        };
        if fields.iter().any(|field| field.name == *segment) {
            continue;
        }
        let mut candidate = path.segments().to_vec();
        let names = fields.iter().filter_map(|field| {
            candidate[index] = field.name;
            writable(shape, owner, &candidate).is_ok().then_some(field.name)
        });
        candidate[index] = near_match(segment, names)?;
        return Some(candidate.join("."));
    }
    None
}

fn struct_fields(mut shape: Shape) -> Option<&'static [Field]> {
    loop {
        match shape {
            Shape::Struct { fields, .. } => return Some(fields),
            Shape::Option(inner) | Shape::Tagged { inner, .. } => shape = Shape::invoke(inner),
            _ => return None,
        }
    }
}

fn near_match<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    if name.chars().count() < 3 {
        return None;
    }
    let mut matches = candidates.filter(|candidate| one_edit(name, candidate));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn one_edit(a: &str, b: &str) -> bool {
    let mut a = a.chars();
    let mut b = b.chars();
    loop {
        match (a.next(), b.next()) {
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) => {
                return a.clone().eq(b.clone())
                    || a.clone().eq(std::iter::once(y).chain(b.clone()))
                    || b.clone().eq(std::iter::once(x).chain(a.clone()))
                    || (a.next() == Some(y) && b.next() == Some(x) && a.eq(b));
            }
            (Some(_), None) => return a.next().is_none(),
            (None, Some(_)) => return b.next().is_none(),
            (None, None) => return false,
        }
    }
}

fn suggest(diagnostic: DiagnosticHandle<'_>, span: Span, replacement: Option<String>) {
    if let Some(replacement) = replacement {
        diagnostic.fix(Fix { span, replacement });
    }
}

fn unchecked(cx: &mut TemplateCheckContext<'_, '_>, span: Span, note: &str) {
    cx.unchecked(
        "oxwire-dynamic-binding",
        span,
        "Cannot check this Oxwire binding statically",
    )
    .note(note);
}

fn subspan(span: Span, offset: usize, len: usize) -> Span {
    let offset = u32::try_from(offset).unwrap_or(u32::MAX);
    let len = u32::try_from(len).unwrap_or(u32::MAX);
    let start = span.start.saturating_add(offset).min(span.end);
    let end = start.saturating_add(len).min(span.end);
    Span::new(span.file, start, end)
}
