use std::sync::OnceLock;

use axum::{body::Body, http::header};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use laravel::http::{Request, Response, StatusCode};
use serde_json::json;
use sha2::{Digest, Sha384};

use crate::{OxwireConfig, escape_attribute};

const NORMAL: &str = "livewire.min.js";
const CSP: &str = "livewire.csp.min.js";
const EMBEDDED: laravel::embed::Embedded = laravel::embed!("assets/livewire");

// Livewire v4.4.11, FrontendAssets::styles (MIT). See the adjacent provenance file.
const STYLE: &str = include_str!("../assets/livewire/styles.html");

pub(crate) fn styles(config: &OxwireConfig) -> String {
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
    let nonce = laravel::view::csp_nonce().map_or_else(String::new, |nonce| {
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
    let uri = format!("{origin}{update_path}");
    let modules = format!("{origin}{}", config.path);
    let nonce = laravel::view::csp_nonce().unwrap_or_default();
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
            let (src, integrity) = if let Some(path) = &config.script_uri {
                let (_, digest) = bundle(config.csp);
                (format!("{origin}{path}?id={digest:x}"), STANDARD.encode(digest))
            } else {
                let src = laravel::url::vendor_asset("oxwire", filename);
                // Hash the exact bytes that the framework serves, including app overrides.
                let app = &laravel::config().app;
                let published = app.public_path("vendor/oxwire").join(filename);
                let source = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/livewire"));
                let on_disk = std::fs::read(published).ok().or_else(|| {
                    app.debug
                        .then(|| std::fs::read(source.join(filename)).ok())
                        .flatten()
                });
                let integrity = STANDARD.encode(Sha384::digest(
                    on_disk
                        .as_deref()
                        .or_else(|| EMBEDDED.get(filename))
                        .unwrap_or_default(),
                ));
                (src, integrity)
            };
            let progress = if progress.is_empty() {
                ""
            } else {
                " data-no-progress-bar"
            };
            format!(
                "<script src=\"{}\" data-csrf=\"{}\" data-update-uri=\"{}\" data-module-url=\"{}\" data-navigate-once=\"true\" integrity=\"sha384-{integrity}\"{nonce_attribute}{progress}></script>",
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

// Unlike a published static file, the custom route always runs the app's
// middleware. Serve the pinned bytes and revalidate privately.
pub(crate) async fn script(request: Request) -> crate::Result<Response> {
    let (bytes, digest) = bundle(laravel::config().section::<OxwireConfig>().csp);
    let etag = format!("\"{digest:x}\"");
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
