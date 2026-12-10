# Cookbook

Tested Oxwire patterns for validated forms, live search pagination, authorized model actions, cross-component events, lazy streaming and component tests.

## 1. Validate a form and protect server-owned state

**Goal:** Bind a nested form struct with `oxwire::Rules`, validate it with `cx.validate`, and prevent the browser from tampering with the saved list via `#[locked]`.

```rust
use oxwire::prelude::*;

#[derive(Default, Serialize, Deserialize, Wire, oxwire::Rules)]
pub struct TodoForm {
    #[rules(message(required, "Enter a task."), max_length(120))]
    pub title: String,
}

#[oxwire::component(view = "demo::todos")]
#[derive(Default, Serialize, Deserialize)]
pub struct Todos {
    pub form: TodoForm,
    #[locked]
    pub items: Vec<String>,
}

#[oxwire::actions]
impl Todos {
    pub async fn add(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.validate(&self.form).prefix("form").await?;
        self.items.push(std::mem::take(&mut self.form.title));
        Ok(())
    }
}
```

Render validation messages next to the bound input in `todos.blade.html`:

```blade
<section>
    <form wire:submit="add">
        <input wire:model="form.title">
        <button>Add</button>
    </form>
    @error('form.title')
        <p role="alert">{{ message }}</p>
    @enderror
    <ul>
        @foreach (task in items)
            <li>{{ task }}</li>
        @endforeach
    </ul>
</section>
```

Because `items` carries `#[locked]`, browser writes to `items` or any element path under it are rejected while writes to `form.title` remain editable.

## 2. Synchronize live search to the URL and reset pagination

**Goal:** Keep a search term in the browser query string (`?q=...`), reset pagination whenever the user edits the filter, and render paginated query results.

```rust
use laravel::model::model;
use oxwire::{Paginators, prelude::*};

#[model(table = "books")]
pub struct Book {
    pub id: i64,
    pub title: String,
}

#[oxwire::component(view = "books::table")]
#[derive(Default, Serialize, Deserialize)]
pub struct BookTable {
    #[url(as = "q", history)]
    pub search: String,
    pub paginators: Paginators,
}

#[oxwire::actions]
impl BookTable {
    #[updated(search)]
    fn reset_search_page(&mut self) {
        self.paginators.reset_page("page");
    }

    async fn with(&self, #[cx] cx: &mut Cx) -> Result<Value> {
        let query = Book::query()
            .filter(Book::title.like(format!("%{}%", self.search)))
            .order_by("id");
        let books = cx.paginate(&self.paginators, query, 10).await?;
        let titles: Vec<&str> = books.items().iter().map(|b| b.title.as_str()).collect();
        Ok(json!({ "titles": titles, "books": books }))
    }
}
```

Bind the input with `wire:model.live.debounce.300ms="search"` and render page controls with `{{ books.links('oxwire-pagination::bootstrap') }}`. Enable a database feature on `oxwire` (such as `database-sqlite`, `database-postgres`, or `database-mysql`) for `cx.paginate`.

## 3. Authorize a bound `Model<T>` action against IDOR

**Goal:** Load a record from a browser-supplied key using `Model<T>` and run an `#[authorize(...)]` check before mutating or deleting it.

```rust
use oxwire::{Model, WireModel, prelude::*};

pub struct Record(pub String);

impl WireModel for Record {
    type Key = String;

    fn wire_key(&self) -> String {
        self.0.clone()
    }

    async fn load(key: String) -> Result<Option<Self>> {
        // Scope lookups to the current tenant and exclude soft-deleted rows.
        Ok((key == "visible").then_some(Self(key)))
    }
}

async fn can_select(_cx: &mut Cx, record: &Model<Record>) -> bool {
    record.get().is_ok_and(|item| item.0 == "visible")
}

#[oxwire::component(template = "<div>{{ selected }}</div>")]
#[derive(Default, Serialize, Deserialize)]
pub struct Picker {
    #[locked]
    pub selected: String,
}

#[oxwire::actions]
impl Picker {
    #[authorize(can_select, record)]
    pub fn choose(&mut self, record: Model<Record>) -> Result<()> {
        self.selected = record.get()?.0.clone();
        Ok(())
    }
}
```

