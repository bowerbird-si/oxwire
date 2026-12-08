//! Livewire island regions, wire markers and authenticated mount bindings.
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use oxblade::{
    ast::DirectiveName,
    error::{Error as BladeError, ErrorKind, Result as BladeResult},
    extend::DirectiveArgs,
    lexer::{DirectiveTable, Mode as LexMode, TokenKind, lex},
    region::{Region, RegionMode, RegionSelection, RegionState, Registration, SelectionDescriptor},
    span::FileId,
    value::{Value as BladeValue, ValueMap},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{Call, CallParams, Error, Memo, SnapshotKeys};

pub(super) const INLINE_VIEW: &str = "oxwire-inline::component";
const MAX_DESCRIPTOR_BYTES: usize = 16 * 1024;
const DESCRIPTORS: &str = "oxwireIslandDescriptors";
const BINDINGS: &str = "oxwireIslandBindingIds";
const PARENTS: &str = "oxwireIslandParents";
const GRANTS: &str = "oxwireIslandLoads";
const PURPOSE: &str = "island-load";
const REGISTRATION: Registration = Registration::new("oxwire.island", "1");

#[derive(Default)]
pub(super) struct Inline {
    pub(super) mounting: bool,
    pub(super) component_id: String,
    pub(super) site: Option<String>,
    pub(super) child_scope: String,
    pub(super) parents: Vec<String>,
    visits: HashMap<(String, String), u32>,
    pub(super) known: Arc<HashMap<String, String>>,
    pub(super) skipped: BTreeSet<String>,
    mounted: Vec<Mounted>,
}

impl Inline {
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn staged_pin_for_test(&self) -> Option<std::sync::Weak<Binding>> {
        self.mounted
            .first()
            .map(|mounted| Arc::downgrade(&mounted.binding))
    }

    pub(super) fn visited(memo: &Memo) -> Result<Arc<HashMap<String, String>>, Error> {
        // Consuming a grant removes it, but never removes the visited entry.
        memo.islands
            .iter()
            .map(|occurrence| {
                let token = occurrence["token"].as_str().ok_or(Error::Snapshot)?;
                let name = occurrence["name"].as_str().ok_or(Error::Snapshot)?;
                Ok((token.to_owned(), name.to_owned()))
            })
            .collect::<Result<HashMap<_, _>, _>>()
            .map(Arc::new)
    }

    fn visit(&mut self, site: &str) -> (String, String) {
        let parent = self.child_scope.rsplit('.').next().unwrap_or_default();
        let visit = self
            .visits
            .entry((parent.to_owned(), site.to_owned()))
            .or_default();
        let digest = hex::encode(Sha256::digest(format!(
            "{}:{parent}:{site}:{visit}",
            self.component_id
        )));
        *visit += 1;
        // The site prefix commits to the source revision and preserves the
        // default name shared by visits. The suffix addresses one DOM range.
        let token = format!("{site}-{}", &digest[..32]);
        let scope = if self.child_scope.is_empty() {
            token.clone()
        } else {
            format!("{}.{token}", self.child_scope)
        };
        (token, scope)
    }
}

struct Mounted {
    name: String,
    token: String,
    id: String,
    binding: Arc<Binding>,
    descriptor: String,
}

pub(super) struct Binding {
    pub selection: RegionSelection,
    site: String,
    pub source: Option<Arc<str>>,
    pub child_scope: String,
    pub parents: Vec<String>,
    pending: Option<AtomicBool>,
}

/// Engine selections pinned for the whole bundle, independently of eviction.
#[derive(Default)]
pub(crate) struct Resolved {
    bindings: HashMap<String, Arc<Binding>>,
    claims: BTreeSet<String>,
    targets: BTreeSet<String>,
    claimed: BTreeSet<String>,
}

impl Resolved {
    fn pin(&mut self, id: String, binding: Arc<Binding>) -> &Binding {
        self.bindings.entry(id).or_insert(binding)
    }

    // A trusted request hook may rewrite the envelope. Keep our own claims
    // and pins, but recompute the candidates and claims for the new envelope.
    pub(super) fn reset_intent(&mut self) {
        self.claims.clear();
        self.targets.clear();
    }

    pub(super) fn commit_claims(&mut self, loads: &HashMap<String, BTreeSet<String>>) {
        // Later components keep their reservations until they reach dispatch.
        for id in loads.values().flatten().filter(|id| self.claims.contains(*id)) {
            self.claimed.remove(id);
        }
    }

    pub(super) fn remove_claimed_grants(
        &self,
        keys: &SnapshotKeys,
        memo: &mut Memo,
        loads: &HashMap<String, BTreeSet<String>>,
    ) -> Result<(), Error> {
        if !loads.values().flatten().any(|id| self.claims.contains(id)) {
            return Ok(());
        }
        let Some(Value::Array(grants)) = memo.extra.shift_remove(GRANTS) else {
            return Err(Error::Checksum);
        };
        let mut remaining = Vec::new();
        for grant in grants {
            let target = decode_load(keys, memo, grant.as_str().ok_or(Error::Checksum)?)?;
            if !self.claims.contains(&target.id) {
                remaining.push(grant);
            }
        }
        if !remaining.is_empty() {
            memo.extra.insert(GRANTS.into(), Value::Array(remaining));
        }
        Ok(())
    }

    pub(super) fn targets(&self) -> impl Iterator<Item = &Binding> {
        self.targets.iter().map(|id| self.bindings[id].as_ref())
    }

    pub(super) fn get(&self, id: &str) -> Result<Arc<Binding>, Error> {
        self.bindings.get(id).cloned().ok_or(Error::Snapshot)
    }
}

impl Drop for Resolved {
    fn drop(&mut self) {
        // A denied guard or rejected rewrite did not consume the grant.
        for id in &self.claimed {
            if let Some(flag) = &self.bindings[id].pending {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }
}

pub(super) fn binding_id(memo: &Memo, index: usize) -> Result<&str, Error> {
    memo.extra
        .get(BINDINGS)
        .and_then(|ids| ids.get(index))
        .and_then(Value::as_str)
        .filter(|id| valid_id(id))
        .ok_or(Error::Snapshot)
}

#[derive(Default)]
pub(super) struct Bindings(Mutex<BindingCache>);

#[derive(Default)]
struct BindingCache {
    entries: HashMap<String, Arc<Binding>>,
    order: VecDeque<String>,
    bytes: usize,
    retired_loads: HashSet<String>,
    load_history_full: bool,
}

impl BindingCache {
    fn retire(&mut self, id: String, binding: &Binding) {
        self.bytes -= binding.source.as_ref().map_or(0, |source| source.len());
        // A descriptor restores the selection, not the right to spend a
        // locally evicted grant again. Bounds are fail closed for cache misses.
        if binding.pending.is_some() {
            if self.retired_loads.len() < 16_384 {
                self.retired_loads.insert(id);
            } else {
                self.load_history_full = true;
            }
        }
    }
}

impl Bindings {
    fn remember(&self, id: String, binding: Arc<Binding>, reopening: bool) -> Result<Arc<Binding>, Error> {
        // Selections are engine-local. Bound the mount registry even when clients
        // discard their pages without ever issuing another request.
        const MAX_ENTRIES: usize = 16_384;
        const MAX_BYTES: usize = 16 * 1024 * 1024;
        let size = binding.source.as_ref().map_or(0, |source| source.len());
        if size > MAX_BYTES {
            return Err(Error::Limit);
        }
        let mut cache = self.0.lock().map_err(|_| Error::Dehydrate)?;
        if let Some(binding) = cache.entries.get(&id) {
            return Ok(binding.clone());
        }
        while cache.entries.len() >= MAX_ENTRIES || cache.bytes + size > MAX_BYTES {
            if let Some(id) = cache.order.pop_front()
                && let Some(old) = cache.entries.remove(&id)
            {
                cache.retire(id, &old);
            }
        }
        if reopening
            && (cache.load_history_full || cache.retired_loads.contains(&id))
            && let Some(flag) = &binding.pending
        {
            flag.store(false, Ordering::Relaxed);
        }
        cache.entries.insert(id.clone(), binding.clone());
        cache.order.push_back(id);
        cache.bytes += size;
        Ok(binding)
    }

    pub(super) fn preflight(
        &self,
        resolved: &mut Resolved,
        keys: &SnapshotKeys,
        snapshot: &crate::VerifiedSnapshot,
        calls: &[Call],
        reopen: impl Fn(&SelectionDescriptor) -> laravel::Result<(RegionSelection, Option<Arc<str>>)>,
    ) -> laravel::Result<HashMap<String, BTreeSet<String>>> {
        let memo = snapshot.memo();
        // Hooks and features can choose a target even in a property-only
        // update. Pin all signed occurrences before any of them run.
        if !memo.islands.is_empty() {
            self.pin_snapshot(resolved, keys, memo, reopen)?;
        }

        let mut loads = HashMap::<_, BTreeSet<_>>::new();
        let mut claims = BTreeSet::new();
        for call in calls.iter().filter(|call| call.method == "__lazyLoadIsland") {
            let name = load_target(call).map_err(crate::component::protocol)?;
            if !loads.contains_key(name) {
                let ids = validate_load(keys, memo, name, resolved).map_err(crate::component::protocol)?;
                if call.metadata.get("renderless") != Some(&Value::Bool(true)) {
                    claims.extend(ids.iter().cloned());
                }
                loads.insert(name.to_owned(), ids);
            } else if call.metadata.get("renderless") != Some(&Value::Bool(true)) {
                claims.extend(loads[name].iter().cloned());
            }
        }
        resolved.claims.extend(claims);
        Ok(loads)
    }

    fn pin_snapshot(
        &self,
        resolved: &mut Resolved,
        keys: &SnapshotKeys,
        memo: &Memo,
        reopen: impl Fn(&SelectionDescriptor) -> laravel::Result<(RegionSelection, Option<Arc<str>>)>,
    ) -> laravel::Result<()> {
        let parents = signed_array(memo, PARENTS)?;
        let descriptors = signed_array(memo, DESCRIPTORS)?;
        let mut grants = None;
        for (index, occurrence) in memo.islands.iter().enumerate() {
            let id = binding_id(memo, index).map_err(crate::component::protocol)?;
            let token = occurrence["token"]
                .as_str()
                .filter(|token| valid_token(token))
                .ok_or_else(stale)?;
            let name = occurrence["name"].as_str().ok_or_else(stale)?;
            let chain = parents[index].as_array().ok_or_else(stale)?;
            let cached = if let Some(binding) = resolved.bindings.get(id) {
                Some(binding.clone())
            } else {
                self.0
                    .lock()
                    .map_err(|_| crate::component::protocol(Error::Dehydrate))?
                    .entries
                    .get(id)
                    .cloned()
            };
            let binding = if let Some(binding) = cached {
                binding
            } else {
                let parents = chain
                    .iter()
                    .map(|value| {
                        value
                            .as_str()
                            .filter(|id| valid_id(id))
                            .map(str::to_owned)
                            .ok_or_else(stale)
                    })
                    .collect::<laravel::Result<Vec<_>>>()?;
                let child_scope = if let Some(parent_id) = parents.last() {
                    let parent = resolved.get(parent_id).map_err(crate::component::protocol)?;
                    if parent.parents != parents[..parents.len() - 1] {
                        return Err(stale());
                    }
                    format!("{}.{token}", parent.child_scope)
                } else {
                    token.to_owned()
                };
                if grants.is_none() {
                    grants = Some(signed_grants(keys, memo).map_err(crate::component::protocol)?);
                }
                let site = token.split_once('-').ok_or_else(stale)?.0.to_owned();
                let pending = grants
                    .as_ref()
                    .and_then(|grants| grants.get(id))
                    .map(|grant| {
                        if grant.parents != parents
                            || grant.site != site
                            || grant.token != token
                            || grant.name != name
                        {
                            return Err(stale());
                        }
                        Ok(AtomicBool::new(true))
                    })
                    .transpose()?;
                let descriptor = decode_descriptor(&descriptors[index])?;
                let (selection, source) = reopen(&descriptor)?;
                let binding = Arc::new(Binding {
                    selection,
                    site,
                    source,
                    child_scope,
                    parents,
                    pending,
                });
                self.remember(id.to_owned(), binding, true)
                    .map_err(crate::component::protocol)?
            };
            if binding.child_scope.rsplit('.').next() != Some(token)
                || !chain
                    .iter()
                    .map(Value::as_str)
                    .eq(binding.parents.iter().map(|id| Some(id.as_str())))
            {
                return Err(stale());
            }
            resolved.pin(id.to_owned(), binding);
            resolved.targets.insert(id.to_owned());
        }
        Ok(())
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn clear_for_test(&self) {
        let mut cache = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.order.clear();
        for (id, binding) in std::mem::take(&mut cache.entries) {
            cache.retire(id, &binding);
        }
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn pins_for_test(&self) -> Vec<std::sync::Weak<Binding>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .values()
            .map(Arc::downgrade)
            .collect()
    }

    pub(super) fn reserve_loads(&self, resolved: &mut Resolved) -> Result<(), Error> {
        if resolved.claims.is_empty() {
            return Ok(());
        }
        // Check the whole bundle before claiming any occurrence. The lock also
        // serializes claims made through pins whose cache entries were evicted.
        let _cache = self.0.lock().map_err(|_| Error::Dehydrate)?;
        let pending = resolved
            .claims
            .difference(&resolved.claimed)
            .map(|id| resolved.bindings[id].pending.as_ref().ok_or(Error::Checksum))
            .collect::<Result<Vec<_>, _>>()?;
        if pending.iter().any(|flag| !flag.load(Ordering::Relaxed)) {
            return Err(Error::Checksum);
        }
        for flag in pending {
            flag.store(false, Ordering::Relaxed);
        }
        resolved.claimed.extend(resolved.claims.iter().cloned());
        Ok(())
    }
}

fn stale() -> laravel::Error {
    crate::component::protocol(Error::Snapshot)
}

fn signed_array<'a>(memo: &'a Memo, key: &str) -> laravel::Result<&'a [Value]> {
    memo.extra
        .get(key)
        .and_then(Value::as_array)
        .filter(|entries| entries.len() == memo.islands.len())
        .map(Vec::as_slice)
        .ok_or_else(stale)
}

fn decode_descriptor(value: &Value) -> laravel::Result<SelectionDescriptor> {
    let encoded = value
        .as_str()
        .filter(|encoded| encoded.len() <= MAX_DESCRIPTOR_BYTES.div_ceil(3) * 4)
        .ok_or_else(stale)?;
    let bytes = STANDARD.decode(encoded).map_err(|_| stale())?;
    if bytes.len() > MAX_DESCRIPTOR_BYTES {
        return Err(stale());
    }
    SelectionDescriptor::from_trusted_bytes(&bytes).ok_or_else(stale)
}

fn signed_grants(keys: &SnapshotKeys, memo: &Memo) -> Result<HashMap<String, Grant>, Error> {
    let mut grants = HashMap::new();
    if let Some(value) = memo.extra.get(GRANTS) {
        for encoded in value.as_array().ok_or(Error::Checksum)? {
            let grant = decode_load(keys, memo, encoded.as_str().ok_or(Error::Checksum)?)?;
            if grants.insert(grant.id.clone(), grant).is_some() {
                return Err(Error::Checksum);
            }
        }
    }
    Ok(grants)
}

impl Inline {
    pub(super) fn finish(
        self,
        memo: &mut Memo,
        keys: &SnapshotKeys,
        bindings: &Bindings,
        mut resolved: Option<&mut Resolved>,
    ) -> Result<(), Error> {
        if self.mounted.is_empty() {
            return Ok(());
        }
        let mut ids = memo
            .extra
            .shift_remove(BINDINGS)
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let mut descriptors = memo
            .extra
            .shift_remove(DESCRIPTORS)
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let mut parents = memo
            .extra
            .shift_remove(PARENTS)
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
            id,
            binding,
            descriptor,
        } in self.mounted
        {
            if binding.pending.is_some() {
                grants.push(Value::String(sign_load(
                    keys,
                    memo,
                    &Grant {
                        name: name.clone(),
                        token: token.clone(),
                        id: id.clone(),
                        parents: binding.parents.clone(),
                        site: binding.site.clone(),
                    },
                )?));
            }
            memo.islands.push(json!({ "name": name, "token": token }));
            parents.push(json!(binding.parents));
            let binding = bindings.remember(id.clone(), binding, false)?;
            if let Some(resolved) = resolved.as_deref_mut() {
                resolved.pin(id.clone(), binding);
            }
            ids.push(Value::String(id));
            descriptors.push(Value::String(descriptor));
        }
        memo.extra
            .insert(DESCRIPTORS.to_owned(), Value::Array(descriptors));
        memo.extra.insert(BINDINGS.to_owned(), Value::Array(ids));
        memo.extra.insert(PARENTS.to_owned(), Value::Array(parents));
        if !grants.is_empty() {
            memo.extra.insert(GRANTS.to_owned(), Value::Array(grants));
        }
        Ok(())
    }
}

pub(super) struct Selected(pub Island);

/// How an island response changes its current DOM range.
///
/// ```
/// use oxwire::{Island, IslandMode};
/// let incoming = Island::new("activity").mode(IslandMode::Append);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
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
    pub(super) mounts: BTreeSet<String>,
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
            mounts: BTreeSet::new(),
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
    /// Render a mounted island after the current action or update render hook, without suppressing the root.
    ///
    /// ```
    /// fn refresh(cx: &mut oxwire::Cx) {
    ///     cx.render_island(oxwire::Island::new("results"));
    /// }
    /// ```
    pub fn render_island(&mut self, island: Island) {
        self.island_calls.push(island);
    }

    /// Emit an island stream frame after the current action or update render hook, before the final response.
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

fn target_name_mode(call: &Call) -> Option<(&str, IslandMode)> {
    let target = call.metadata.get("island")?;
    let name = target.get("name")?.as_str()?;
    let mode = match target.get("mode")?.as_str()? {
        "morph" => IslandMode::Morph,
        "append" => IslandMode::Append,
        "prepend" => IslandMode::Prepend,
        _ => return None,
    };
    Some((name, mode))
}

pub(super) fn target(call: &Call, memo: &Memo) -> Option<Island> {
    let (name, mode) = target_name_mode(call)?;
    memo.islands
        .iter()
        .any(|entry| entry["name"].as_str() == Some(name))
        .then(|| Island::new(name).mode(mode))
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
        return body.write(region);
    }
    let Some((site, mounting)) = crate::page::take_island_site()? else {
        return Ok(());
    };
    let (options, _) = arguments(region.eval_caller_args()?.args())?;
    // A skipped visit still occupies its position at this declaration site.
    let (token, scope, known) = crate::page::with_islands(|islands| {
        let (token, scope) = islands.visit(&site);
        let known = islands.known.get(&token).cloned();
        (token, scope, known)
    })?;
    let name = known.as_deref().or(options.name.as_deref()).unwrap_or(&site);
    if !valid_name(name) {
        return Err(blade_error("invalid @island name for fragment metadata"));
    }
    let fresh = mounting && known.is_none();
    // A resumed parent must preserve a previously visited prefix range,
    // even if that declaration would run on an ordinary always update.
    if !fresh && (mounting || !options.always) {
        crate::page::with_islands(|islands| islands.skipped.insert(scope))?;
        return fragment(region, name, &token, "skip", None);
    }
    let lazy = fresh && !options.skip && (options.lazy || options.defer);
    let placeholder = fresh && (options.skip || lazy);
    let id = if fresh {
        let selection = region
            .bound_selection()
            .cloned()
            .ok_or_else(|| blade_error("mounting @island requires a registered defining Blade view"))?;
        let descriptor = selection
            .descriptor()
            .ok_or_else(|| blade_error("mounting @island requires a bound selection descriptor"))?
            .to_bytes();
        if descriptor.len() > MAX_DESCRIPTOR_BYTES {
            return Err(blade_error("Oxwire island selection descriptor exceeds 16 KiB"));
        }
        let descriptor = STANDARD.encode(descriptor);
        let source = crate::page::island_source();
        let id = crate::page::random_id(32);
        crate::page::with_islands(|islands| {
            islands.mounted.push(Mounted {
                name: name.to_owned(),
                token: token.clone(),
                id: id.clone(),
                descriptor,
                binding: Arc::new(Binding {
                    selection,
                    site: site.clone(),
                    source,
                    child_scope: scope.clone(),
                    parents: islands.parents.clone(),
                    pending: lazy.then(|| AtomicBool::new(true)),
                }),
            });
        })?;
        Some(id)
    } else {
        None
    };
    let previous = crate::page::with_islands(|islands| {
        if let Some(id) = &id {
            islands.parents.push(id.clone());
        }
        std::mem::replace(&mut islands.child_scope, scope)
    })?;
    let rendered = body(region, placeholder, crate::component::Props::new());
    crate::page::with_islands(|islands| {
        islands.child_scope = previous;
        if id.is_some() {
            islands.parents.pop();
        }
    })?;
    let body = rendered?;
    if lazy {
        let attribute = if options.lazy {
            "wire:intersect.once"
        } else {
            "wire:init"
        };
        let budget = blade_budget(region)?;
        let body = match body {
            IslandBody::Marked(body) => body,
            IslandBody::Clean(body) => {
                let mut writer = oxblade::extend::MarkedResponse::new(budget);
                writer.write_html(body.html())?;
                writer.into_marked_html()
            }
        };
        let body = inject_trigger(body, attribute, budget)?;
        write_marker(region, "", name, &token, "morph")?;
        region.out().write_marked(body)?;
        write_marker(region, "END", name, &token, "morph")
    } else {
        fragment(region, name, &token, "morph", Some(body))
    }
}

