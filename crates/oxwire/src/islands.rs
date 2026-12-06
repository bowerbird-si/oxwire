//! Livewire island regions, wire markers and authenticated mount bindings.
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use oxblade::{
    ast::DirectiveName,
    error::{Error as BladeError, ErrorKind, Result as BladeResult},
    extend::DirectiveArgs,
    lexer::{DirectiveTable, Mode as LexMode, TokenKind, lex},
    region::{Region, RegionMode, RegionSelection, RegionState, Registration},
    span::FileId,
    value::{Value as BladeValue, ValueMap},
};
use serde_json::{Value, json};

use crate::{Call, CallParams, Error, Memo, SnapshotKeys};

pub(super) const INLINE_VIEW: &str = "oxwire-inline::component";
const BINDINGS: &str = "oxwireIslandBindingIds";
const GRANTS: &str = "oxwireIslandLoads";
const PURPOSE: &str = "island-load";
const REGISTRATION: Registration = Registration::new("oxwire.island", "1");

#[derive(Default)]
pub(super) struct Inline {
    pub(super) mounting: bool,
    pub(super) site: Option<String>,
    mounted: Vec<Mounted>,
}

struct Mounted {
    name: String,
    token: String,
    lazy: bool,
    binding: Option<Binding>,
}

#[derive(Clone)]
pub(super) struct Binding {
    pub selection: RegionSelection,
    pub source: Option<Arc<str>>,
    pub lazy: bool,
}

#[derive(Default)]
pub(super) struct Bindings(Mutex<BindingCache>);

#[derive(Default)]
struct BindingCache {
    entries: HashMap<String, Binding>,
    order: VecDeque<String>,
    bytes: usize,
}

impl Bindings {
    fn insert(&self, binding: Binding) -> Result<String, Error> {
        // Selections are engine-local. Bound the mount registry even when clients
        // discard their pages without ever issuing another request.
        const MAX_ENTRIES: usize = 16_384;
        const MAX_BYTES: usize = 16 * 1024 * 1024;
        let size = binding.source.as_ref().map_or(0, |source| source.len());
        if size > MAX_BYTES {
            return Err(Error::Limit);
        }
        let mut cache = self.0.lock().map_err(|_| Error::Dehydrate)?;
        while cache.entries.len() >= MAX_ENTRIES || cache.bytes + size > MAX_BYTES {
            if let Some(id) = cache.order.pop_front()
                && let Some(old) = cache.entries.remove(&id)
            {
                cache.bytes -= old.source.as_ref().map_or(0, |source| source.len());
            }
        }
        let id = crate::page::random_id(32);
        cache.entries.insert(id.clone(), binding);
        cache.order.push_back(id.clone());
        cache.bytes += size;
        Ok(id)
    }

    pub(super) fn get(&self, memo: &Memo, index: usize) -> Result<Binding, Error> {
        let id = memo
            .extra
            .get(BINDINGS)
            .and_then(|ids| ids.get(index))
            .and_then(Value::as_str)
            .ok_or(Error::Snapshot)?;
        let cache = self.0.lock().map_err(|_| Error::Dehydrate)?;
        cache.entries.get(id).cloned().ok_or(Error::Snapshot)
    }
}

impl Inline {
    pub(super) fn finish(
        self,
        memo: &mut Memo,
        keys: &SnapshotKeys,
        bindings: &Bindings,
    ) -> Result<(), Error> {
        if self.mounted.is_empty() {
            return Ok(());
        }
        let mut ids = memo
            .extra
            .shift_remove(BINDINGS)
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let mut grants = memo
            .extra
            .shift_remove(GRANTS)
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        for Mounted {
            name,
            token,
            lazy,
            binding,
        } in self.mounted
        {
            if lazy {
                grants.push(Value::String(sign_load(keys, memo, &name, &token)?));
            }
            memo.islands.push(json!({ "name": name, "token": token }));
            ids.push(
                binding
                    .map(|b| bindings.insert(b))
                    .transpose()?
                    .map_or(Value::Null, Value::String),
            );
        }
        memo.extra.insert(BINDINGS.to_owned(), Value::Array(ids));
        if !grants.is_empty() {
            memo.extra.insert(GRANTS.to_owned(), Value::Array(grants));
        }
        Ok(())
    }
}

