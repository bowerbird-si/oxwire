use std::{collections::BTreeMap, time::Duration};

use laravel::cache;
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
    values: BTreeMap<&'static str, Value>,
    // A cached miss is remembered separately from a computed null value.
    prefetched: BTreeMap<&'static str, Result<Option<Value>>>,
    writes: BTreeMap<String, (Value, u64)>,
}

impl ComputedState {
    pub(crate) fn new(id: String, component: String, specs: Vec<ComputedSpec>) -> Self {
        Self {
            id,
            component,
            specs,
            ..Self::default()
        }
    }

    pub(crate) fn for_replay(&self) -> Self {
        Self {
            id: self.id.clone(),
            component: self.component.clone(),
            specs: self.specs.clone(),
            values: self.values.clone(),
            prefetched: self.prefetched.clone(),
            writes: BTreeMap::new(),
        }
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.specs.iter().any(|spec| spec.name == name)
    }

    fn spec(&self, name: &str) -> Result<ComputedSpec> {
        self.specs
            .iter()
            .find(|spec| spec.name == name)
            .copied()
            .ok_or_else(|| laravel::abort_with(500, "Unknown Oxwire computed property"))
    }

    // Livewire 4.4.11, SupportComputed/BaseComputed.php (MIT).
    fn key(&self, spec: ComputedSpec) -> Option<String> {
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
        if self.values.contains_key(spec.name) || self.prefetched.contains_key(spec.name) {
            return;
        }
        if let Some(key) = self.key(spec) {
            let value = self.writes.get(&key).map(|(value, _)| value.clone());
            let value = match value {
                Some(value) => Ok(Some(value)),
                None => cache::get(&key).await,
            };
            self.prefetched.insert(spec.name, value);
        }
    }

    pub(crate) async fn prefetch(&mut self) {
        for index in 0..self.specs.len() {
            self.prefetch_one(self.specs[index]).await;
        }
    }

    pub(crate) async fn flush(&mut self) -> Result<()> {
        for (key, (value, seconds)) in std::mem::take(&mut self.writes) {
            cache::put(&key, value, Duration::from_secs(seconds)).await?;
        }
        Ok(())
    }

    pub(crate) fn get(
        &mut self,
        spec: ComputedSpec,
        compute: impl FnOnce() -> Result<Value>,
    ) -> Result<Value> {
        if let Some(value) = self.values.get(spec.name) {
            return Ok(value.clone());
        }
        let cached = self
            .key(spec)
            .and_then(|key| self.writes.get(&key).map(|(value, _)| value.clone()));
        let cached = match cached {
            Some(value) => Some(value),
            None => self.prefetched.remove(spec.name).transpose()?.flatten(),
        };
        let value = match cached.filter(|value| !value.is_null()) {
            Some(value) => value,
            None => {
                let value = compute()?;
                if let Some(key) = self.key(spec) {
                    self.writes.insert(key, (value.clone(), spec.seconds));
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
    T::__computed()
        .iter()
        .find(|(spec, _)| spec.name == name)
        .copied()
        .ok_or_else(|| laravel::abort_with(500, "Unknown Oxwire computed property"))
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
