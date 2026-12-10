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

When the child name is chosen at runtime, use
`<oxwire:dynamic-component :is="name" />`. The `is` value is the
registered Oxwire name. Blade's `<x-dynamic-component>` resolves Blade
components, not Oxwire components. Use the Oxwire tag for slots on dynamic
mounts too.

Put content between the mount tags for the default slot and use
`<oxwire:slot name="caption">…</oxwire:slot>` for a named slot.
The `<x-oxwire-…>` and `<x-oxwire-slot>` forms work the same way. The child
prints `{{ slot }}` or `{{ slot_caption }}`. Slot content is rendered
in the parent's scope. A paired mount tag always passes a default slot,
even if the body is empty. A self-closing mount tag passes no default slot.
Slots keep their captured whitespace whether morph markers are on or off.
Named slots retain their authored case, so `pageTitle` is read as
`slot_pageTitle`. If two slots on the same mount use the same name, the
later body wins.

Only unclaimed scalar attributes go in the signed
attribute bag. Known fields and mount parameters are consumed as props.
Use `<section {{ attributes }}>` to print the bag, or use
`{{ oxwireAttributes({ class: 'card' }) }}` to merge defaults. The defaults
map accepts only `class`, `id`, `role`, `title` and `tabindex`. Unsupported
names fail rendering. In particular, Livewire reads some `data-*` attributes
as request or navigation settings. Put `data-*`, `aria-*`, and other attribute
names directly in a trusted template or on the component tag, where you
can still bind values to a fixed name. Evaluated `@oxwire(name, props)`
maps and bags spread onto component tags can supply declared fields and mount
parameters only. They cannot choose new HTML attribute names or mount directives.
Use named attributes on the tag to forward attributes. The helper escapes
attribute values. A supplied value wins over an ordinary default. Default and supplied
classes are combined. False and null attributes do not render.

### Register a tag namespace

To write `<widgets:counter />` in your templates, add the alias to
`OxwireServiceProvider` when you configure your application's providers.

```rust
let provider = oxwire::OxwireServiceProvider::default().tag_namespace("widgets")?;
```

The alias works like `oxwire:`, including `<widgets:dynamic-component>`,
`<widgets:slot>`, and validation of props supplied by attribute spreads.
If you configure Blade directly, you can instead use
`BladeEngine::tag_namespace("widgets", "oxwire")`. Both registration paths
allow bound bags (`:attributes="attributes"`) and echo spreads
(`{{ attributes }}`). Spread keys must name declared mount props, even when
the tag also names the same attribute explicitly. Oxwire returns HTTP 422
if a spread supplies an undeclared mount prop. If Blade cannot evaluate the
spread to an attribute bag, it treats the template as invalid and returns
HTTP 500, as it does for an ordinary Blade component.

### Mount from a custom Blade directive

A custom Blade directive can expand to a nested Oxwire tag. For mount
attributes and prop spreads, the generated tag follows the same rules as a
tag written in the template. For example, if you register the `blade-only`
alias and expand `@generatedOxwireMount` to this tag:

```blade
<blade-only:attribute-child :attributes="attributes" />
```

The mount renders when the bag contains only declared mount props, such as
`label` on this child. An undeclared key such as `title` in the bag rejects
the mount. A generated tag without a spread can supply named attributes in
the usual way.

Oxwire's named-slot shorthand (`<oxwire:slot>`, `<x-oxwire-slot>`, and
aliased `<namespace:slot>`) is rewritten before custom Blade directives
expand, so shorthand slots inside a directive's expansion are not rewritten.
When a custom directive emits a mounted component with named slots, use
native Blade `<x-slot:name>` or `<x-slot name="...">` syntax instead.

### Read a wire directive from the bag

For a child mounted with `wire:model.live="query"`, the following prints
`wire:model.live="query"` on the input. The second line prints only `query`.

```blade
<input {{ attributes.wire('model') }}>
<output>{{ attributes.wire('model').toString() }}</output>
```

`wire('model')` chooses the first attribute that starts with `wire:model`,
in tag order. Use `.name()` for the requested name, `.directive()` for the
matched attribute name, and `.value()` for its unformatted value.
`.modifiers()` returns a list such as `['live', 'debounce']`, and
`.hasModifier('live')` tests for one item. When there is no match, the
directive and value are both `false`, the modifier list is empty, and
echoing the object or calling `.toString()` produces an empty string.
Echoing the whole directive uses Oxblade's attribute escaping, including
entity escaping for quotes, unlike Livewire's raw-string presentation.
Ordinary includes inherit `attributes` in component and island views. Pass an
explicit `attributes` value to an include only when you want to override the bag.

Use `lazy` on the tag or `#[oxwire::component(lazy)]` to mount the
component when it enters the viewport. `lazy="on-load"` and `defer`
start loading after the page loads without waiting for visibility.
Lazy requests are isolated by default. Use `lazy.bundle` or
`defer.bundle` where multiple components should load together.
A `placeholder()` method can supply placeholder HTML. Match the root
element type to the final component. See the demo's lazy tile.

Livewire 4.4.11 omits generated root model attributes when a child tag
has both `wire:ref` and `wire:model`. Oxwire matches this behavior.
Use one or the other for a modelable child.
See [livewire/livewire#10937](https://github.com/livewire/livewire/issues/10937).

Use [islands](islands.md) for separately updated parts of a component view.