pub(super) struct Selected(pub Island);

/// How an island response changes its current DOM range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IslandMode {
    /// Morph the current content, preserving existing matching elements.
    #[default]
    Morph,
    /// Add new markup after the current content.
    Append,
    /// Add new markup before the current content.
    Prepend,
}

impl IslandMode {
    fn wire(self) -> &'static str {
        match self {
            Self::Morph => "morph",
            Self::Append => "append",
            Self::Prepend => "prepend",
        }
    }
}

/// A request to render a mounted island by name.
///
/// ```
/// use oxwire::{Island, IslandMode};
/// let fragment = Island::new("results").mode(IslandMode::Append);
/// ```
#[derive(Clone)]
pub struct Island {
    pub(super) name: String,
    pub(super) mode: IslandMode,
    pub(super) content: Option<oxblade::Html>,
    pub(super) data: crate::component::Props,
    pub(super) mount: bool,
    pub(super) stream: bool,
}

impl Island {
    /// Render each mounted occurrence of the given name in morph mode.
    ///
    /// ```
    /// let fragment = oxwire::Island::new("results");
    /// ```
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            mode: IslandMode::Morph,
            content: None,
            data: Default::default(),
            mount: false,
            stream: false,
        }
    }

    /// Set how the fragment changes the DOM.
    ///
    /// ```
    /// let fragment = oxwire::Island::new("results").mode(oxwire::IslandMode::Prepend);
    /// ```
    pub fn mode(mut self, mode: IslandMode) -> Self {
        self.mode = mode;
        self
    }

    /// Use explicitly trusted markup instead of evaluating the region.
    ///
    /// ```
    /// let fragment = oxwire::Island::new("results").content(oxblade::Html::new("<b>Ready</b>"));
    /// ```
    pub fn content(mut self, html: oxblade::Html) -> Self {
        self.content = Some(html);
        self
    }

    /// Set a runtime binding that takes precedence over the authored `with` layer.
    ///
    /// ```
    /// let fragment = oxwire::Island::new("results").with("caption", serde_json::json!("Ready"));
    /// ```
    pub fn with(mut self, key: impl Into<String>, value: Value) -> Self {
        self.data.insert(key.into(), value);
        self
    }
}

impl crate::Cx {
    /// Render a mounted island after the current action, without suppressing the root by itself.
    ///
    /// ```
    /// fn refresh(cx: &mut oxwire::Cx) {
    ///     cx.render_island(oxwire::Island::new("results"));
    /// }
    /// ```
    pub fn render_island(&mut self, island: Island) {
        self.island_calls.push(island);
    }

    /// Emit an island stream frame after the current action, before its final update response.
    ///
    /// ```
    /// fn refresh(cx: &mut oxwire::Cx) {
    ///     cx.stream_island(oxwire::Island::new("results"));
    /// }
    /// ```
    pub fn stream_island(&mut self, mut island: Island) {
        island.stream = true;
        self.island_calls.push(island);
    }
}

pub(super) fn consume_load(keys: &SnapshotKeys, memo: &mut Memo, name: &str) -> Result<(), Error> {
    let Some(Value::Array(grants)) = memo.extra.shift_remove(GRANTS) else {
        return Err(Error::Checksum);
    };
    let mut remaining = Vec::new();
    for grant in grants {
        let (target, _) = decode_load(keys, memo, grant.as_str().ok_or(Error::Checksum)?)?;
        if target != name {
            remaining.push(grant);
        }
    }
    if !remaining.is_empty() {
        memo.extra.insert(GRANTS.into(), Value::Array(remaining));
    }
    Ok(())
}

