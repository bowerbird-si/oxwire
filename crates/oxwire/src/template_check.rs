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
        if !model && !action_directive(directive) {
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
            if attr.element.contains(':') || attr.element.starts_with("x-") {
                unchecked(cx, span, "The component tag can change the action's receiver");
            } else {
                check_action(cx, owner, value, span);
            }
        }
    }
}

// Livewire v4.4.11's directive handlers reserve these names. Its wildcard
// handler treats other names (including custom DOM events) as actions.
fn action_directive(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(':')
        && !matches!(
            name,
            "bind"
                | "cloak"
                | "confirm"
                | "current"
                | "data"
                | "dirty"
                | "effects"
                | "id"
                | "ignore"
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
    let result = Path::parse_with_limit(value, max_depth).and_then(|path| {
        if path.segments().len() == 1
            && owner.uploads.iter().any(|field| field.name == value)
            && attr.element.eq_ignore_ascii_case("input")
        {
            match cx
                .html_attributes()
                .iter()
                .find(|other| {
                    other.element_span == attr.element_span && other.name.eq_ignore_ascii_case("type")
                })
                .and_then(|other| other.value)
            {
                Some(HtmlAttributeValue::Literal { raw, .. }) if raw.eq_ignore_ascii_case("file") => {
                    return Ok(());
                }
                Some(HtmlAttributeValue::Dynamic { .. }) => {
                    unchecked(
                        cx,
                        span,
                        "The input type determines whether this is an upload binding",
                    );
                    return Ok(());
                }
                _ => {}
            }
        }
        writable(shape, owner, path.segments())
    });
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
