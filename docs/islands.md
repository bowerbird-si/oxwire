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

On an eager mount, Oxwire renders the island in place. On ordinary component updates,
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
signed grant for that occurrence before rendering. Sharing a name does
not let an eager island redeem a lazy grant. When a lazy parent resumes,
previously visited descendants do not get new grants.

The grant is spent when the update reaches call dispatch. If a guard
rejects the request before that point, the grant is still available.
A successful update removes the redeemed grant from the returned snapshot.
A worker rejects reuse of the grant from an older snapshot, even after its
cached selection is evicted. If the worker fills its retired-grant history,
it also rejects grants it can no longer account for. A different or restarted
worker may still accept the older signed grant. For side effects that must
run only once, record the operation in shared application storage.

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

Oxwire queues server-requested fragments until the action or render hook
returns. They see the state at that point. A fragment does not suppress the
root render by itself. Use `cx.skip_render()` if you want to send only the
fragment. Do not queue island work from `dehydrate`, which runs after the
fragment queue is processed. Pass
`.with("heading", serde_json::json!("Latest results"))` for runtime data
or `.content(oxblade::Html::new("…"))` to supply trusted markup and bypass
the Blade body. Supplied markup does not change preflight, which runs before
the action chooses how to render its fragment.

## View registration and worker restarts

Oxwire registers declared component views and its inline-template view for
selected rendering. If an island is defined in a partial, Blade component
view, or runtime-selected named view, register that loader key on the engine
you give to `BladeServiceProvider`.

```rust
use oxblade_laravel::{BladeEngine, BladeServiceProvider};

let provider = BladeServiceProvider::new(|_| {
    BladeEngine::new().extend(|builder| builder.region_view("reports.summary"))
});
```

An island without a registered defining view fails at mount, before a trigger
can reach the browser.

After checking the snapshot and replaying page authorization, Oxwire
compares the defining source and compiled view revision for **every** island
in the snapshot. It does this even if the request does not target an island.
If the defining view changed or cannot be reopened, the client gets HTTP 419
before request hooks, component guards, hydration or actions. Reload the page
to mount the current view.

Oxwire holds the checked selections for the rest of the bundle. This is
called pinning. An action can choose its target later, even if the worker has
since evicted that selection from its cache. A pin does not freeze files on
disk. Rendering checks freshness again, and an include used only by the
island body may not be opened until render time. Keep deployed view files
immutable and change the [release setting](configuration.md#adapter) when
deploying new views.

A fresh worker can reopen registered views and static component templates
without rendering a page first. A runtime string passed to
`RenderView::inline` can only be reopened on a worker that still has the
source cached. Use a named view if the island must resume on another worker.
Oxwire does not send source in the snapshot or run component code to recover it.

## Streaming and disconnects

If a client disconnects during a streamed update, Oxwire cancels suspended
work and releases the render permit and island pins. It does not interrupt
synchronous Blade rendering or roll back work already done. If an island
stream write fails, the update stops at that write. Once a stream has
started, a render error ends the stream without a final update, as described
in [streaming](streaming.md).

Oxwire emits `@island` inside `@verbatim` literally. Livewire rewrites the
directive's text before protecting the verbatim block.