pub(super) fn target(call: &Call, memo: &Memo) -> Option<Island> {
    let target = call.metadata.get("island")?;
    let name = target.get("name")?.as_str()?;
    let mode = match target.get("mode")?.as_str()? {
        "morph" => IslandMode::Morph,
        "append" => IslandMode::Append,
        "prepend" => IslandMode::Prepend,
        _ => return None,
    };
    if !memo
        .islands
        .iter()
        .any(|entry| entry["name"].as_str() == Some(name))
    {
        return None;
    }
    let mut island = Island::new(name).mode(mode);
    island.mount = call.method == "__lazyLoadIsland";
    Some(island)
}

struct Placeholder {
    text: String,
    trusted: bool,
}

fn blade_error(message: &'static str) -> BladeError {
    BladeError::new(ErrorKind::Render, message, None)
}

/// Compiler hooks for inline islands. The precompiler receives opaque markers
/// for protected text, so authored islands inside verbatim stay literal.
pub(super) fn register(
    builder: oxblade_laravel::BladeExtensions,
) -> BladeResult<oxblade_laravel::BladeExtensions> {
    builder
        .region_view(INLINE_VIEW)
        .precompiler_with_registration(REGISTRATION, annotate)
        .directive_fn("oxwireIslandSite", |_, _, cx| {
            crate::page::record_island_site(cx.site().key().to_owned());
            Ok(())
        })?
        .directive_fn("oxwireIslandEmpty", |_, out, cx| {
            if let Some(Some(value)) = cx
                .region_state()
                .and_then(RegionState::get::<Option<Placeholder>>)
            {
                if value.trusted {
                    out.raw(&value.text)?;
                } else {
                    out.escaped(&value.text)?;
                }
                cx.complete_region()?;
            }
            Ok(())
        })?
        .block_directive_fn_lazy("placeholder", "endplaceholder", |_, body, out, cx| {
            match cx
                .region_state()
                .and_then(RegionState::get::<Option<Placeholder>>)
            {
                Some(Some(_)) => {
                    let html = body.render()?;
                    out.raw(html.as_str())?;
                    cx.complete_region()?;
                }
                Some(None) => {}
                None => return Err(blade_error("@placeholder requires an island body")),
            }
            Ok(())
        })?
        .region_fn(
            "island",
            "endisland",
            REGISTRATION.allow_early_completion(),
            inline,
        )
}

fn annotate(source: &str) -> String {
    if !source.contains("@island") {
        return source.to_owned();
    }
    let mut table = DirectiveTable::new();
    for name in ["island", "endisland", "placeholder"] {
        table.register_directive(name, true);
    }
    let mut stack = Vec::new();
    let mut edits = Vec::new();
    for token in lex(FileId::default(), source, &table, LexMode::Template).tokens {
        let TokenKind::Directive(DirectiveName::Custom(name), args) = token.kind else {
            continue;
        };
        match name.as_str() {
            "island" => {
                stack.push((token.span.end as usize, false, args.is_some()));
                edits.push((token.span.start as usize, "@oxwireIslandSite()"));
            }
            "endisland" => {
                if let Some((at, false, parenthesized)) = stack.pop() {
                    let probe = if parenthesized {
                        "@oxwireIslandEmpty()"
                    } else {
                        "()@oxwireIslandEmpty()"
                    };
                    edits.push((at, probe));
                }
            }
            "placeholder" => {
                if let Some((_, has_placeholder, _)) = stack.last_mut() {
                    *has_placeholder = true;
                }
            }
            _ => {}
        }
    }
    edits.sort_by_key(|(at, insertion)| (*at, *insertion == "@oxwireIslandSite()"));
    let mut prepared = String::new();
    let mut cursor = 0;
    for (at, insertion) in edits {
        prepared.push_str(&source[cursor..at]);
        prepared.push_str(insertion);
        cursor = at;
    }
    prepared.push_str(&source[cursor..]);
    prepared
}

#[derive(Default)]
struct Options {
    name: Option<String>,
    lazy: bool,
    defer: bool,
    always: bool,
    skip: bool,
}

