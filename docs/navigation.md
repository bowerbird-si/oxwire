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

PHP Livewire's `@persist('player')` emits an element with
`x-persist="player"`. In Oxwire with oxblade 0.2, write that wrapper
directly. The `@persist` Blade directive is not registered.

```blade
<a href="/about" wire:navigate>About</a>

<div x-persist="player">
    <audio controls src="/media/intro.ogg"></audio>
</div>
```

Put the same key on both pages, outside the component's morphing root.
The client reuses the original DOM node. Do not put user-specific
content in a persisted region if it needs to be replaced when the
user changes.
