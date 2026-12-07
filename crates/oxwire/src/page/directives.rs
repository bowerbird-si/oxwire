use oxblade::encode::{ArrayKey, JsonKind};

use super::*;

pub(super) struct BindingPolicy {
    shape: oxwire_core::__private::Shape,
    reactive: &'static [&'static str],
    max_depth: usize,
}

impl BindingPolicy {
    pub(super) fn new(registration: &Registration, cx: &Cx) -> Self {
        Self {
            shape: (registration.shape)(),
            reactive: registration.reactive,
            max_depth: cx.input_limits.max_path_depth.unwrap_or(usize::MAX),
        }
    }
}

pub(super) fn register(builder: BladeExtensions) -> oxblade::error::Result<BladeExtensions> {
    builder
        .block_directive_fn("persist", "endpersist", |args, body, out, _| {
            let name = text_arg(args, "@persist requires a text key")?;
            force_assets().map_err(|_| blade_error("@persist requires the Oxwire web middleware"))?;
            out.raw(&format!("<div x-persist=\"{}\">", escape_attribute(name)))?;
            out.raw(body.as_str())?;
            out.raw("</div>")
        })?
        .block_directive_fn("teleport", "endteleport", |args, body, out, _| {
            let target = text_arg(args, "@teleport requires a text selector")?;
            out.raw(&format!("<template x-teleport=\"{}\">", escape_attribute(target)))?;
            out.raw(body.as_str())?;
            out.raw("</template>")
        })?
        .directive_fn("oxwireVite", |args, out, _| {
            let error = || blade_error("@oxwireVite requires a Vite entry or a list of entries");
            let [entries] = args.values() else {
                return Err(error());
            };
            let entries = if let Some(entry) = entries.as_str() {
                vec![entry.to_owned()]
            } else if entries.type_name() == "list" {
                entries
                    .entries(100_000)?
                    .into_iter()
                    .map(|(_, entry)| entry.as_str().map(str::to_owned).ok_or_else(error))
                    .collect::<oxblade::error::Result<Vec<_>>>()?
            } else {
                return Err(error());
            };
            if laravel::context::Context::current().is_none() {
                return Err(blade_error("@oxwireVite requires a Laravel view"));
            }
            out.raw(&assets::tracked_vite(entries))
        })?
        .directive_fn("this", |args, out, _| {
            if !args.values().is_empty() {
                return Err(blade_error("@this takes no arguments"));
            }
            out.raw(&client_expression(None)?)
        })?
        .directive_fn("entangle", |args, out, _| {
            let (path, live) = match args.values() {
                [value] => (value.as_str(), false),
                [value, BladeValue::Bool(live)] => (value.as_str(), *live),
                // Read the Blade component's bag without stringifying markup or
                // admitting an arbitrary request-supplied map as a directive.
                [BladeValue::Object(bag), directive] if bag.type_name() == "attribute bag" => {
                    let directive = directive
                        .as_str()
                        .ok_or_else(|| blade_error("expected a wire directive name"))?;
                    let (path, live) = wire_attribute(bag.json_kind(), directive)?;
                    return out.raw(&client_expression(Some((path, live)))?);
                }
                _ => return Err(blade_error("@entangle requires a property path")),
            };
            let path = path.ok_or_else(|| blade_error("@entangle requires a text property path"))?;
            out.raw(&client_expression(Some((path, live)))?)
        })
}

fn text_arg<'r>(args: DirectiveArgs<'r, '_>, message: &'static str) -> oxblade::error::Result<&'r str> {
    match args.values() {
        [value] => value.as_str().ok_or_else(|| blade_error(message)),
        _ => Err(blade_error(message)),
    }
}

fn wire_attribute<'a>(attrs: JsonKind<'a>, directive: &str) -> oxblade::error::Result<(&'a str, bool)> {
    let invalid = || blade_error("@entangle could not resolve an unambiguous wire attribute");
    if directive.is_empty() || !directive.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
        return Err(invalid());
    }
    let JsonKind::Array(entries) = attrs else {
        return Err(invalid());
    };
    let mut matching = entries.filter_map(|(name, value)| {
        let ArrayKey::String(name) = name else {
            return None;
        };
        let mut parts = std::str::from_utf8(name).ok()?.strip_prefix("wire:")?.split('.');
        (parts.next() == Some(directive)).then(|| (value, parts.any(|part| part == "live")))
    });
    let (value, live) = matching.next().ok_or_else(invalid)?;
    let JsonKind::String(path) = value.json_kind() else {
        return Err(invalid());
    };
    if matching.next().is_some() {
        return Err(invalid());
    }
    Ok((std::str::from_utf8(path).map_err(|_| invalid())?, live))
}

fn client_expression(property: Option<(&str, bool)>) -> oxblade::error::Result<String> {
    if crate::runtime::in_lifecycle() {
        return Err(blade_error(
            "Oxwire client bindings require the active component view",
        ));
    }
    FRAME
        .try_with(|frame| {
            let frame = frame.borrow();
            let policy = frame
                .binding
                .as_ref()
                .ok_or_else(|| blade_error("Oxwire client bindings require the active component view"))?;
            let id = &frame.islands.component_id;
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(blade_error("invalid Oxwire component id"));
            }
            let mut expression = format!("window.Livewire.find('{id}')");
            if let Some((path, live)) = property {
                // The same expression is written into HTML attributes and scripts.
                // Admit only path tokens that cannot change JS or HTML parsing.
                let parsed = oxwire_core::Path::parse_with_limit(path, policy.max_depth)
                    .map_err(|_| blade_error("@entangle requires a valid Oxwire property path"))?;
                let parts = parsed.segments();
                if parts.iter().any(|part| {
                    matches!(*part, "__proto__" | "constructor" | "prototype")
                        || !part
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
                }) || policy.reactive.contains(&parts[0])
                    || policy.shape.check_path(parts).is_err()
                    || policy
                        .shape
                        .shape_at(parts)
                        .is_none_or(|target| target.protected())
                {
                    return Err(blade_error(
                        "@entangle requires an exposed, writable Oxwire property",
                    ));
                }
                use std::fmt::Write as _;
                let _ = write!(expression, ".entangle('{path}')");
                if live {
                    expression.push_str(".live");
                }
            }
            Ok(expression)
        })
        .map_err(|_| blade_error("Oxwire client bindings require the active component view"))?
}