fn arguments<'a>(args: DirectiveArgs<'_, 'a>) -> BladeResult<(Options, ValueMap<'a>)> {
    let labels = ["name", "lazy", "defer", "always", "skip", "with"];
    let mut seen = [false; 6];
    let mut positional = 0;
    let mut options = Options::default();
    let mut layer = ValueMap::new();
    for (label, value) in args.iter_labeled() {
        let index = if let Some(label) = label {
            labels.iter().position(|name| *name == label)
        } else {
            let index = positional;
            positional += 1;
            (index < labels.len()).then_some(index)
        };
        let index = index.ok_or_else(|| blade_error("unknown @island argument"))?;
        if std::mem::replace(&mut seen[index], true) {
            return Err(blade_error("duplicate @island argument"));
        }
        match index {
            0 if value.is_null() => {}
            0 => {
                options.name = Some(
                    value
                        .as_str()
                        .ok_or_else(|| blade_error("@island name must be text"))?
                        .to_owned(),
                )
            }
            1..=4 => {
                let enabled = match value {
                    BladeValue::Bool(value) | BladeValue::Json(Value::Bool(value)) => *value,
                    _ if value.is_null() => false,
                    _ => return Err(blade_error("@island flags must be booleans")),
                };
                match index {
                    1 => options.lazy = enabled,
                    2 => options.defer = enabled,
                    3 => options.always = enabled,
                    _ => options.skip = enabled,
                }
            }
            5 => layer = overlay(value)?,
            _ => {}
        }
    }
    Ok((options, layer))
}

fn overlay<'a>(value: &BladeValue<'a>) -> BladeResult<ValueMap<'a>> {
    match value {
        BladeValue::Map(map) => Ok(map.clone()),
        BladeValue::Json(Value::Object(map)) => Ok(map
            .iter()
            .map(|(key, value)| (key.clone(), BladeValue::Json(value)))
            .collect()),
        BladeValue::List(list) if list.is_empty() => Ok(ValueMap::new()),
        _ if value.is_null() => Ok(ValueMap::new()),
        _ => Err(blade_error("@island with must be a view-data map")),
    }
}

fn inline(region: &mut Region<'_, '_>) -> BladeResult<()> {
    if region.mode() == RegionMode::Standalone {
        let Selected(options) = region
            .state()
            .get::<Selected>()
            .ok_or_else(|| blade_error("missing selected @island context"))?;
        let body = body(region, false, options.data.clone())?;
        // Selected rendering enters only the body. The caller wraps it with
        // the authenticated mount's name and wire token.
        return region.out().raw(body.html().as_str().trim_start());
    }
    let Some((token, mounting)) = crate::page::take_island_site()? else {
        return Ok(());
    };
    let (options, _) = arguments(region.eval_caller_args()?.args())?;
    let name = options.name.as_deref().unwrap_or(&token);
    if !valid_name(name) {
        return Err(blade_error("invalid @island name for fragment metadata"));
    }
    if !mounting && !options.always {
        return fragment(region, name, &token, "skip", None);
    }
    let lazy = mounting && !options.skip && (options.lazy || options.defer);
    let placeholder = mounting && (options.skip || lazy);
    if mounting {
        let binding = region.bound_selection().cloned().map(|selection| Binding {
            selection,
            source: crate::page::island_source(),
            lazy,
        });
        crate::page::mount_island(|islands| {
            islands.mounted.push(Mounted {
                name: name.to_owned(),
                token: token.clone(),
                lazy,
                binding,
            });
        })?;
    }
    let body = body(region, placeholder, crate::component::Props::new())?;
    if lazy {
        let attribute = if options.lazy {
            "wire:intersect.once"
        } else {
            "wire:init"
        };
        let html = inject_trigger(body.html().as_str(), attribute);
        write_marker(region, "", name, &token, "morph")?;
        region.out().raw(&html)?;
        write_marker(region, "END", name, &token, "morph")
    } else {
        fragment(region, name, &token, "morph", Some(body))
    }
}

