use oxblade::encode::{ArrayKey, JsonKind};
use oxwire_core::__private::Shape;

use super::*;

pub(super) struct BindingPolicy {
    shape: Shape,
    reactive: &'static [&'static str],
    max_depth: usize,
}

impl BindingPolicy {
    pub(super) fn new(registration: &Registration, cx: &Cx) -> Self {
        Self {
            shape: Shape::invoke(registration.shape),
            reactive: registration.reactive,
            max_depth: cx.input_limits.max_path_depth.unwrap_or(usize::MAX),
        }
    }
}

pub(super) fn register(builder: BladeExtensions) -> oxblade::error::Result<BladeExtensions> {
    builder
        .block_directive_fn("persist", "endpersist", |args, body, out, _| {
            let [key] = args.values() else {
                return Err(blade_error("@persist requires a scalar key"));
            };
            let name = persist_key(key)?;
            force_assets().map_err(|_| blade_error("@persist requires the Oxwire web middleware"))?;
            out.raw(&format!("<div x-persist=\"{}\">", escape_attribute(&name)))?;
            out.raw(body.as_str())?;
            out.raw("</div>")
        })?
        .block_directive_fn("teleport", "endteleport", |args, body, out, _| {
            let target = text_arg(args, "@teleport requires a text selector")?;
            out.raw(&format!("<template x-teleport=\"{}\">", escape_attribute(target)))?;
            out.raw(body.as_str())?;
            out.raw("</template>")
        })?
        .directive_fn("oxwireVite", |args, out, cx| {
            let error = || blade_error("@oxwireVite requires a Vite entry or a list of entries");
            let [entries] = args.values() else {
                return Err(error());
            };
            let entries = if let Some(entry) = entries.as_str() {
                vec![entry.to_owned()]
            } else if entries.type_name() == "list" {
                let budget = cx
                    .request()
                    .budget
                    .as_ref()
                    .ok_or_else(|| blade_error("@oxwireVite requires a Blade render budget"))?;
                let entries = entries.entries(budget.remaining_expansion())?;
                budget.charge_expansion(entries.len())?;
                entries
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
            let (value, live) = match args.values() {
                [value] => (value, false),
                [value, BladeValue::Bool(live)] => (value, *live),
                // Read the Blade component's bag without stringifying markup or
                // admitting an arbitrary request-supplied map as a directive.
                [BladeValue::Object(bag), directive] if bag.type_name() == "attribute bag" => {
                    active_binding()?;
                    let directive = directive
                        .as_str()
                        .ok_or_else(|| inline::reject_render_input("expected a wire directive name"))?;
                    let (path, live) = wire_attribute(bag.json_kind(), directive)?;
                    return out.raw(&client_expression(Some((path, live)))?);
                }
                _ => return Err(blade_error("@entangle requires a property path")),
            };
            active_binding()?;
            let path = value
                .as_str()
                .ok_or_else(|| inline::reject_render_input("@entangle requires a text property path"))?;
            out.raw(&client_expression(Some((path, live)))?)
        })
}

fn persist_key(value: &BladeValue<'_>) -> oxblade::error::Result<String> {
    match value {
        // Keep large JSON integers exact rather than coercing them through f64.
        BladeValue::Json(Value::Number(number)) if number.is_i64() || number.is_u64() => {
            Ok(number.to_string())
        }
        value => match value.scalar() {
            BladeValue::Bool(true) => Ok("1".into()),
            BladeValue::Bool(false) | BladeValue::Null => Ok(String::new()),
            scalar @ (BladeValue::Str(_) | BladeValue::Int(_) | BladeValue::Float(_)) => scalar.display(),
            _ => Err(blade_error("@persist requires a scalar key")),
        },
    }
}

fn text_arg<'r>(args: DirectiveArgs<'r, '_>, message: &'static str) -> oxblade::error::Result<&'r str> {
    match args.values() {
        [value] => value.as_str().ok_or_else(|| blade_error(message)),
        _ => Err(blade_error(message)),
    }
}

fn wire_attribute<'a>(attrs: JsonKind<'a>, directive: &str) -> oxblade::error::Result<(&'a str, bool)> {
    let invalid = || inline::reject_render_input("@entangle could not resolve an unambiguous wire attribute");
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

fn missing_binding() -> BladeError {
    blade_error("Oxwire client bindings require the active component view")
}

fn active_binding() -> oxblade::error::Result<()> {
    if crate::runtime::in_lifecycle()
        || !FRAME
            .try_with(|frame| frame.borrow().binding.is_some())
            .unwrap_or(false)
    {
        return Err(missing_binding());
    }
    Ok(())
}

fn client_expression(property: Option<(&str, bool)>) -> oxblade::error::Result<String> {
    active_binding()?;
    let expression = FRAME.with(|frame| {
        let frame = frame.borrow();
        let policy = frame.binding.as_ref().ok_or_else(missing_binding)?;
        let id = &frame.islands.component_id;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(blade_error("invalid Oxwire component id"));
        }
        let mut expression = format!("window.Livewire.find('{id}')");
        if let Some((path, live)) = property {
            let Ok(parsed) = oxwire_core::Path::parse_with_limit(path, policy.max_depth) else {
                return Ok(None);
            };
            let instance = &frame.computed.as_ref().ok_or_else(missing_binding)?.instance;
            if !policy.allows(&parsed) || instance.get(&parsed).is_err() {
                return Ok(None);
            }
            use std::fmt::Write as _;
            let _ = write!(expression, ".entangle('{path}')");
            if live {
                expression.push_str(".live");
            }
        }
        Ok(Some(expression))
    })?;
    expression
        .ok_or_else(|| inline::reject_render_input("@entangle requires an exposed, writable Oxwire property"))
}

impl BindingPolicy {
    fn allows(&self, path: &oxwire_core::Path<'_>) -> bool {
        let parts = path.segments();
        // The same expression is written into HTML attributes and scripts.
        // Admit only path tokens that cannot change JS or HTML parsing.
        if parts.iter().any(|part| {
            matches!(*part, "__proto__" | "constructor" | "prototype")
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        }) || self.reactive.contains(&parts[0])
            || self.shape.check_path(parts).is_err()
        {
            return false;
        }
        if let Some(target) = self.shape.shape_at(parts) {
            return !target.protected();
        }
        // Dynamic PHP values have no static shape below their root. Other
        // opaque shapes (such as legacy models) are not eligible for binding.
        (1..parts.len())
            .rev()
            .find_map(|len| self.shape.shape_at(&parts[..len]))
            .is_some_and(|shape| matches!(shape.unwrapped(), Shape::Dynamic))
    }
}
