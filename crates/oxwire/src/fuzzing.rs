//! Entry points for the cargo-fuzz targets in `fuzz/`.
//!
//! Compiled only with `--cfg fuzzing`, which `cargo fuzz` sets. Never part of the public API.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::{CallParams, Limits, Memo, Result, SnapshotKeys, StreamTarget, UploadConfig};

pub use crate::component::Arguments;

/// Render permits and blocking-capacity tokens still held on the current Tokio runtime, or `None` when
/// Oxwire admission never sized it. Both are `0` once every request on it has finished.
pub fn admission_in_use() -> Option<(usize, usize)> {
    crate::runtime::in_use()
}

/// Split a `__dispatch` call into the event name and the listener's arguments.
pub fn event_params(params: CallParams) -> Result<(String, CallParams)> {
    crate::component::event_params(params)
}

/// One streamed chunk, as `Cx::stream` writes it.
pub fn stream_frame(id: &str, target: &StreamTarget<'_>, content: &str, mode: &str) -> String {
    crate::stream::frame(id, target, content, mode)
}

/// The final JSON payload of a streamed update.
pub fn stream_final_payload(body: &str) -> String {
    crate::stream::final_payload(body)
}

/// Encode a component name for its module URL.
pub fn encode_module_name(name: &str) -> String {
    crate::modules::encode_name(name)
}

/// Decode a module URL's component name, or `None` for anything that isn't an encoded name.
pub fn decode_module_name(name: &str) -> Option<String> {
    crate::modules::decode_name(name)
}

/// Decode a `__lazyLoad` argument for the instance the memo names.
pub fn lazy_container(
    keys: &SnapshotKeys,
    argument: &str,
    memo: &Memo,
) -> Result<(Map<String, Value>, bool)> {
    crate::endpoint::lazy_container(keys, argument, memo)
}

/// The scope an upload handle is bound to.
pub struct UploadScope<'a> {
    /// The MAC purpose, such as `"file"` or `"ingress"`.
    pub purpose: &'a str,
    /// The component name.
    pub component: &'a str,
    /// The component instance id.
    pub instance: &'a str,
    /// The upload field.
    pub field: &'a str,
    /// The session id.
    pub session: &'a str,
}

impl UploadScope<'_> {
    fn field(&self) -> crate::upload::Field {
        crate::upload::Field {
            component: self.component.to_owned(),
            instance: self.instance.to_owned(),
            field: self.field.to_owned(),
        }
    }
}

/// Issue an upload handle for a stored file id.
pub fn upload_handle(keys: &SnapshotKeys, scope: &UploadScope<'_>, id: &str, expires: u64) -> Result<String> {
    crate::upload::handle(keys, scope.purpose, &scope.field(), scope.session, id, expires)
}

/// Verify an upload handle at a given time and return its file id.
pub fn verify_upload_handle<'a>(
    keys: &SnapshotKeys,
    scope: &UploadScope<'_>,
    token: &'a str,
    now: u64,
) -> Result<&'a str> {
    crate::upload::verify_at(keys, scope.purpose, &scope.field(), scope.session, token, now)
}

/// Split an upload handle into its file id, expiry and tag.
pub fn parse_upload_handle(handle: &str) -> Result<(&str, u64, &str)> {
    crate::upload::parse_handle(handle)
}

/// Whether an upload's first bytes are sniffed as SVG.
pub fn looks_like_svg(first: &[u8]) -> bool {
    crate::upload::looks_like_svg(first)
}

/// Whether a client file name may enter a multipart header.
pub fn valid_client_name(name: &str) -> bool {
    crate::upload::valid_client_name(name)
}

/// The multipart head for a validated client file name.
pub fn multipart_head(boundary: &str, name: &str) -> String {
    crate::upload::multipart_head(boundary, name)
}

/// Whether a detected extension may be previewed under this configuration.
pub fn preview_allowed(config: &UploadConfig, extension: Option<&str>) -> bool {
    crate::upload::preview_allowed_extension(config, extension)
}

/// Mint the lazy island grant for a component instance.
pub fn sign_island_load(keys: &SnapshotKeys, memo: &Memo, name: &str, token: &str) -> Result<String> {
    crate::islands::sign_load(
        keys,
        memo,
        &crate::islands::Grant {
            name: name.into(),
            token: token.into(),
            site: token.split_once('-').map_or("", |(site, _)| site).into(),
            id: "a".repeat(32),
            parents: vec!["b".repeat(32)],
        },
    )
    .map_err(crate::component::protocol)
}

/// Decode and verify the lazy island grant against a component instance.
pub fn decode_island_load(keys: &SnapshotKeys, memo: &Memo, argument: &str) -> Result<(String, String)> {
    crate::islands::decode_load(keys, memo, argument)
        .map(|grant| (grant.name, grant.token))
        .map_err(crate::component::protocol)
}

/// Exercise slot restore after authentication, with an isolated budget for this input.
pub fn restore_signed_slots(snapshot: &crate::VerifiedSnapshot) -> Result<()> {
    use oxblade::engine::{Limits, RenderBudget};
    let budget = RenderBudget::new(Limits::default().with_output(65_536).with_work(131_072));
    crate::page::restore_slots(snapshot, &budget).map(|_| ())
}

/// Create a valid slot record to exercise restore beyond header rejection.
pub fn marked_slot_record() -> oxblade::error::Result<Vec<u8>> {
    use oxblade::{
        engine::{Environment, Limits, RenderBudget, RequestContext},
        extend::{StructuralInstrumentation, StructuralRender},
        loader::MemoryLoader,
        region::Registration,
    };
    let env = Environment::builder(MemoryLoader::new().view("slot", "@if(true)<b>slot</b>@endif"))
        .structural_instrumentation(
            StructuralInstrumentation::new(Registration::new("fuzz.slot", "1"))
                .markers("<!--OPEN-->", "<!--CLOSE-->"),
        )?
        .build();
    let request = RequestContext::default().with_budget(
        RenderBudget::new(Limits::default()).with_extension(StructuralRender::new().markers(true)),
    );
    Ok(env.render_marked_layers("slot", [], &request, None)?.to_bytes())
}

/// Parse an HTTP query string with Oxwire's nested-bracket grammar under the given limits.
pub fn component_query(uri: &axum::http::Uri, normal_request: bool, limits: &Limits) -> Map<String, Value> {
    crate::url::component_query(uri, normal_request, limits)
}

/// Parse an HTTP query string into literal key/value pairs under the given limits.
pub fn literal_query(uri: &axum::http::Uri, limits: &Limits) -> BTreeMap<String, String> {
    crate::url::literal_query(uri, limits)
}

/// Decode a JSON-bearing query string value under the given limits.
pub fn decode_query_value(raw: Value, limits: &Limits) -> Result<Value> {
    crate::url::decode_value(raw, limits)
}