fn body(
    region: &mut Region<'_, '_>,
    placeholder: bool,
    data: crate::component::Props,
) -> BladeResult<oxblade::region::RenderedBody> {
    let mut invocation = crate::component::Props::new();
    if !data.is_empty() {
        invocation.insert("__runtimeWith".into(), Value::Object(data));
    }
    if placeholder {
        invocation.insert("__placeholder".into(), json!(""));
    }
    let scope = crate::page::island_scope(invocation)?;
    region.render_body(scope, |cx| {
        let (_, bindings) = arguments(cx.eval_opener()?.args())?;
        cx.overlay(bindings)?;
        if let Some(runtime) = cx.get("__runtimeWith") {
            cx.overlay(overlay(&runtime)?)?;
        }
        let placeholder = cx
            .get("__placeholder")
            .filter(|value| !value.is_null())
            .map(|value| -> BladeResult<_> {
                Ok(Placeholder {
                    text: value.display()?,
                    trusted: matches!(value, BladeValue::Html(_)),
                })
            })
            .transpose()?;
        cx.set_body_state(RegionState::new(placeholder));
        Ok(())
    })
}

pub(super) fn wrapped(name: &str, token: &str, mode: IslandMode, html: &str) -> String {
    format!(
        "{}{html}{}",
        marker("", name, token, mode.wire()),
        marker("END", name, token, mode.wire())
    )
}

fn fragment(
    region: &mut Region<'_, '_>,
    name: &str,
    token: &str,
    mode: &str,
    body: Option<oxblade::region::RenderedBody>,
) -> BladeResult<()> {
    write_marker(region, "", name, token, mode)?;
    if let Some(body) = body {
        region.out().write_body(body)?;
    }
    write_marker(region, "END", name, token, mode)
}

fn write_marker(
    region: &mut Region<'_, '_>,
    end: &str,
    name: &str,
    token: &str,
    mode: &str,
) -> BladeResult<()> {
    region.out().raw(&marker(end, name, token, mode))
}

fn marker(end: &str, name: &str, token: &str, mode: &str) -> String {
    format!("<!--[if {end}FRAGMENT:type=island|name={name}|token={token}|mode={mode}]><![endif]-->")
}

fn inject_trigger(html: &str, attribute: &str) -> String {
    let attr = format!(" {attribute}=\"__lazyLoadIsland\"");
    let bytes = html.as_bytes();
    for (at, _) in html.match_indices('<') {
        if !bytes.get(at + 1).is_some_and(u8::is_ascii_alphabetic) {
            continue;
        }
        let end = at
            + 2
            + bytes[at + 2..]
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
                .count();
        if bytes
            .get(end)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>')
            || bytes.get(end..end + 2) == Some(b"/>")
        {
            return format!("{}{attr}{}", &html[..end], &html[end..]);
        }
    }
    format!("<span{attr}>{html}</span>")
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | ']' | '|' | '='))
}

fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 128
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(crate) fn sign_load(keys: &SnapshotKeys, memo: &Memo, name: &str, token: &str) -> Result<String, Error> {
    if !valid_name(name) || !valid_token(token) {
        return Err(Error::Snapshot);
    }
    let payload = serde_json::Map::from_iter([
        ("kind".into(), json!(PURPOSE)),
        ("name".into(), json!(name)),
        ("token".into(), json!(token)),
    ]);
    Ok(STANDARD.encode(keys.sign_lazy(&memo.id, &memo.name, &payload)?))
}

pub(crate) fn decode_load(
    keys: &SnapshotKeys,
    memo: &Memo,
    encoded: &str,
) -> Result<(String, String), Error> {
    let bytes = STANDARD.decode(encoded).map_err(|_| Error::Checksum)?;
    let raw = std::str::from_utf8(&bytes).map_err(|_| Error::Checksum)?;
    let mut fields = keys.verify_lazy(raw, &memo.id, &memo.name)?;
    if fields.len() != 3 || fields.shift_remove("kind").as_ref().and_then(Value::as_str) != Some(PURPOSE) {
        return Err(Error::Snapshot);
    }
    match (fields.shift_remove("name"), fields.shift_remove("token")) {
        (Some(Value::String(name)), Some(Value::String(token)))
            if valid_name(&name) && valid_token(&token) =>
        {
            Ok((name, token))
        }
        _ => Err(Error::Snapshot),
    }
}

