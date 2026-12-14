# Console commands

Use your Laravel application's console to scaffold Oxwire components, switch view layouts, and publish configuration, views or client assets.

Register `OxwireServiceProvider` as shown in [getting started](getting-started.md).
The examples use `cargo run --` to pass arguments to an application binary
that starts the Laravel console.

## Check component templates

```sh
cargo run -- blade:check
```

With `OxwireServiceProvider` registered, the command checks named Blade views
with a single registered Oxwire component owner. It checks literal action names
in directives such as `wire:click="save"` and `wire:submit="save()"`. Standard
DOM event directives such as `wire:click` are assumed to dispatch actions;
custom directives are reported as unchecked. It also checks writable paths such
as `wire:model.live="form.title"`, reports unknown paths separately from locked
or protected state, and validates file-input bindings against declared
`#[upload]` single and list fields. Findings point to the template source and
suggest a replacement when a single close match exists.

Livewire actions such as `$refresh`, `$set`, and `$toggle` are accepted. Blade
interpolations, Alpine bindings on `<input>` `type` or `multiple`, client
expressions such as `$wire.save()`, and calls whose receiver depends on the
rendered component tree appear as unchecked findings. The command skips
text-only HTML element bodies such as `<textarea>`, embedded templates, and
views with no unique registered owner.

## Generate a component

```sh
cargo run -- make:oxwire status-card
cargo run -- oxwire:make pages::reports.summary --mfc --js --css --test
cargo run -- make:oxwire summary-total --class --test
```

`make:oxwire` and `oxwire:make` are aliases. Omit the name to be prompted.
A plain name uses the first configured component root. A name such as
`pages::reports.summary` uses that namespace's root and a `reports` directory.

| Format | Default output for `status-card` |
| --- | --- |
| Single-file (`--sfc`, the default) | `resources/views/components/⚡status-card.blade.html` |
| Multi-file (`--mfc`) | `resources/views/components/⚡status-card/status-card.blade.html` |
| Rust class (`--class`) | `src/components/status_card.rs` and `resources/views/livewire/status-card.blade.html` |
| Inline Rust class (`--inline`) | `src/components/status_card.rs` with the Blade source in its `template` argument |

Select a format with `--sfc`, `--mfc` or `--class`, or pass
`--type sfc`, `--type mfc` or `--type class`.
Use `--emoji=false` to omit the lightning prefix from view-first paths.
The prefix is not part of the name in `<oxwire:status-card />`.
Multi-file components use same-stem `.js`, `.css` and `.global.css`
sidecars. Add `--js` or `--css` to generate the first two. A single-file
view puts its modules in trailing `<script>`, `<style>` and
`<style global>` blocks instead.

View-first scaffolds contain Blade, not Rust or PHP logic. Include a
generated Rust class in the app's module tree before mounting it.
To give a view-first component Rust behavior, use
[`component_view_bindings`](configuration.md#component-lookup).

`--test` adds a Cargo smoke test under `tests/`. For a view-first
component it checks that a candidate view exists. For a class it checks
the registered name. Run the command with `--test` again on an existing
scaffold to add a missing test without rewriting the component.
See [console configuration](configuration.md#console-scaffolds) to
change the default format, paths and flags.

## Convert a view

```sh
cargo run -- oxwire:convert status-card --mfc
cargo run -- oxwire:convert status-card --sfc
cargo run -- oxwire:convert summary-total --to inline
cargo run -- oxwire:convert summary-total --to separate
```

Without a format flag, conversion switches a view-first component to
the other view-first format. It keeps the name and lightning prefix.
Use `--emoji=false` to remove the prefix. Conversion moves local modules
between trailing blocks and sidecars. It keeps the placeholder in the
Blade view, moves an adjacent `.test.rs` file, and leaves unrelated files
alone. Use `--test` to add a missing Cargo smoke test.

The class options change a generated class's `template` or
`template_file` argument. They do not rewrite its Rust logic. Conversion
does not port a PHP component or turn a Rust class into a view-first one.
It refuses ambiguous sources and will not overwrite a destination.

View-first discovery and conversion enforce an **8 MiB** source limit
per UTF-8 view or sidecar. When converting to single-file form, the
combined Blade and module text must also fit within 8 MiB. This limit
is separate from the [render output budget](configuration.md#tokio-runtime-and-render-capacity).

## Other generators and publishing

| Command | Output |
| --- | --- |
| `oxwire:form signup` | `src/forms/signup.rs`, with a sample validation rule |
| `oxwire:attribute track-updates` | `src/features/track_updates.rs`, a native lifecycle feature for `features(TrackUpdates)` |
| `oxwire:layout` | The configured page layout. Pass a name to select another layout or `--stub compact` to use `stubs/oxwire/compact/layout.blade.html`. |
| `oxwire:stubs` | Editable generator templates in `stubs/oxwire` |
| `oxwire:config` | `config/oxwire.rs`. Add it as an app module and pass its `configure` function to `Application::configure().with_config(...)`. |
| `oxwire:publish` | Configuration and pagination views by default. Choose just one group with `--config`, `--pagination` or `--assets`. |
| `oxwire:publish-pagination` | Four Tailwind and Bootstrap views in `resources/views/vendor/oxwire-pagination` |
| `oxwire:publish-assets` | Pinned classic bundles, manifest and notices under `public/vendor/oxwire`. Embedded delivery does not require publishing. |

Most generators and publishers keep existing files unless you opt in to
`--force`. The component generator and converter do not take `--force`.
To replace published pagination views, use `oxwire:publish --pagination --force`.
Asset publication skips copies that already match and needs `--force`
to replace different bytes. Bring your own matching ESM bundle if you
[start the client yourself](client.md).

For the upload maintenance commands, see [uploads](uploads.md).

## Use a trusted project directory

These file commands run on Unix. They write within the application root
and refuse symlinked paths. A trusted external catalogue can be read by
the app, but these commands cannot write to it.

Run the commands in a project directory you trust. Do not let untrusted
users write to it or let tooling rename source, destination or staging
entries while a command is running. Conversion installs new files before
removing the old ones. If the command reports a recovery path after a
conflict, inspect it before removing or moving those files. Component
discovery ignores reserved `.oxwire-cleanup-*` staging entries.
