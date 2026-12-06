//! A loopback-only demo of Oxwire components and their Blade views.

mod counter;

use laravel::{Application, config::Env, model::model};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireConfig, OxwireServiceProvider, Paginators, TemporaryUpload, prelude::*};
use serde::{Deserialize, Serialize};
use tower::ServiceExt;

#[derive(Default, Serialize, Deserialize, Wire, oxwire::Rules)]
struct TodoForm {
    #[rules(message(required, "Enter a task."), max_length(120))]
    title: String,
}

#[oxwire::component(view = "demo::todos")]
#[derive(Default, Serialize, Deserialize)]
struct Todos {
    form: TodoForm,
    #[locked]
    items: Vec<String>,
}

#[oxwire::actions]
impl Todos {
    pub async fn add(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.validate(&self.form).prefix("form").await?;
        self.items.push(std::mem::take(&mut self.form.title));
        Ok(())
    }
}

#[model(table = "demo_books")]
struct DemoBook {
    id: i64,
    title: String,
}

#[oxwire::component(view = "demo::book-table")]
#[derive(Default, Serialize, Deserialize)]
struct BookTable {
    #[url(as = "q", history)]
    search: String,
    paginators: Paginators,
}

#[oxwire::actions]
impl BookTable {
    #[updated(search)]
    fn reset_search_page(&mut self) {
        self.paginators.reset_page("page");
    }

    async fn with(&self, #[cx] cx: &mut Cx) -> Result<Value> {
        let query = DemoBook::query()
            .filter(DemoBook::title.like(format!("%{}%", self.search)))
            .order_by("id");
        let books = cx.paginate(&self.paginators, query, 3).await?;
        Ok(
            json!({ "titles": books.items().iter().map(|book| &book.title).collect::<Vec<_>>(), "books": books }),
        )
    }
}

#[oxwire::component(view = "demo::avatar")]
#[derive(Default, Serialize, Deserialize)]
struct Avatar {
    #[upload(image, mimes("png", "jpg", "jpeg", "webp"), max_kilobytes(2048))]
    photo: Option<TemporaryUpload>,
    #[locked]
    saved: bool,
}

#[oxwire::actions]
impl Avatar {
    async fn with(&self) -> Result<Value> {
        let preview = self.photo.as_ref().map(oxwire::temporary_url).transpose()?;
        Ok(json!({ "preview": preview.unwrap_or_default() }))
    }

    pub async fn save(&mut self) -> Result<()> {
        if let Some(photo) = &self.photo {
            photo.store("avatars").await?;
            self.saved = true;
        }
        Ok(())
    }
}

#[oxwire::component(lazy, view = "demo::lazy-tile")]
#[derive(Default, Serialize, Deserialize)]
struct LazyTile {
    message: String,
}

#[oxwire::actions]
impl LazyTile {
    fn placeholder() -> &'static str {
        "<section>Waiting to load the tile…</section>"
    }

    pub async fn mount(&mut self) {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        self.message = "This tile mounted in a separate request.".into();
    }
}

#[oxwire::component(view = "demo::notice-sender")]
#[derive(Default, Serialize, Deserialize)]
struct NoticeSender {}

#[oxwire::actions]
impl NoticeSender {
    pub fn send(&mut self, #[cx] cx: &mut Cx) {
        cx.dispatch("notice")
            .with(json!({ "message": "Hello from the sender." }))
            .to::<NoticeReceiver>();
    }
}

#[oxwire::component(view = "demo::notice-receiver")]
#[derive(Default, Serialize, Deserialize)]
struct NoticeReceiver {
    text: String,
}

#[oxwire::actions]
impl NoticeReceiver {
    #[on("notice")]
    fn receive(&mut self, message: String) {
        self.text = message;
    }
}

#[oxwire::component(view = "demo::stream-demo")]
#[derive(Default, Serialize, Deserialize)]
struct StreamDemo {}

