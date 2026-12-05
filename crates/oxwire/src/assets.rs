use base64::{Engine as _, engine::general_purpose::STANDARD};
use laravel_core::embed::EmbeddedInternals as _;
use serde_json::json;
use sha2::{Digest, Sha384};

use crate::{OxwireConfig, escape_attribute};

const NORMAL: &str = "livewire.min.js";
const CSP: &str = "livewire.csp.min.js";
pub(crate) const EMBEDDED: laravel_core::embed::Embedded = laravel::embed!("assets/livewire");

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

pub(crate) fn scripts(config: &OxwireConfig, origin: &str, csrf: &str, mode: Scripts) -> String {
    let uri = format!("{origin}{}", config.update_path());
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
            let src = laravel::url::vendor_asset("oxwire", filename);
            // Hash the exact bytes that the framework serves, including app overrides.
            let bytes = laravel::config().app.public_path("vendor/oxwire").join(filename);
            let integrity = match std::fs::read(bytes) {
                Ok(bytes) => STANDARD.encode(Sha384::digest(bytes)),
                Err(_) => STANDARD.encode(Sha384::digest(
                    EMBEDDED
                        .read(filename, laravel::config().app.debug)
                        .unwrap_or_default(),
                )),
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
