use std::{collections::BTreeMap, time::Duration};

use laravel::cache;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{Component, Cx, Result, component::Instance};

/// Metadata for a generated computed method.
#[derive(Clone, Copy)]
pub struct ComputedSpec {
    /// Livewire's camel-cased property name.
    pub name: &'static str,
    /// Optional explicit storage key.
    pub key: Option<&'static str>,
    /// Scope of storage between requests.
    pub scope: ComputedScope,
    /// Storage lifetime, in seconds.
    pub seconds: u64,
    /// Legacy accessor fallback. A declared computed property takes priority.
    pub legacy: bool,
    /// Expected persisted result type and decoder, absent for request-only values.
    pub decode: Option<PersistedComputed>,
}

/// Type-bound result decoding for a persisted accessor.
#[derive(Clone, Copy)]
pub struct PersistedComputed {
    /// Resolve the concrete result type name.
    pub kind: fn() -> &'static str,
    /// Deserialize and re-project with the declaration's result type.
    pub decode: fn(Value) -> Option<Value>,
}

impl PersistedComputed {
    /// Bind cache persist/restore to the actual return type.
    pub const fn of<T: Serialize + DeserializeOwned>() -> Self {
        Self {
            kind: std::any::type_name::<T>,
            decode: |value| {
                let restored: T = serde_json::from_value(value).ok()?;
                serde_json::to_value(restored).ok()
            },
        }
    }
}

/// How a computed value is shared between requests.
#[derive(Clone, Copy)]
pub enum ComputedScope {
    /// No persistence beyond this request.
    Request,
    /// One key per signed instance ID.
    Instance,
    /// One key per component name, shared across users.
    Component,
}

/// A statically generated synchronous computed callback.
pub type Compute<T> = fn(&T) -> Result<Value>;

#[derive(Default)]
pub(crate) struct ComputedState {
    pub(crate) id: String,
    pub(crate) component: String,
    specs: Vec<ComputedSpec>,
    storage: Option<crate::PersistedKeys>,
    values: BTreeMap<&'static str, Value>,
    // A cached miss is remembered separately from a computed null value.
    prefetched: BTreeMap<&'static str, Result<Option<Value>>>,
    writes: BTreeMap<String, (Value, u64)>,
}

impl ComputedState {
    pub(crate) fn new(
        id: String,
        component: String,
        specs: Vec<ComputedSpec>,
        storage: Option<crate::PersistedKeys>,
    ) -> Self {
        Self {
            id,
            component,
            specs: effective(specs),
            storage,
            ..Self::default()
        }
    }

    pub(crate) fn for_replay(&self) -> Self {
        Self {
            id: self.id.clone(),
            component: self.component.clone(),
            specs: self.specs.clone(),
            storage: self.storage.clone(),
            values: self.values.clone(),
            prefetched: self.prefetched.clone(),
            writes: BTreeMap::new(),
        }
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.spec(name).is_ok()
    }

    fn spec(&self, name: &str) -> Result<ComputedSpec> {
        self.specs
            .iter()
            .find(|spec| spec.name == name || camel_alias(name, spec.name))
            .copied()
            .ok_or_else(|| laravel::abort_with(500, "Unknown Oxwire computed property"))
    }

    // Livewire 4.4.11, SupportComputed/BaseComputed.php (MIT).
    pub(crate) fn key(&self, spec: ComputedSpec) -> Option<String> {
        let scope = match spec.scope {
            ComputedScope::Request => return None,
            ComputedScope::Instance => &self.id,
            ComputedScope::Component => &self.component,
        };
        Some(
            spec.key
                .filter(|key| !key.is_empty() && *key != "0")
                .map_or_else(|| format!("lw_computed.{scope}.{}", spec.name), str::to_owned),
        )
    }

    async fn prefetch_one(&mut self, spec: ComputedSpec) {
        if self.values.get(spec.name).is_some_and(|value| !value.is_null())
            || self.prefetched.contains_key(spec.name)
        {
            return;
        }
        if let Some(key) = self.key(spec) {
            let value = self.read_storage(spec, &key).await;
            self.prefetched.insert(spec.name, value);
        }
    }

    async fn read_storage(&self, spec: ComputedSpec, key: &str) -> Result<Option<Value>> {
        let Some(sealed) = cache::get::<Value>(key).await? else {
            return Ok(None);
        };
        let storage = self.storage.as_ref().ok_or_else(|| laravel::abort(500))?;
        let decode = spec.decode.ok_or_else(|| laravel::abort(500))?;
        let kind = format!("{}:{}:{}", self.component, spec.name, (decode.kind)());
        let Some(value) = storage
            .open("computed", key, &kind, &sealed)
            .and_then(decode.decode)
        else {
            cache::forget(key).await?;
            return Ok(None);
        };
        Ok(Some(value))
    }

    pub(crate) async fn prefetch(&mut self) {
        for index in 0..self.specs.len() {
            self.prefetch_one(self.specs[index]).await;
        }
    }