fn body(
    region: &mut Region<'_, '_>,
    placeholder: bool,
    data: crate::component::Props,
) -> BladeResult<IslandBody> {
    let mut invocation = crate::component::Props::new();
    if !data.is_empty() {
        invocation.insert("__runtimeWith".into(), Value::Object(data));
    }
    if placeholder {
        invocation.insert("__placeholder".into(), json!(""));
    }
    let budget = blade_budget(region)?;
    let marked = region
        .request()
        .extension::<oxblade::extend::StructuralRender>()
        .is_some_and(oxblade::extend::StructuralRender::__adapter_writes_markers);
    let scope = crate::page::island_scope(invocation, budget)?;
    let prologue = |cx: &mut oxblade::region::RegionPrologue<'_, '_>| {
        let (_, bindings) = arguments(cx.eval_opener()?.args())?;
        cx.overlay(bindings)?;
        if let Some(runtime @ (BladeValue::Map(_) | BladeValue::Json(Value::Object(_)))) =
            cx.get("__runtimeWith")
        {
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
    };
    if marked {
        region.render_body_marked(scope, prologue).map(IslandBody::Marked)
    } else {
        region.render_body(scope, prologue).map(IslandBody::Clean)
    }
}

enum IslandBody {
    Clean(oxblade::region::RenderedBody),
    Marked(oxblade::MarkedHtml),
}

impl IslandBody {
    fn write(self, region: &mut Region<'_, '_>) -> BladeResult<()> {
        match self {
            Self::Clean(body) => region.out().write_body(body),
            Self::Marked(body) => region.out().write_marked(body),
        }
    }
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
    body: Option<IslandBody>,
) -> BladeResult<()> {
    write_marker(region, "", name, token, mode)?;
    if let Some(body) = body {
        body.write(region)?;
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

fn blade_budget<'a>(region: &'a Region<'_, '_>) -> BladeResult<&'a oxblade::engine::RenderBudget> {
    region
        .request()
        .budget
        .as_ref()
        .ok_or_else(|| blade_error("missing island render budget"))
}

fn inject_trigger(
    body: oxblade::MarkedHtml,
    attribute: &str,
    budget: &oxblade::engine::RenderBudget,
) -> BladeResult<oxblade::MarkedHtml> {
    use oxblade::{extend::MarkedResponse, shape::Html};
    let html = body.html().as_str();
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
            return body.with_html_inserted(end, &Html::new(attr), budget);
        }
    }
    let mut wrapped = MarkedResponse::new(budget);
    wrapped.write_html(&Html::new(format!("<span{attr}>")))?;
    wrapped.write_marked(body)?;
    wrapped.write_html(&Html::new("</span>"))?;
    Ok(wrapped.into_marked_html())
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

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grant {
    pub name: String,
    pub token: String,
    pub id: String,
    pub parents: Vec<String>,
    pub site: String,
}