#[oxwire::actions]
impl StreamDemo {
    #[renderless]
    pub async fn count_down(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.stream("progress").replace("").await?;
        for step in ["3… ", "2… ", "1… ", "Done."] {
            cx.stream("progress").append(step).await?;
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        Ok(())
    }
}

fn application(origin: &str, storage: std::path::PathBuf) -> Result<Application> {
    Ok(Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", origin)
        // Public key for this loopback-only demo. Use your own app key in your application.
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_env("SESSION_DRIVER", "memory")
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(OxwireServiceProvider::default());
        })
        .with_config(move |config, _| {
            let mut connection = laravel::config::database::ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "demo".into();
            config.database.add_connection("demo", connection);
            config
                .filesystems
                .add_disk("demo", laravel::config::filesystems::LocalDisk::new(storage));
            config.filesystems.default = "demo".into();
            config.section_mut::<OxwireConfig>().temporary_file_upload.disk = Some("demo".into());
        })
        .with_views(|views, _| {
            views.namespace("demo", laravel::embed!("views"));
        })
        .with_routing(|routing, _| {
            routing.web(|routes| {
                routes.get("/", || async { oxwire::view("demo::home", ()) });
                routes.get("/about", || async { laravel::view::view("demo::about", ()) });
            });
        })
        .try_create()?)
}

async fn seed(app: &Application) -> Result<()> {
    app.scope(async || {
        laravel::db::query!("CREATE TABLE demo_books (id INTEGER PRIMARY KEY, title TEXT NOT NULL)")
            .statement()
            .await?;
        laravel::db::query!(
            "INSERT INTO demo_books (title) VALUES ('Field Guide'), ('Garden Notes'), ('Night Sky'), ('River Walks'), ('Seed Catalogue'), ('Winter Birds')"
        )
        .statement()
        .await?;
        Ok(())
    })
    .await
}

async fn router(origin: &str, storage: std::path::PathBuf) -> Result<axum::Router> {
    let app = application(origin, storage)?;
    seed(&app).await?;
    OxwireServiceProvider::router(app).await
}

async fn get(router: &axum::Router, uri: &str) -> std::result::Result<String, Box<dyn std::error::Error>> {
    let request = axum::http::Request::builder()
        .uri(uri)
        .header("host", "localhost")
        .body(axum::body::Body::empty())?;
    let response = router.clone().oneshot(request).await?;
    assert_eq!(response.status(), axum::http::StatusCode::OK, "GET {uri}");
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024).await?;
    Ok(String::from_utf8(bytes.to_vec())?)
}

async fn check(router: axum::Router) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let html = get(&router, "/?q=garden").await?;
    for marker in [
        "Count: 0",
        "form.title",
        "Garden Notes",
        "wire:model=\"photo\"",
        "Waiting to load the tile",
        "wire:click=\"send\"",
        "wire:name=\"notice-receiver\"",
        "wire:stream=\"progress\"",
        "wire:snapshot",
        "livewire.min.js",
    ] {
        assert!(html.contains(marker), "demo HTML missing {marker}");
    }
    assert!(
        !html.contains("Field Guide"),
        "search did not filter the first page"
    );
    let second_page = get(&router, "/?page=2").await?;
    assert!(
        second_page.contains("River Walks"),
        "expected books from the second page"
    );
    assert!(
        !second_page.contains("Field Guide"),
        "first-page book appeared on page two"
    );
    assert!(
        second_page.contains("previousPage"),
        "expected a previous-page control"
    );

    let html = get(&router, "/about").await?;
    assert!(
        html.contains("livewire.min.js"),
        "navigation destination is missing the client"
    );
    assert!(
        html.contains("x-persist=\"demo-footer\""),
        "navigation destination is missing the persisted region"
    );
    Ok(())
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.enable_all();
    oxwire::build_runtime(builder, 512)?.block_on(serve())
}

async fn serve() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let storage = tempfile::tempdir()?;
    if std::env::var_os("OXWIRE_DEMO_CHECK").is_some() {
        let router = router("http://localhost", storage.path().to_owned())
            .await
            .map_err(|error| error.to_string())?;
        return check(router).await;
    }

    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let router = router(&origin, storage.path().to_owned())
        .await
        .map_err(|error| error.to_string())?;
    println!("Open {origin}");
    axum::serve(listener, router).await?;
    Ok(())
}
