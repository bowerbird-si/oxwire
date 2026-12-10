# Actions

Actions are the component methods a browser may call through a wire attribute or the Livewire JavaScript API.

Put actions in a `#[oxwire::actions]` implementation block. Public
methods are exposed unless reserved as hooks or marked for a separate role.
Public event listeners are callable too. Keep internal methods private. A browser can call an
exposed action even if there is no button for it.

Use `wire:click="increment"` for no arguments or
`wire:click="increment_by(2)"` for a positional argument. The update
protocol also carries named arguments, such as named event parameters.
The name must match the Rust parameter. Missing required arguments,
arguments with the wrong type and unexpected arguments fail decoding.
Use `Option<T>` for an optional argument.

Add `#[cx] cx: &mut Cx` to receive the action context instead of a browser
argument. It exposes validation, effects, sessions and extraction from
the update request. Use `#[inject]` to extract a typed argument rather
than decoding it from the browser. Actions can be async and return a
serializable value or a `Result`.

| Action attribute or method | Use |
| --- | --- |
| `#[renderless]` | Skip the HTML render for this action. Its state and other effects still return. |
| `cx.skip_render()` | Skip the render conditionally. |
| `#[json]` | Return call-local JSON results without an HTML effect. The client reads a per-call status on failure. |
| `#[authorize(check)]` | Run an async authorization function taking `&mut Cx` before the action body. A denied ordinary call returns 403. |
| `#[async_action]` | Advertise Livewire's asynchronous action behavior. Rust `async fn` alone does not set this client flag. |
| `#[js]`, `cx.js(...)` | Send a client action or queue a client expression. Use trusted code, not user input. |

```rust
use oxwire::prelude::*;

async fn can_reset(_cx: &mut Cx) -> Result<bool> {
    Ok(true)
}

#[oxwire::component(template = r#"<button wire:click="increment_by(2)">{{ count }}</button>"#)]
#[derive(Default, Serialize, Deserialize)]
pub struct Counter {
    pub count: i32,
}

#[oxwire::actions]
impl Counter {
    pub fn increment_by(&mut self, step: i32) {
        self.count += step;
    }

    #[renderless]
    pub fn record_metric(&mut self, #[cx] cx: &mut Cx) {
        cx.dispatch("counted").with(json!({ "count": self.count }));
    }

    #[json]
    #[authorize(can_reset)]
    pub fn reset_count(&mut self) -> i32 {
        self.count = 0;
        self.count
    }
}
```

The browser handles magic actions such as `$set`, `$toggle`, `$sync`,
`$commit`, `$refresh`, `$parent` and `$dispatch*`. For example,
`wire:click="$refresh"` requests a new render without a user action.
These names do not give the client access to private Rust methods or
locked properties.

## Bind a model argument

Declare an action parameter as `Model<T>` (or `Option<Model<T>>`) to resolve
a browser-supplied key using that model's `WireModel` loader. For example,
`wire:click="delete(42)"` passes the key for `Model<Post>`. Named arguments
also work. A key with no matching row returns 404 before the action runs.
`Option<Model<T>>` accepts a missing or null argument, but a supplied key
must still resolve. A `#[json]` action reports a missing row as a call-local
404 instead of failing the whole request.

**Loading is not authorization.** A browser can supply any key, including
a key for someone else's record (IDOR). Authorize the current user against
the loaded record before reading or mutating it on their behalf. The
[model action fixture](../crates/oxwire/tests/request_followups.rs) shows
a `delete` action that loads a post, checks its owner with
`cx.authorize`, and only then deletes it.

Model parameters use the declared `WireModel::Key` and loader, not the
snapshot's model metadata or the page route's binding key. The browser
cannot select a model type. Service dependencies still use `#[inject]`.
Arguments that live across a model load must be `Send`. Ordinary
synchronous actions can still consume thread-local values without awaiting.

Action binding calls `WireModel::load_many`, even for one key. The default
implementation calls `load` for each key. The framework model derive uses
a primary-key `find_many` query, not your route model resolver. If tenancy
or soft deletion limits which records are visible, enforce those rules
in the loader. If you override `load_many`, apply the same filters there
even if `load` already applies them. Use trusted server-side tenant state
resolved for the update, not an action argument as the scope.

For example, a batched loader for tenant-owned posts should select only
rows whose primary key is in the supplied set, whose tenant matches the
current verified tenant and whose deletion timestamp is null. Return only
the rows that satisfy all three conditions. The same loader also restores
model properties, so use a separate `WireModel` type if those lookups
need a different visibility policy.

Prefer Laravel's native 404 behavior for a scoped-out record. If the
loader returns a record and a policy then denies the action with 403,
the caller can distinguish that record from a missing key (404). Return
403 for a record the caller is allowed to know about but not allowed to
act on.

See [security](security.md) before taking an ID or invoking a protected
operation from a client action. The action-effects example in the
repository shows `#[json]`, `#[renderless]` and `#[authorize]` together.
