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
data. Check that your proxy does not buffer the stream. Island streams
are not implemented.