    pub(crate) async fn flush(&mut self) -> Result<()> {
        for (key, (value, seconds)) in std::mem::take(&mut self.writes) {
            if seconds == 0 {
                cache::forget(&key).await?;
            } else {
                cache::put(&key, value, Duration::from_secs(seconds)).await?;
            }
        }
        Ok(())
    }

    pub(crate) fn get(
        &mut self,
        spec: ComputedSpec,
        compute: impl FnOnce() -> Result<Value>,
    ) -> Result<Value> {
        if let Some(value) = self.values.get(spec.name).filter(|value| !value.is_null()) {
            return Ok(value.clone());
        }
        let cached = self.prefetched.remove(spec.name).transpose()?.flatten();
        let value = match cached.filter(|value| !value.is_null()) {
            Some(value) => value,
            None => {
                let value = compute()?;
                if !value.is_null()
                    && let Some(key) = self.key(spec)
                {
                    let storage = self.storage.as_ref().ok_or_else(|| laravel::abort(500))?;
                    let decode = spec.decode.ok_or_else(|| laravel::abort(500))?;
                    let kind = format!("{}:{}:{}", self.component, spec.name, (decode.kind)());
                    let sealed = storage
                        .seal("computed", &key, &kind, &value)
                        .map_err(crate::component::protocol)?;
                    self.writes.insert(key, (sealed, spec.seconds));
                }
                value
            }
        };
        self.values.insert(spec.name, value.clone());
        Ok(value)
    }

    async fn forget(&mut self, spec: ComputedSpec) -> Result<()> {
        self.values.remove(spec.name);
        self.prefetched.remove(spec.name);
        if let Some(key) = self.key(spec) {
            self.writes.remove(&key);
            cache::forget(&key).await?;
        }
        Ok(())
    }
}

impl Cx {
    /// Read a computed value in an action. It is evaluated once per request,
    /// unless discarded with [`Self::forget_computed`].
    ///
    /// ```
    /// # #[oxwire::component]
    /// # #[derive(serde::Serialize, serde::Deserialize, Default)]
    /// # struct Cart { quantity: u32 }
    /// # #[oxwire::actions]
    /// # impl Cart {
    /// #     #[computed]
    /// #     fn total(&self) -> u32 { self.quantity * 20 }
    /// # }
    /// async fn read(cart: &Cart, cx: &mut oxwire::Cx) -> oxwire::Result<serde_json::Value> {
    ///     cx.computed(cart, "total").await
    /// }
    /// ```
    pub async fn computed<T: Component>(&mut self, state: &T, name: &str) -> Result<Value> {
        let (spec, compute) = computed_method::<T>(name, &self.computed_state)?;
        self.computed_state.prefetch_one(spec).await;
        self.computed_state.get(spec, || compute(state))
    }

    /// Discard a computed result from the request and its configured cache scope.
    ///
    /// ```
    /// async fn clear(cx: &mut oxwire::Cx) -> oxwire::Result<()> {
    ///     cx.forget_computed("total").await
    /// }
    /// ```
    pub async fn forget_computed(&mut self, name: &str) -> Result<()> {
        let spec = self.computed_state.spec(name)?;
        self.computed_state.forget(spec).await
    }
}

fn computed_method<T: Component>(name: &str, state: &ComputedState) -> Result<(ComputedSpec, Compute<T>)> {
    if T::NAME != state.component {
        return Err(laravel::abort_with(
            500,
            "Computed values belong to the current component",
        ));
    }
    let selected = state.spec(name)?;
    T::__computed()
        .iter()
        .find(|(spec, _)| spec.name == selected.name && spec.legacy == selected.legacy)
        .copied()
        .ok_or_else(|| laravel::abort_with(500, "Unknown Oxwire computed property"))
}

fn camel_alias(input: &str, key: &str) -> bool {
    let canonical = input
        .split(['_', '-', ' '])
        .filter(|part| !part.is_empty())
        .enumerate()
        .fold(String::new(), |mut output, (i, part)| {
            if i == 0 {
                output.push_str(part);
            } else {
                let mut chars = part.chars();
                if let Some(ch) = chars.next() {
                    output.extend(ch.to_uppercase());
                }
                output.push_str(chars.as_str());
            }
            output
        });
    canonical == key
}

pub(crate) fn effective(specs: Vec<ComputedSpec>) -> Vec<ComputedSpec> {
    let mut result = Vec::new();
    for spec in specs {
        if spec.legacy
            && result
                .iter()
                .any(|old: &ComputedSpec| old.name == spec.name && !old.legacy)
        {
            continue;
        }
        if !spec.legacy {
            result.retain(|old| !old.legacy || old.name != spec.name);
        }
        result.push(spec);
    }
    result
}

pub(crate) struct RenderValues {
    pub instance: Box<dyn Instance>,
    pub state: ComputedState,
    pub fields: crate::component::Props,
    pub context: crate::component::Props,
    pub error: Option<laravel::Error>,
}

impl RenderValues {
    pub(crate) fn read(&mut self, name: &str) -> Result<Value> {
        let spec = self.state.spec(name)?;
        self.state.get(spec, || self.instance.compute(name))
    }
}