// The unchanged browser sends only name and mode for __lazyLoadIsland.
// Read grants exclusively from the verified snapshot, never call metadata.
pub(super) fn validate_load<'a>(keys: &SnapshotKeys, memo: &Memo, call: &'a Call) -> Result<&'a str, Error> {
    let CallParams::Positional(params) = &call.params else {
        return Err(Error::Checksum);
    };
    if !params.is_empty() {
        return Err(Error::Checksum);
    }
    let target = call
        .metadata
        .get("island")
        .and_then(Value::as_object)
        .ok_or(Error::Checksum)?;
    let name = target
        .get("name")
        .and_then(Value::as_str)
        .ok_or(Error::Checksum)?;
    if target.len() != 2 || target.get("mode").and_then(Value::as_str) != Some("morph") {
        return Err(Error::Checksum);
    }
    let grants = memo
        .extra
        .get(GRANTS)
        .and_then(Value::as_array)
        .ok_or(Error::Checksum)?;
    let mut matched = false;
    for grant in grants {
        let (granted_name, token) = decode_load(keys, memo, grant.as_str().ok_or(Error::Checksum)?)?;
        matched |= name == granted_name
            && memo.islands.iter().any(|island| {
                island.get("name").and_then(Value::as_str) == Some(name)
                    && island.get("token").and_then(Value::as_str) == Some(&token)
            });
    }
    matched.then_some(name).ok_or(Error::Checksum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_signed_mounted_grant_authorizes_an_island_resume() -> Result<(), Error> {
        let keys = SnapshotKeys::new(&[1; 32], &[])?;
        let mut memo = Memo {
            id: "original".into(),
            name: "panel".into(),
            ..Memo::default()
        };
        let state = Inline {
            mounting: true,
            site: None,
            mounted: vec![
                Mounted {
                    name: "lazy".into(),
                    token: "site-1".into(),
                    lazy: true,
                    binding: None,
                },
                Mounted {
                    name: "eager".into(),
                    token: "site-2".into(),
                    lazy: false,
                    binding: None,
                },
            ],
        };
        state.finish(&mut memo, &keys, &Bindings::default())?;
        let call = |name: &str, mode: &str| Call {
            method: "__lazyLoadIsland".into(),
            params: CallParams::Positional(vec![]),
            metadata: serde_json::Map::from_iter([("island".into(), json!({"name": name, "mode": mode}))]),
        };
        let load = call("lazy", "morph");
        assert!(validate_load(&keys, &memo, &load).is_ok());
        for invalid in [
            call("lazy", "append"),
            call("eager", "morph"),
            call("missing", "morph"),
        ] {
            assert!(validate_load(&keys, &memo, &invalid).is_err());
        }
        let mut copy = memo.clone();
        copy.islands.clear();
        assert!(validate_load(&keys, &copy, &load).is_err());
        let mut copy = memo.clone();
        copy.id = "different-instance".into();
        assert!(validate_load(&keys, &copy, &load).is_err());
        let mut copy = memo.clone();
        copy.name = "different-component".into();
        assert!(validate_load(&keys, &copy, &load).is_err());
        let mut copy = memo.clone();
        copy.extra.insert(GRANTS.into(), json!(["forged"]));
        assert!(validate_load(&keys, &copy, &load).is_err());
        Ok(())
    }

    #[test]
    fn precompiler_keeps_nested_placeholders_local() {
        let result = annotate("@island()@island()@placeholder<p/>@endplaceholder\n@endisland\n@endisland");
        assert_eq!(
            result,
            "@oxwireIslandSite()@island()@oxwireIslandEmpty()@oxwireIslandSite()@island()@placeholder<p/>@endplaceholder\n@endisland\n@endisland"
        );
        assert_eq!(
            annotate("@verbatim@island()x@endisland@endverbatim"),
            "@verbatim@island()x@endisland@endverbatim"
        );
    }
}