Missing keys return 404 before `can_select` runs; records that exist but fail `can_select` return 403. See [Security](security.md) for tenant scoping in `WireModel::load_many` and component guards.

## 4. Dispatch events between sibling components safely

**Goal:** Send a structured event from one component to another while keeping the receiver listener private so browsers cannot invoke it directly as an action.

```rust
use oxwire::prelude::*;

#[oxwire::component(template = r#"<button wire:click="send">Notify</button>"#)]
#[derive(Default, Serialize, Deserialize)]
pub struct NoticeSender {}

#[oxwire::actions]
impl NoticeSender {
    pub fn send(&mut self, #[cx] cx: &mut Cx) {
        cx.dispatch("notice")
            .with(json!({ "message": "Saved." }))
            .to::<NoticeReceiver>();
    }
}

#[oxwire::component(template = r#"<div aria-live="polite">{{ text }}</div>"#)]
#[derive(Default, Serialize, Deserialize)]
pub struct NoticeReceiver {
    #[locked]
    pub text: String,
}

#[oxwire::actions]
impl NoticeReceiver {
    #[on("notice")]
    fn receive(&mut self, message: String) {
        self.text = message;
    }
}
```

Making `receive` private restricts it to the `"notice"` event channel. A `pub` `#[on("...")]` method is also callable directly by method name (matching Livewire 4.4.11) and must authorize itself if it performs protected work.

## 5. Defer expensive mounts and stream incremental output

**Goal:** Render an immediate placeholder for a slow component with `lazy`, or push partial HTML fragments into `wire:stream` targets from a `#[renderless]` async action.

```rust
use oxwire::prelude::*;

#[oxwire::component(lazy, template = "<section>{{ message }}</section>")]
#[derive(Default, Serialize, Deserialize)]
pub struct LazyTile {
    #[locked]
    pub message: String,
}

#[oxwire::actions]
impl LazyTile {
    fn placeholder() -> &'static str {
        "<section>Loading tile…</section>"
    }

    pub async fn mount(&mut self) {
        self.message = "Loaded in a deferred request.".into();
    }
}

#[oxwire::component(template = r#"<div><button wire:click="count_down">Run</button><span wire:stream="progress"></span></div>"#)]
#[derive(Default, Serialize, Deserialize)]
pub struct StreamDemo {}

#[oxwire::actions]
impl StreamDemo {
    #[renderless]
    pub async fn count_down(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.stream("progress").replace("").await?;
        for step in ["3… ", "2… ", "1… ", "Done."] {
            cx.stream("progress").append(step).await?;
        }
        Ok(())
    }
}
```

Streaming uses chunked HTTP transfer; ensure reverse proxies do not buffer the update endpoint when using `cx.stream(...)`.

## 6. Test components end to end with `oxwire::test`

**Goal:** Mount a component in an in-memory Laravel for Rust app, dispatch browser updates and assert component state and rendered HTML without starting a browser.

```rust
use laravel::{Application, config::Env};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireServiceProvider, prelude::*};

#[oxwire::component(template = "<div>{{ count }}</div>")]
#[derive(Default, Serialize, Deserialize)]
pub struct Counter {
    pub count: u32,
}

#[oxwire::actions]
impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}

pub fn run_counter_test() {
    oxwire::test::run(async {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_ENV", "testing")
            .with_env("SESSION_DRIVER", "memory")
            .with_env("APP_URL", "https://test.example")
            .with_env("APP_KEY", laravel::str::random(32))
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .create();

        oxwire::test::<Counter>(&app)
            .mount(())
            .await
            .call("increment", ())
            .await
            .assert_set("count", 1)
            .assert_see("1");
    });
}
```

Enable the `testing` feature on `oxwire` in `[dev-dependencies]` to access `oxwire::test`.

## Next steps

- Review snapshot binding, persistent middleware and component guards in [Security](security.md).
- Inspect Tokio runtime sizing and work limits in [Configuration](configuration.md).
- Diagnose HTTP update errors, 419 expirations and script build failures in [Troubleshooting](troubleshooting.md).