pub(crate) fn sign_load(keys: &SnapshotKeys, memo: &Memo, grant: &Grant) -> Result<String, Error> {
    if !grant.valid() {
        return Err(Error::Snapshot);
    }
    let Value::Object(mut payload) = serde_json::to_value(grant).map_err(|_| Error::Snapshot)? else {
        return Err(Error::Snapshot);
    };
    payload.insert("kind".into(), json!(PURPOSE));
    Ok(STANDARD.encode(keys.sign_lazy(&memo.id, &memo.name, &payload)?))
}

impl Grant {
    fn valid(&self) -> bool {
        valid_name(&self.name)
            && valid_token(&self.token)
            && self.site.len() == 64
            && self
                .site
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            && self
                .token
                .split_once('-')
                .is_some_and(|(site, _)| site == self.site)
            && valid_id(&self.id)
            && self.parents.iter().all(|id| valid_id(id) && id != &self.id)
    }
}

pub(crate) fn decode_load(keys: &SnapshotKeys, memo: &Memo, encoded: &str) -> Result<Grant, Error> {
    let bytes = STANDARD.decode(encoded).map_err(|_| Error::Checksum)?;
    let raw = std::str::from_utf8(&bytes).map_err(|_| Error::Checksum)?;
    let mut fields = keys.verify_lazy(raw, &memo.id, &memo.name)?;
    if fields.shift_remove("kind").as_ref().and_then(Value::as_str) != Some(PURPOSE) {
        return Err(Error::Snapshot);
    }
    let grant: Grant = serde_json::from_value(Value::Object(fields)).map_err(|_| Error::Snapshot)?;
    grant.valid().then_some(grant).ok_or(Error::Snapshot)
}

