# Navigation

Use the Livewire client to visit same-origin pages without a full reload and to keep selected DOM elements across visits.

Add `wire:navigate` to a link. The destination should be a complete
HTML document with the client configured too. With manual asset
placement, include the directives in both layouts as needed. Use
`data-navigate-once` for scripts that should run once and
`data-navigate-track` to track changed assets.

Use `cx.redirect("/books").navigate()` for the action equivalent of
a Livewire navigate redirect. Use `show_progress_bar` and
`progress_bar_color` in [configuration](configuration.md) to change
navigation feedback.

Use `@persist('player')` to keep a DOM node across navigations.
The directive also requests client injection on component-free pages,
even when automatic injection is disabled.

```blade
<a href="/about" wire:navigate>About</a>

@persist('player')
    <audio controls src="/media/intro.ogg"></audio>
@endpersist
```

Use `@oxwireVite(["resources/js/app.ts", "resources/css/app.css"])`
instead of `@vite` to put `data-navigate-track="reload"` on Vite's
scripts and stylesheets. The pinned Livewire client reloads when a
tracked asset keeps its URL path but changes its query string.

Put the same key on both pages, outside the component's morphing root.
The client reuses the original DOM node. Do not put user-specific
content in a persisted region if it needs to be replaced when the
user changes.
