use std::{collections::BTreeMap, sync::Arc};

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
    for attr in cx.html_attributes() {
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
            check_model(cx, owner, attr, value, span, max_depth);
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
        if path.segments().len() == 1 && owner.uploads.iter().any(|field| field.name == value) {
            if component_tag(attr.element) {
                unchecked(cx, span, "The component tag determines the rendered input type");
                return;
            }
            if attr.element.eq_ignore_ascii_case("input") {
                match is_file_input(cx, attr) {
                    Ok(true) => return,
                    Ok(false) => {}
                    Err(note) => {
                        unchecked(cx, span, note);
                        return;
                    }
                }
            }
        }
    }
    let result = path.and_then(|path| writable(shape, owner, path.segments()));
    let Err(error) = result else { return };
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
}

fn is_file_input(
    cx: &TemplateCheckContext<'_, '_>,
    binding: &HtmlAttribute<'_>,
) -> Result<bool, &'static str> {
    let source = cx.source();
    let mut end = binding.element_span.end as usize;
    let mut input_type = None;
    for attr in cx
        .html_attributes()
        .iter()
        .filter(|attr| attr.element_span == binding.element_span)
    {
        // Oxblade lists statically named attributes and skips tag directives and spreads.
        // Look between the reported spans for syntax that can change the rendered attributes.
        if !skip_attribute_spacing(&source[end..attr.span.start as usize]).is_empty() {
            return Err("Blade can change the rendered input attributes");
        }
        end = attr.span.end as usize;
        if attr.name.eq_ignore_ascii_case("type") && input_type.replace(attr).is_some() {
            return Err("The input has more than one type attribute");
        }
    }

    let tail = skip_attribute_spacing(&source[end..]);
    if !tail.starts_with('>') && !tail.starts_with("/>") {
        return Err("Blade can change the rendered input attributes");
    }

    match input_type.and_then(|attr| attr.value) {
        Some(HtmlAttributeValue::Literal { raw, .. }) if raw.contains('&') => {
            Err("HTML decoding determines the effective input type")
        }
        Some(HtmlAttributeValue::Literal { raw, .. }) => Ok(raw.eq_ignore_ascii_case("file")),
        Some(HtmlAttributeValue::Dynamic { .. }) => Err("Blade determines the effective input type"),
        _ => Ok(false),
    }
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
    let start = span.start + offset as u32;
    Span::new(span.file, start, start + len as u32)
}
