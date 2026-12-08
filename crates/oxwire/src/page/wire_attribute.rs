use oxblade::{
    attributes::AttributeValue,
    check::Signature,
    extend::AttributeBagMethod,
    shape::{Html, TypeDesc},
    value::{Arg, Object, Value},
};

#[derive(Debug)]
struct WireDirective {
    name: String,
    directive: Option<String>,
    value: serde_json::Value,
    modifiers: Vec<String>,
    html: Html,
}

impl<'a> Object<'a> for WireDirective {
    fn type_name(&self) -> &'static str {
        "WireDirective"
    }

    fn display(&self) -> oxblade::error::Result<String> {
        Ok(self.html.as_str().to_owned())
    }

    fn display_text(&self) -> Option<&str> {
        Some(self.html.as_str())
    }

    fn is_trusted_html(&self) -> bool {
        true
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<oxblade::error::Result<Value<'a>>> {
        let value = match (name, args.as_slice()) {
            ("name", []) => Value::string(self.name.clone()),
            ("directive", []) => self.directive.clone().map_or(Value::Bool(false), Value::string),
            ("value", []) => super::owned_blade_value(self.value.clone()),
            ("modifiers", []) => Value::List(self.modifiers.iter().cloned().map(Value::string).collect()),
            ("hasModifier" | "has_modifier", [Arg::Value(value)]) => Value::Bool(
                value
                    .as_str()
                    .is_some_and(|name| self.modifiers.iter().any(|m| m == name)),
            ),
            ("toHtml" | "to_html", []) => Value::html(self.html.as_str().to_owned()),
            ("toString" | "to_string", []) => Value::string(match &self.value {
                serde_json::Value::String(value) => value.clone(),
                serde_json::Value::Bool(true) => "1".into(),
                serde_json::Value::Number(value) => value.to_string(),
                _ => String::new(),
            }),
            _ => return None,
        };
        Some(Ok(value))
    }
}

pub(super) fn registration() -> AttributeBagMethod {
    AttributeBagMethod::new(
        "wire",
        Signature::new(vec![TypeDesc::String], TypeDesc::Any),
        |bag, args, cx| {
            let name = args[0]
                .as_str()
                .ok_or_else(|| super::blade_error("wire() requires a directive name"))?;
            let prefix = format!("wire:{name}");
            let mut wire = WireDirective {
                name: name.into(),
                directive: None,
                value: serde_json::Value::Bool(false),
                modifiers: Vec::new(),
                html: Html::new(""),
            };
            // Livewire 4.4.11 uses whereStartsWith and takes the first match,
            // even when a longer directive name shares that prefix.
            if let Some((directive, value)) = bag.all().iter().find(|(key, _)| key.starts_with(&prefix)) {
                wire.directive = Some(directive.clone());
                wire.value = super::attribute(value);
                wire.modifiers = directive
                    .replace(&prefix, "")
                    .split('.')
                    .filter(|m| !m.is_empty() && *m != "0")
                    .map(str::to_owned)
                    .collect();
                // The context's entry writer applies the same hardened escaping
                // and output bounds as the rest of the attribute bag.
                let escaped = match value {
                    AttributeValue::Html(text) => AttributeValue::Text(text.clone()),
                    _ => value.clone(),
                };
                wire.html = cx.render_entry(directive, &escaped)?;
            }
            Ok(Value::object(wire))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxblade::{
        attributes::{AttributeBag, Attributes},
        engine::{Environment, RequestContext},
        loader::MemoryLoader,
        value::ValueMap,
    };

    #[test]
    fn echo_escapes_the_entry_and_string_cast_is_only_the_value() -> oxblade::error::Result<()> {
        let env = Environment::builder(MemoryLoader::new().view(
            "page",
            concat!(
                "{{ attributes.wire('model') }}|{{ attributes.wire('model').toString() }}|",
                "{{ attributes.wire('absent').modifiers().len() }}|",
                "{{ attributes.wire('absent').hasModifier('live') }}",
            ),
        ))
        .attribute_bag_method(registration())?
        .build();
        let attributes = AttributeBag::new(Attributes::from([
            ("wire:model.live".into(), AttributeValue::Text("x\"<&".into())),
            ("wire:model".into(), AttributeValue::Text("later".into())),
        ]));
        let values = ValueMap::from([("attributes".into(), Value::object(attributes))]);
        let rendered =
            env.__adapter_render_layers_with_top_level("page", [], values, &RequestContext::default(), None)?;
        assert_eq!(
            rendered,
            "wire:model.live=\"x&quot;&lt;&amp;\"|x&quot;&lt;&amp;|0|false"
        );
        Ok(())
    }
}
