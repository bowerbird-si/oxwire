use std::{fmt::Write as _, sync::OnceLock};

use axum::{body::Body, http::header};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use laravel::http::{Request, Response, StatusCode};
use serde_json::{Value, json};
use sha2::{Digest, Sha384};

use crate::{OxwireConfig, escape_attribute};

const NORMAL: &str = "livewire.min.js";
const CSP: &str = "livewire.csp.min.js";
const EMBEDDED: laravel::embed::Embedded = laravel::embed!("assets/livewire");

// Livewire v4.4.11, FrontendAssets::styles (MIT). See the adjacent provenance file.
const STYLE: &str = include_str!("../assets/livewire/styles.html");

pub(crate) fn styles(config: &OxwireConfig) -> String {
    styles_with_nonce(config, None)
}

pub(crate) fn styles_with_nonce(config: &OxwireConfig, nonce: Option<&str>) -> String {
    let color = config.progress_bar_color.as_str();
    let color = if matches!(color.len(), 4 | 5 | 7 | 9)
        && color
            .strip_prefix('#')
            .is_some_and(|s| s.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        color
    } else {
        "#2299dd"
    };
    let nonce = nonce
        .map(str::to_owned)
        .or_else(laravel::view::csp_nonce)
        .filter(|nonce| !nonce.is_empty())
        .map_or_else(String::new, |nonce| {
            format!("nonce=\"{}\" data-livewire-style", escape_attribute(&nonce))
        });
    STYLE
        .replace("{$progressBarColor}", color)
        .replace("{$nonce}", &nonce)
}

#[derive(Clone, Copy)]
pub(crate) enum Scripts {
    Tag,
    Config,
}

pub(crate) fn scripts(
    config: &OxwireConfig,
    origin: &str,
    update_path: &str,
    csrf: &str,
    mode: Scripts,
) -> String {
    scripts_with_options(config, origin, update_path, csrf, mode, &ScriptOptions::default())
}

#[derive(Default)]
pub(crate) struct ScriptOptions<'a> {
    pub(crate) nonce: Option<&'a str>,
    pub(crate) url: Option<&'a str>,
}

pub(crate) fn valid_script_url(url: &str) -> bool {
    !url.is_empty()
        && !url.starts_with("//")
        && !url.contains(['\\', '#'])
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
        && (url.starts_with('/') || !url.split('/').next().unwrap_or_default().contains(':'))
}

pub(crate) fn valid_script_attribute(name: &str, value: &Value) -> bool {
    (matches!(
        name,
        "id" | "class" | "async" | "defer" | "crossorigin" | "referrerpolicy" | "fetchpriority"
    ) || (name.starts_with("data-")
        && name.len() > 5
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !matches!(
            name,
            "data-csrf" | "data-update-uri" | "data-module-url" | "data-no-progress-bar"
        )))
        && (value.is_string() || value.is_boolean())
}

pub(crate) fn scripts_with_options(
    config: &OxwireConfig,
    origin: &str,
    update_path: &str,
    csrf: &str,
    mode: Scripts,
    options: &ScriptOptions<'_>,
) -> String {
    let uri = format!("{origin}{update_path}");
    let modules = format!("{origin}{}", config.path);
    let nonce = options
        .nonce
        .map(str::to_owned)
        .or_else(laravel::view::csp_nonce)
        .unwrap_or_default();
    let nonce_attribute = if nonce.is_empty() {
        String::new()
    } else {
        format!(" nonce=\"{}\"", escape_attribute(&nonce))
    };
    let progress = if config.show_progress_bar {
        ""
    } else {
        "data-no-progress-bar"
    };

    match mode {
        Scripts::Tag => {
            let filename = if config.csp { CSP } else { NORMAL };
            let (_, digest) = bundle(config.csp);
            let integrity = STANDARD.encode(digest);
            let src = if let Some(path) = options.url {
                let slash = if path.starts_with('/') { "" } else { "/" };
                let separator = if path.contains('?') { '&' } else { '?' };
                format!("{origin}{slash}{path}{separator}id={}", hex::encode(digest))
            } else if let Some(path) = &config.script_uri {
                format!("{origin}{path}?id={}", hex::encode(digest))
            } else {
                // In production the framework serves the embedded bytes. A static
                // copy must match them, not gain authority to change the SRI.
                laravel::url::vendor_asset("oxwire", filename)
            };
            let mut attributes = String::new();
            if !config.script_tag_attributes.contains_key("data-navigate-once") {
                attributes.push_str(" data-navigate-once=\"true\"");
            }
            for (name, value) in &config.script_tag_attributes {
                if valid_script_attribute(name, value) {
                    if let Some(text) = value.as_str() {
                        let _ = write!(attributes, " {name}=\"{}\"", escape_attribute(text));
                    } else if value.as_bool() == Some(true) {
                        let _ = write!(attributes, " {name}=\"true\"");
                    }
                }
            }
            let progress = if progress.is_empty() {
                ""
            } else {
                " data-no-progress-bar"
            };
            format!(
                "<script src=\"{}\" data-csrf=\"{}\" data-update-uri=\"{}\" data-module-url=\"{}\" integrity=\"sha384-{integrity}\"{nonce_attribute}{progress}{attributes}></script>",
                escape_attribute(&src),
                escape_attribute(csrf),
                escape_attribute(&uri),
                escape_attribute(&modules),
            )
        }
        Scripts::Config => {
            let data = json!({
                "csrf": csrf, "uri": uri, "moduleUrl": modules, "progressBar": progress, "nonce": nonce,
            });
            let data = data
                .to_string()
                .replace('<', "\\u003c")
                .replace('>', "\\u003e")
                .replace('&', "\\u0026")
                .replace('\u{2028}', "\\u2028")
                .replace('\u{2029}', "\\u2029");
            format!(
                "<script{nonce_attribute} data-navigate-once=\"true\">window.livewireScriptConfig = {data};</script>"
            )
        }
    }
}

