# Lifecycle

Use lifecycle hooks to initialize state, respond to property writes, and take part in rendering without exposing another browser action.

On the first request Oxwire starts from `Default` and runs
`boot`, applies mount props and calls `mount` if present. A mount may be async and can receive typed
props by parameter name. It does not run again on a normal update.

| Hook | Runs |
| --- | --- |
| `boot`, `booted` | Around initialization on mounts and updates. |
| `mount` | On the first real mount, including a lazy component's resume. |
| `hydrate`, `#[hydrate(field)]` | On updates after restoring state. |
| `updating`, `#[updating(form.title)]` | Before applying a matching browser property write. |
| `updated`, `#[updated(form.title)]` | After the write has been applied. |
| `rendering`, `rendered` | Around the HTML render, when it is not skipped. |
| `dehydrate`, `#[dehydrate(field)]` | Before signing the next snapshot. |
| `exception` | During error handling. Return `Handled` to indicate how to proceed. |

Implement `Hooks` for the general hooks. Define path-specific methods
in the `#[oxwire::actions]` block using the attributes above. For behavior
shared by multiple components, implement `Feature<T>` and register it
in `#[oxwire::component(features(Audit))]`. The lifecycle fixture traces the order.

Hooks are not browser actions. Property hooks run for incoming writes,
not ordinary assignments in an action. Oxwire applies all writes
before running the `updated` hooks, then runs the actions. Use an `#[updated(search)]`
hook to reset pagination after a filter change, as the demo does.

```rust
use oxwire::{Hooks, Paginators, prelude::*};

#[oxwire::component(template = r#"<input wire:model.live="search">"#)]
#[derive(Default, Serialize, Deserialize)]
pub struct CatalogFilter {
    pub search: String,
    pub paginators: Paginators,
}

#[oxwire::actions]
impl CatalogFilter {
    pub fn mount(&mut self, initial: Option<String>) {
        if let Some(term) = initial {
            self.search = term;
        }
    }

    #[updating(search)]
    fn before_search_change(&mut self, #[value] _value: &Value, #[key] _key: Option<&str>) {}

    #[updated(search)]
    fn reset_page(&mut self) {
        self.paginators.reset_page("page");
    }
}

impl Hooks for CatalogFilter {
    fn boot(&mut self, _cx: &mut Cx) -> Result<()> {
        Ok(())
    }
}
```


Use `#[value] value: &serde_json::Value` and `#[key] key: Option<&str>`
on attributed updating or updated methods to read the incoming value and key.
For an `items.0.name` write, `#[updated(items)]` receives `Some("0.name")`
and `#[updated("items.0.name")]` receives `Some("name")`. A write to
`items` itself has no key. The value in both phases belongs to that
particular write, even though updated hooks run after the whole batch.