// The unchanged browser sends only name and mode for __lazyLoadIsland.
// Read grants exclusively from the verified snapshot, never call metadata.
fn load_target(call: &Call) -> Result<&str, Error> {
    if !matches!(&call.params, CallParams::Positional(params) if params.is_empty()) {
        return Err(Error::Checksum);
    }
    let target = call
        .metadata
        .get("island")
        .and_then(Value::as_object)
        .ok_or(Error::Checksum)?;
    if target.len() != 2 || target.get("mode").and_then(Value::as_str) != Some("morph") {
        return Err(Error::Checksum);
    }
    target.get("name").and_then(Value::as_str).ok_or(Error::Checksum)
}

fn validate_load(
    keys: &SnapshotKeys,
    memo: &Memo,
    name: &str,
    resolved: &Resolved,
) -> Result<BTreeSet<String>, Error> {
    let grants = memo
        .extra
        .get(GRANTS)
        .and_then(Value::as_array)
        .ok_or(Error::Checksum)?;
    let mut matched = BTreeSet::new();
    for grant in grants {
        let grant = decode_load(keys, memo, grant.as_str().ok_or(Error::Checksum)?)?;
        if grant.name != name {
            continue;
        }
        let belongs = memo.islands.iter().enumerate().any(|(index, occurrence)| {
            binding_id(memo, index).ok() == Some(grant.id.as_str())
                && occurrence["name"].as_str() == Some(name)
                && occurrence["token"].as_str() == Some(&grant.token)
        });
        let binding = resolved.get(&grant.id)?;
        if !belongs
            || grant.parents != binding.parents
            || grant.site != binding.site
            || (!resolved.claimed.contains(&grant.id)
                && !binding
                    .pending
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Relaxed)))
            || !matched.insert(grant.id)
        {
            return Err(Error::Checksum);
        }
    }
    if matched.is_empty() {
        Err(Error::Checksum)
    } else {
        Ok(matched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_round_trip_binds_the_occurrence_chain_and_component() -> Result<(), Error> {
        let keys = SnapshotKeys::new(&[1; 32], &[])?;
        let mut memo = Memo {
            id: "original".into(),
            name: "panel".into(),
            ..Memo::default()
        };
        let grant = Grant {
            name: "lazy".into(),
            token: format!("{}-1", "f".repeat(64)),
            site: "f".repeat(64),
            id: "a".repeat(32),
            parents: vec!["b".repeat(32), "c".repeat(32)],
        };
        let encoded = sign_load(&keys, &memo, &grant)?;
        assert_eq!(decode_load(&keys, &memo, &encoded)?, grant);
        assert!(decode_load(&keys, &memo, "forged").is_err());
        memo.id = "different-instance".into();
        assert!(decode_load(&keys, &memo, &encoded).is_err());
        memo.id = "original".into();
        memo.name = "different-component".into();
        assert!(decode_load(&keys, &memo, &encoded).is_err());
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