// These are the only files referenced by the embedded frontend. Do not
// publish debug sources, source maps, or internal stylesheet templates.
#[cfg(unix)]
pub(crate) fn published_files() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    [
        NORMAL,
        CSP,
        "manifest.json",
        "LICENSE-livewire.md",
        "THIRD-PARTY-NOTICES.txt",
    ]
    .into_iter()
    .filter_map(|name| Some((name, EMBEDDED.get(name)?)))
}

pub(crate) fn tracked_vite(entries: Vec<String>) -> String {
    let markup = laravel::view::vite(entries).into_string();
    let mut result = String::new();
    for line in markup.split_inclusive('\n') {
        // Only tag forms emitted by Laravel's Vite helper. Do not modify its
        // internal dev-mode reload script or the manifest's module preloads.
        if (line.starts_with("<script type=\"module\" src=")
            || line.starts_with("<link rel=\"stylesheet\" href="))
            && let Some(at) = line.find(' ')
        {
            result.push_str(&line[..at]);
            result.push_str(" data-navigate-track=\"reload\"");
            result.push_str(&line[at..]);
        } else {
            result.push_str(line);
        }
    }
    result
}

// Unlike a published static file, the custom route always runs the app's
// middleware. Serve the pinned bytes and revalidate privately.
pub(crate) async fn script(request: Request) -> crate::Result<Response> {
    let (bytes, digest) = bundle(laravel::config().section::<OxwireConfig>().csp);
    let etag = format!("\"{}\"", hex::encode(digest));
    let fresh = request
        .headers()
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|line| line.split(','))
        .any(|tag| tag.trim() == "*" || tag.trim().trim_start_matches("W/") == etag);
    let mut response = axum::http::Response::builder()
        .header(header::CACHE_CONTROL, "private, no-cache")
        .header(header::ETAG, etag);
    let body = if fresh {
        response = response.status(StatusCode::NOT_MODIFIED);
        Body::empty()
    } else {
        response = response
            .header(header::CONTENT_TYPE, "text/javascript")
            .header(header::CONTENT_LENGTH, bytes.len());
        Body::from(bytes)
    };
    Ok(Response::from_http(
        response
            .body(body)
            .map_err(|error| laravel::Error::new(500, error))?,
    ))
}

fn bundle(csp: bool) -> (&'static [u8], &'static sha2::digest::Output<Sha384>) {
    static NORMAL_DIGEST: OnceLock<sha2::digest::Output<Sha384>> = OnceLock::new();
    static CSP_DIGEST: OnceLock<sha2::digest::Output<Sha384>> = OnceLock::new();
    let (bytes, digest): (&[u8], _) = if csp {
        (
            include_bytes!("../assets/livewire/livewire.csp.min.js"),
            &CSP_DIGEST,
        )
    } else {
        (
            include_bytes!("../assets/livewire/livewire.min.js"),
            &NORMAL_DIGEST,
        )
    };
    (bytes, digest.get_or_init(|| Sha384::digest(bytes)))
}
