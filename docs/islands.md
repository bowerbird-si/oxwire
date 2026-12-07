# Islands

An island is a named part of an Oxwire component view that can be preserved when the component around it re-renders.

```blade
<div>
    <p>{{ title }}</p>

    @island(name: 'summary')
        <p>{{ summary }}</p>
    @endisland
</div>
```

On mount, Oxwire renders the island in place. On ordinary component updates,
the browser preserves the island's existing contents. Set `always: true` to
render it again on every component update. An island can contain other islands.

An island body sees the component's state and view data, not locals from the
surrounding template. Pass additional view data with
`@island(name: 'summary', with: {heading: 'Latest results'})`. This data
overrides bindings with the same names in the body. If you omit the name,
Oxwire uses the declaration's opaque token. Don't build application logic
around its value.

## Placeholders and selected updates

`skip: true` mounts just the content in a `@placeholder … @endplaceholder`
block. Without a placeholder block, the island starts empty. Normally the
placeholder block is not evaluated.

Use `lazy: true` to load on intersection or `defer: true` to load on
initialization. `skip` takes precedence over both, and `lazy` takes precedence
over `defer`. The client sends the island's name, and the server checks its
mount grant before rendering. Each occurrence can redeem its grant once per
worker. A different worker or a restarted worker can still accept the grant
from the older signed snapshot. See [idempotency across workers](#view-registration-and-worker-restarts).

## Target an island

Actions and polls originating inside an island update that island. Target
it from outside with `wire:island="summary"`, or use
`wire:island.append="summary"` or `wire:island.prepend="summary"` to insert
the next render without replacing existing content.

From an Oxwire action, request a fragment with `Cx::render_island` or send
it in a stream with `Cx::stream_island`:

```rust
use oxwire::{Cx, Island, IslandMode};

fn publish(cx: &mut Cx) {
    cx.skip_render();
    cx.stream_island(Island::new("summary").mode(IslandMode::Append));
}
```

Server-requested fragments render after the action returns. Pass
`.with("heading", serde_json::json!("Latest results"))` for runtime data
or `.content(oxblade::Html::new("…"))` to supply trusted markup and bypass
the Blade body. Supplied markup does not change preflight, which runs before
the action chooses how to render its fragment.

## View registration and worker restarts

Oxwire registers declared component views and its inline-template view for
selected rendering. If an island is defined in a partial, Blade component
view, or runtime-selected named view, also register that defining loader key
with `BladeEngine::extend(|builder| builder.region_view("reports.summary"))`.
Use the directly registered Blade engine from `BladeServiceProvider`.
An island without a registered defining view fails at mount, before a trigger
can reach the browser.

Oxwire checks and pins every island listed in each signed snapshot before
component code runs. On a fresh worker it can reopen registered views and
static component templates without first rendering a page. An edited or
missing defining view returns HTTP 419, even when the update does not name
an island. Reload the page to mount it again.

Use a named view for runtime-selected templates that must resume on another
worker. If an island is defined inside a string passed to
`RenderView::inline`, Oxwire can only reopen that string while the worker
still has the original source cached. Oxwire never puts the template source
in a snapshot or runs a component hook to recover it.

The returned snapshot no longer carries the redeemed grant. If a worker's
retired-grant history fills, it rejects any uncached lazy grant, even on its
first presentation to that worker. Use application-level idempotency backed
by shared storage for side effects that must not run twice across workers or
restarts.

Oxwire emits `@island` inside `@verbatim` literally. Livewire rewrites the
directive's text before protecting the verbatim block.
