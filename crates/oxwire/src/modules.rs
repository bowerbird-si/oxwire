use std::sync::Arc;

use laravel::{
    container::Inject,
    http::{HeaderValue, Request, Response, header},
};
use serde_json::json;

use crate::{Cx, Result, component::Registration, provider::Runtime};

// Livewire 4.4.11, SupportJsModules::moduleUrl (MIT).
pub(crate) fn encode_name(name: &str) -> String {
    name.replace('.', "--").replace("::", "---").replace(':', "----")
}

pub(crate) fn decode_name(name: &str) -> Option<String> {
    if name.is_empty()
        || name.len() > 250
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return None;
    }
    let decoded = name.replace("----", ":").replace("---", "::").replace("--", ".");
    if encode_name(&decoded) != name
        || decoded
            .replace("::", ":")
            .split(['.', ':'])
            .any(|segment| segment.split('-').any(str::is_empty))
    {
        return None;
    }
    Some(decoded)
}

pub(crate) async fn javascript(runtime: Inject<Arc<Runtime>>, request: Request) -> Result<Response> {
    let filename = request.route("filename").ok_or_else(not_found)?;
    let name = filename
        .strip_suffix(".js")
        .and_then(decode_name)
        .ok_or_else(not_found)?;
    let entry = runtime.component(&name).ok_or_else(not_found)?;
    let source = sources(&runtime, &name, entry)[0].ok_or_else(not_found)?;
    Ok(asset(
        &request,
        source.to_owned(),
        "text/javascript; charset=utf-8",
        version(source),
    ))
}

pub(crate) async fn stylesheet(runtime: Inject<Arc<Runtime>>, request: Request) -> Result<Response> {
    let filename = request.route("filename").ok_or_else(not_found)?;
    let (name, kind) = match filename.strip_suffix(".global.css") {
        Some(name) => (name, 2),
        None => (filename.strip_suffix(".css").ok_or_else(not_found)?, 1),
    };
    let name = decode_name(name).ok_or_else(not_found)?;
    let entry = runtime.component(&name).ok_or_else(not_found)?;
    let source = sources(&runtime, &name, entry)[kind].ok_or_else(not_found)?;
    // Livewire 4.4.11, SupportCssModules (MIT), wraps scoped styles in a CSS
    // nesting selector. Scope styles to the public name written to the component root.
    let content = if kind == 1 {
        format!("[wire\\:name=\"{name}\"] {{\n{source}\n}}")
    } else {
        source.to_owned()
    };
    Ok(asset(
        &request,
        content,
        "text/css; charset=utf-8",
        version(source),
    ))
}

fn not_found() -> laravel::Error {
    laravel::abort(404)
}

fn asset(request: &Request, text: impl Into<axum::body::Body>, mime: &'static str, hash: u32) -> Response {
    let version = crate::url::query(request.uri()).get("v").cloned();
    let immutable = version
        .as_ref()
        .and_then(serde_json::Value::as_str)
        .is_some_and(|version| version == hash.to_string());
    let mut response = Response::new(text.into());
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    let cache = if immutable {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

pub(crate) fn version(text: &str) -> u32 {
    // Nonzero, because the unchanged client tests the effect for truthiness.
    crate::session::crc32(text.bytes()).max(1)
}

pub(crate) fn sources<'a>(runtime: &'a Runtime, name: &str, entry: &'a Registration) -> [Option<&'a str>; 3] {
    let source = runtime.prepared_source(name);
    std::array::from_fn(|index| entry.modules[index].or_else(|| source?.modules[index].as_deref()))
}

pub(crate) fn effects(cx: &mut Cx, modules: [Option<&str>; 3], script: bool, styles: bool) {
    for (index, key) in ["scriptModule", "styleModule", "globalStyleModule"]
        .into_iter()
        .enumerate()
    {
        if (if index == 0 { script } else { styles })
            && let Some(source) = modules[index]
        {
            cx.effects.extra.insert(key.into(), json!(version(source)));
        }
    }
}

pub(crate) fn preload(prefix: &str, origin: &str, name: &str, hash: u32) -> String {
    let url = format!("{origin}{prefix}/js/{}.js?v={hash}", encode_name(name));
    format!(
        "<link rel=\"modulepreload\" href=\"{}\">",
        crate::escape_attribute(&url)
    )
}

#[cfg(test)]
mod tests {
    use super::{decode_name, encode_name};

    #[test]
    fn exact_module_codec() {
        for name in [
            "ui::nested.panel:sub-view",
            "counter",
            "multi-word",
            "widgets.recent",
        ] {
            assert_eq!(decode_name(&encode_name(name)).as_deref(), Some(name));
        }
        for name in [
            "..", "foo/bar", "%2e%2e", "foo\\bar", "a-----b", "abc-", "a%2fb", "-leading",
        ] {
            assert!(decode_name(name).is_none());
        }
    }
}
