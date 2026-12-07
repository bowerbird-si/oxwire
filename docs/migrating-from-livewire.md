# Migrating from Livewire

Move one Livewire 4.4.11 component at a time by rewriting its server class in Rust and converting its Blade view with oxblade.

## Start with one component

On PHP, the public field and method live in the component class.

```php
<?php

namespace App\Livewire;

use Livewire\Component;

final class Counter extends Component
{
    public int $count = 0;

    public function increment(): void
    {
        $this->count++;
    }

    public function render()
    {
        return view('livewire.counter');
    }
}
```

On Rust, the field lives in a serializable struct and the method lives in
its action block. This is the runnable demo counter.

```rust
use oxwire::prelude::*;

#[oxwire::component(
    template = r#"<section><h2>Counter</h2><button wire:click="increment">Count: {{ count }}</button></section>"#
)]
#[derive(Serialize, Deserialize, Default)]
pub struct Counter {
    count: i32,
}

#[oxwire::actions]
impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}
```

The mount changes from `<livewire:counter />` to
`<x-oxwire-counter />` or `<oxwire:counter />`. The button's
`wire:click="increment"` stays the same.

## Convert the Blade views

Use the [oxblade migration command](https://github.com/bowerbird-si/oxblade/blob/main/docs/cli.md)
to convert the view expressions and write a report of what needs review.

```sh
cargo install --locked oxblade-cli --version 0.2.0
oxblade migrate resources/views --out next/resources/views --report migrate-report.json
```

Review the report and the output. The 0.2 converter is a Blade/PHP
converter, not a Livewire class converter. Make the Oxwire-specific tag
and directive changes by hand. Check component receiver expressions
and change any remaining former `$this->x` accesses to `this.x`.

| PHP Blade | oxblade with Oxwire |
| --- | --- |
| `<livewire:counter :count="5" />` | `<x-oxwire-counter :count="5" />` or `<oxwire:counter :count="5" />` |
| `@livewire('counter', ['count' => 5])` | `@oxwire('counter', {count: 5})` |
| `{{ $this->total }}` | `{{ this.total }}` |
| `@livewireStyles` and `@livewireScripts` | `@oxwireStyles` and `@oxwireScripts`, or auto-injection |
| `@livewireScriptConfig` | `@oxwireScriptConfig` for a bundle you load and start yourself |
| `@persist('player') … @endpersist` | Unchanged |
| `@this`, `@teleport('body') … @endteleport` | Unchanged |
| `@entangle($attributes->wire('model'))` | `@entangle(attributes, 'model')` |
| `@vite([...])` with Livewire navigation tracking | `@oxwireVite([...])` |
| `php artisan livewire:publish --assets` | `oxwire:publish-assets` |
| `wire:click="increment"`, `wire:model="title"`, `$wire.increment()` | Unchanged |

## Move the rest of the server behavior

These pairs show the calls or declarations to change inside a component,
route or test. Follow the links for the surrounding setup. The Oxwire
repository's demo and conformance fixtures compile the Rust patterns.

| Area | Livewire 4 | Oxwire |
| --- | --- | --- |
| Registration and config | `config(['livewire.inject_assets' => false])` | Register `OxwireServiceProvider` and set `inject_assets = false` on `OxwireConfig`. See [getting started](getting-started.md) and [configuration](configuration.md). |
| View data | `return view('livewire.counter', ['label' => 'Count']);` | Return serializable view data from `with` and select the view with the component macro. See [components](components.md). |
| Locked and computed | `#[Locked] public int $owner = 0;`, `#[Computed] public function total(): int` | `#[locked]` on a field and `#[computed]` on a method. Read `this.total` in the view. See [properties](properties.md). |
| URL and session | `#[Url(as: 'q', history: true)] public string $search = '';`, `#[Session] public string $sort = 'name';` | `#[url(as = "q", history)]` and `#[session]` on typed fields. |
| Models | `public Post $post;` | `Model<Post>` restores the row by key. Use separate editable form fields or opt in per model with `LegacyModel`. |
| Actions | `public function incrementBy(int $amount): void` | A public method in `#[oxwire::actions]` with a typed `amount`. Add `#[cx]` for effects or `#[inject]` for an extractor. See [actions](actions.md). |
| Action attributes | `#[Json]`, `#[Renderless]`, `#[Authorize('edit-post')]` | `#[json]`, `#[renderless]`, `#[authorize(check)]`. The Rust callback resolves the current actor and checks the requested operation. |
| Lifecycle | `public function mount(): void`, `public function updatedSearch(): void` | `mount` and a method marked `#[updated(search)]` in the action block. Implement `Hooks` for general callbacks. See [lifecycle](lifecycle.md). |
| Validation | `#[Validate('required')] public string $title = '';`, then `$this->form->validate();` | Derive `Rules` on the form, use `#[rules(required)]` and call `cx.validate(&self.form).prefix("form").await?`. See [validation](validation.md). |
| Events | `$this->dispatch('delivery', 3)->to(EventReceiver::class);`, `#[On('delivery')]` | `cx.dispatch("delivery").with(json!([3])).to::<EventReceiver>()`, `#[on("delivery")]`. See [events](events.md). |
| Nested components | `<livewire:row-card :row-id="$row->id" :wire:key="$row->id" />` | `<x-oxwire-row-card :row-id="row.id" :key="row.id" />`. See [nesting](nesting.md) for slots and modelable children. |
| Lazy components | `#[Lazy]` on a class, `placeholder()` on the component | `#[oxwire::component(lazy)]` and `placeholder()` in the action block. |
| Pages | `Route::livewire('/books', BookTable::class);`, `#[Layout('layouts::app')]` | Add `oxwire::page::<BookTable>().handler()` to the web GET route and put `layout = "layouts::app"` in the component attribute. See [pages](pages.md). |
| Uploads | `use WithFileUploads;`, `$this->photo->store('avatars');`, `$this->photo->temporaryUrl()` | Declare a `#[upload(...)]` field, then use `photo.store("avatars").await?` and `oxwire::temporary_url(photo)?`. See [uploads](uploads.md). |
| Pagination | `use WithPagination;`, `Post::query()->orderBy('id')->paginate(10)` | Use a `Paginators` field and `cx.paginate` with the ordered query in `with`. See [pagination](pagination.md). |
| Navigation | `$this->redirect('/books', navigate: true);` | `cx.redirect("/books").navigate()`. Keep `wire:navigate` on links. See [navigation](navigation.md). |
| Streaming | `$this->stream(content: e($text), name: 'answer');` | `cx.stream("answer").append(text).await?` escapes text. See [streaming](streaming.md). |
| Testing | `Livewire::test(Counter::class)->call('increment')->assertSet('count', 1);` | Mount `oxwire::test::<Counter>(&app)`, then call `call("increment", ()).await.assert_set("count", 1)`. See [testing](testing.md). |
| Persistent middleware | `Livewire::addPersistentMiddleware([CanEditPost::class]);` | Register the replay check by middleware type with `PersistentMiddleware`. See [security](security.md). |

## Accepted differences

- A PHP snapshot is not an Oxwire snapshot. Signatures, release identifiers
  and some server metadata differ. Lazy mount and upload handles are
  backend-specific too. Reload open pages on cutover. Do not send an
  in-flight commit from one backend to the other.
- An oversized update returns HTTP 413 and a call to a lifecycle hook
  returns 404, where Livewire returns 500 for both. The pinned client
  opens its error dialog in each case.
- Oxwire serves signed previews through the application even for direct S3
  uploads. This lets Oxwire set preview-specific headers, including
  attachment disposition for active types. The temporary prefix defaults
  to `oxwire-tmp`.
- A nullable Rust property retains a signed `None` on hydration. Livewire
  can fall back to a non-null default when it hydrates a null into a typed
  PHP property.
- Cursor ordering keys can differ if you use qualified Rust model columns.
  See [cursor pagination](pagination.md#cursor-urls-shared-with-php).
- The test client mounts eagerly and does not forward all specialized
  Laravel response assertions.
- With both `wire:ref` and `wire:model` on a child mount, Oxwire
  intentionally matches Livewire 4.4.11's missing generated root
  model attributes. See [nesting](nesting.md).

Both backends lose writes made during a streamed action if they use the
cookie session driver. Use a server-side driver for those actions.

## Features to replace or defer

Islands and automatic morph markers are not implemented.
See [scripts, assets and layout stacks](components.md#scripts-assets-and-layout-stacks)
for `@script` and `@assets`. Their default keys identify the directive's
position in the template, so interpolation does not rerun an already
loaded block.
For ordinary Blade routes with Oxwire tags, return `oxwire::view(name, data)`
instead of Laravel's `view(name, data)`. Full-page `oxwire::page()` routes
need no change. Native stacks and once keys are shared on the initial page
load. As in Livewire, updates don't rerender outer layout stacks. Use `@assets`
for head markup on updates. The `rendered` hook sees its original markup
before render finishers like `wire:ref` and mount attributes are applied.
Add explicit markers around conditional
blocks where the client needs them, as in the demo's [form](validation.md).

Read the [conformance guide](https://github.com/bowerbird-si/oxwire/tree/main/conformance)
for what the browser comparisons check. After porting a page, compare
its initial HTML and run the same actions, validation errors and
navigation steps in both applications.
