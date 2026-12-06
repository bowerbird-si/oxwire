# Nesting, slots and lazy loading

Mount child components with stable keys, pass them props and slots, and defer work that the first page render does not need.

```blade
@foreach (row in rows)
    <oxwire:row-card :row-id="row.id" :key="row.id" />
@endforeach
```

Use a stable key that identifies the child, especially in a loop. The
child owns its snapshot. A normal parent render keeps an existing
child instance rather than mounting it again. Pass props by name.
Use `#[reactive]` on a child field to receive changes to its prop.
Use `#[modelable]` on the child's field and `wire:model` on its
mount tag to bind the parent and child values.

Put content between the mount tags for the default slot and use
`<oxwire:slot name="caption">…</oxwire:slot>` for a named slot.
The `<x-oxwire-…>` and `<x-oxwire-slot>` forms work the same way. The child
prints `{{ slot }}` or `{{ slot_caption }}`. Slot content is rendered
in the parent's scope. Only unclaimed scalar attributes go in the signed
attribute bag. Known fields and mount parameters are consumed as props.
Use `<section {{ attributes }}>` to print the bag, or use
`{{ oxwireAttributes({ class: 'card' }) }}` to merge defaults. The defaults
map accepts `class`, `id`, `role`, `title`, `tabindex`, and `data-*` or
`aria-*` names. Unsupported names fail rendering. Put event attributes,
URL attributes, and `wire:` or `x-` directives directly in trusted templates
or on trusted component tags. The helper escapes attribute values.
A supplied value wins over an ordinary default. Default and supplied
classes are combined. False and null attributes do not render.

Use `lazy` on the tag or `#[oxwire::component(lazy)]` to mount the
component when it enters the viewport. `lazy="on-load"` and `defer`
start loading after the page loads without waiting for visibility.
Lazy requests are isolated by default. Use `lazy.bundle` or
`defer.bundle` where multiple components should load together.
A `placeholder()` method can supply placeholder HTML. Match the root
element type to the final component. See the demo's lazy tile.

Livewire 4.4.11 omits generated root model attributes when a child tag
has both `wire:ref` and `wire:model`. Oxwire matches this behavior.
Use one or the other for a modelable child. Islands are not implemented.
See [livewire/livewire#10937](https://github.com/livewire/livewire/issues/10937).
