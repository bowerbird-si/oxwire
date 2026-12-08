# Streaming

Send incremental output to a Livewire stream target while your Rust action is still running, without polling from the browser.

```blade
<button wire:click="count_down">Start</button>
<output wire:stream="progress" aria-live="polite"></output>
```

In an async action, call `cx.stream("progress").append(text).await?` for
each chunk. Use `replace` to replace the target contents, or
`wire:stream.replace` on the target to make it replace each time.
Use `StreamTarget::Element("#output")` for a selector or
`StreamTarget::Ref("summary")` for `wire:ref="summary"`.
`append` and `replace` escape text. Use `append_html` or
`replace_html` only with trusted markup.

Use `#[renderless]` when the final render would overwrite the streamed
DOM. The demo's countdown does that. If the output must also survive
a later render, keep the final value in state or derive it in the view.

The response headers are sent before the action finishes. Session writes
from a streaming action cannot be persisted with Laravel's cookie session
driver. Use a server-side session driver if the action must save session
data. Check that your proxy does not buffer the stream. Use
[`cx.stream_island`](islands.md#target-an-island) to stream an island.


To stream a Blade template with structural morph markers, render it with
`oxwire::render_hook_view_marked(&view)`. Pass the result to
`append_marked` or `replace_marked` on the stream. The render and the
frame both draw from the current request allowance. Use
`render_hook_view` when you need ordinary marker-free HTML.

## Errors and limits

An error before the first frame uses the ordinary update error response.
Once the first frame is sent, the HTTP status is already committed. On an
error, Oxwire ends the body without sending a final update envelope. The
client may have applied the frames it received, so do not treat streamed
markup as proof that the action completed. The next valid request can
still use its most recent complete snapshot. A client disconnect also drops
the suspended update and releases its render permit. Synchronous Blade
work cannot be interrupted. A disconnect does not undo work already done.

`max_output_bytes` also limits the total encoded stream frames in one
update. A frame that exceeds the limit is not sent. If no frame has been
sent, the request returns 413. If streaming has begun, the body ends
early instead. Livewire has no matching stream limit.

A `Download` action result is separate from `wire:stream`. Even a streamed
file producer is collected into one base64 download effect for the
unchanged client. Use `Download::from_response("report.txt", response)`
to adapt a Laravel file or streamed response explicitly. A read failure
or a size over `max_download_bytes` sends no partial download effect.
Use a normal authorized file route for larger files.
