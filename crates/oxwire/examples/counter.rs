//! Loopback-only example application for the differential browser harness.

#[path = "counter-fixtures/request-followups.rs"]
mod request_followups;

#[path = "counter-fixtures/action-effects.rs"]
mod action_effects;
#[path = "counter-fixtures/blade-effects.rs"]
mod blade_effects;
#[path = "counter-fixtures/cart.rs"]
mod cart;
#[path = "counter-fixtures/checkout.rs"]
mod checkout;
#[path = "counter-fixtures/events.rs"]
mod events;
#[path = "counter-fixtures/island-effects.rs"]
mod island_effects;
#[path = "counter-fixtures/islands.rs"]
mod islands;
#[path = "counter-fixtures/layout-stack.rs"]
mod layout_stack;
#[path = "counter-fixtures/lazy-fixture.rs"]
mod lazy_fixture;
#[path = "counter-fixtures/lifecycle.rs"]
mod lifecycle;
#[path = "counter-fixtures/model-fixture.rs"]
mod model_fixture;
#[path = "counter-fixtures/modelable.rs"]
mod modelable;
#[path = "counter-fixtures/modules.rs"]
mod modules;
#[path = "counter-fixtures/nesting.rs"]
mod nesting;
#[path = "counter-fixtures/page-context.rs"]
mod page_context;
#[path = "counter-fixtures/page-effects.rs"]
mod page_effects;
#[cfg(feature = "database-sqlite")]
#[path = "counter-fixtures/pagination-fixture.rs"]
mod pagination_fixture;
#[path = "counter-fixtures/preferences.rs"]
mod preferences;
#[path = "counter-fixtures/reactivity.rs"]
mod reactivity;
#[path = "counter-fixtures/slots.rs"]
mod slots;
#[path = "counter-fixtures/streaming.rs"]
mod streaming;
#[path = "counter-fixtures/uploads.rs"]
mod uploads;

use laravel::{Application, config::Env, http::Response};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireConfig, OxwireServiceProvider, prelude::*};

#[oxwire::component(view = "counter-fixture::counter")]
#[derive(Serialize, Deserialize)]
struct Counter {
    count: i64,
    #[locked]
    label: String,
}

impl Default for Counter {
    fn default() -> Self {
        Self {
            count: 0,
            label: "Counter".into(),
        }
    }
}

#[oxwire::actions]
impl Counter {
    pub fn mount(&mut self) {}

    pub fn take_large(&mut self, data: String) -> usize {
        data.len()
    }

    pub fn increment(&mut self) {
        self.count += 1;
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.enable_all();
    oxwire::build_runtime(builder, 512)?.block_on(serve())
}

async fn serve() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let csp = std::env::args().nth(1).as_deref() == Some("csp");
    let port = std::env::args()
        .nth(2)
        .map(|port| port.parse::<u16>())
        .transpose()?
        .unwrap_or(0);
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let fixture = std::env::var("OXWIRE_FIXTURE_CASE");
    let page_context = fixture.as_deref() == Ok("page-context");
    let uploads = fixture.as_deref() == Ok("uploads");
    let streaming = fixture.as_deref() == Ok("streaming");
    let pagination = fixture.as_deref() == Ok("pagination");
    let request_followups = fixture.as_deref() == Ok("request-followups");
    let lifecycle = fixture.as_deref() == Ok("lifecycle");
    let page_effects = fixture.as_deref() == Ok("page-effects");
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("APP_ENV", "production")
        .with_env(
            "APP_DEBUG",
            if std::env::var_os("OXWIRE_FIXTURE_DEBUG").is_some() {
                "true"
            } else {
                "false"
            },
        )
        .with_env("SESSION_DRIVER", "memory")
        .with_env("APP_URL", &origin)
        // Public key for this loopback-only browser fixture. Never use it in an app.
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_providers(move |providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| builder.region_view("counter-fixture::islands-shared"))
            }));
            let provider = OxwireServiceProvider::default();
            let provider = if page_context {
                use oxwire::PersistentMiddleware;
                provider
                    .update_middleware(page_context::UpdateRoute)
                    .set_persistent_middleware([
                        PersistentMiddleware::native(page_context::OriginalRoute::<1>),
                        PersistentMiddleware::native(page_context::OriginalRoute::<2>),
                    ])
            } else {
                provider
            };
            let provider = if lifecycle {
                provider
                    .on_request(|raw, request| {
                        assert!(!raw.is_empty());
                        for call in request
                            .components
                            .iter_mut()
                            .flat_map(|component| &mut component.calls)
                        {
                            if call.method == "gated"
                                && let oxwire::CallParams::Positional(args) = &mut call.params
                                && args.as_slice() == [json!(6)]
                            {
                                args[0] = json!(7);
                            }
                        }
                        Ok(())
                    })
                    .on_response(|payload| {
                        payload["fixtureHook"] = json!(true);
                        Ok(())
                    })
            } else {
                provider
            };
            let provider = if uploads {
                provider
                    .upload_middleware(uploads::UploadMiddleware)
                    .preview_signer(|file| async move {
                        assert_eq!(file.disk_name, "fixture-local");
                        if file.original_name != "pixel.png" {
                            return Ok(None);
                        }
                        assert_eq!(file.content_type, "image/png");
                        assert!(file.key.starts_with("fixture-tmp/"));
                        file.disk
                            .temporary_url(&file.key, file.expires_at)
                            .await
                            .map(Some)
                    })
            } else {
                provider
            };
            let provider = if request_followups {
                provider
                    .update_route_parameter(|request, name| request.route(name).map(str::to_owned))
                    .update_middleware(request_followups::UpdateRoute)
                    .script_middleware(request_followups::ScriptRoute)
            } else {
                provider
            };
            providers.add(provider);
        })
        .with_config(move |config, _| {
            let mut connection = laravel::config::database::ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "fixture".into();
            config.database.add_connection("fixture", connection);
            if pagination || page_effects {
                config.app.base_path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/counter-app").into();
            }
            let oxwire = config.section_mut::<OxwireConfig>();
            oxwire.csp = csp;
            if page_effects {
                oxwire.inject_assets = false;
                oxwire.show_progress_bar = false;
                oxwire
                    .script_tag_attributes
                    .insert("data-fixture-script".into(), serde_json::json!("fixture"));
            }
            if streaming {
                oxwire.max_output_bytes = 65_536;
                oxwire.max_download_bytes = 6;
            }
            if pagination {
                oxwire.pagination_theme = oxwire::PaginationTheme::Bootstrap;
            }
            if request_followups {
                oxwire.update_uri = Some("/{tenant}/fixture/actions".into());
                oxwire.script_uri = Some("/fixture/runtime.js".into());
            }
            if page_context {
                oxwire.update_uri = Some("/fixture/actions".into());
            }
            #[cfg(feature = "s3")]
            if let (Ok(endpoint), Ok(bucket), Ok(key), Ok(secret)) = (
                std::env::var("OXWIRE_FIXTURE_S3_ENDPOINT"),
                std::env::var("OXWIRE_FIXTURE_S3_BUCKET"),
                std::env::var("OXWIRE_FIXTURE_S3_KEY"),
                std::env::var("OXWIRE_FIXTURE_S3_SECRET"),
            ) {
                config.filesystems.add_disk(
                    "fixture-s3",
                    laravel::config::filesystems::S3Disk::new(bucket, "us-east-1")
                        .endpoint(endpoint)
                        .path_style()
                        .credentials(key, secret),
                );
                config.section_mut::<OxwireConfig>().temporary_file_upload.disk = Some("fixture-s3".into());
            }
            if let Some(directory) = std::env::var_os("OXWIRE_FIXTURE_STORAGE") {
                let disk = laravel::config::filesystems::LocalDisk::new(std::path::PathBuf::from(directory));
                if uploads {
                    config
                        .filesystems
                        .add_disk("fixture-local", disk.mount("/fixture-private"));
                    let temporary = &mut config.section_mut::<OxwireConfig>().temporary_file_upload;
                    temporary.disk = Some("fixture-local".into());
                    temporary.directory = "fixture-tmp".into();
                    temporary.max_upload_time = 3;
                    temporary.preview_mimes = vec!["png".into()];
                    temporary.rules = vec![oxwire::UploadRule::Image, oxwire::UploadRule::MaxKilobytes(1)];
                } else {
                    config.filesystems.add_disk("local", disk);
                }
            }
        })
        .with_views(|views, _| {
            views.namespace("counter-fixture", laravel::embed!("examples/counter-views"));
        })
        .with_routing(move |routing, _| {
            routing.web(move |routes| {
                if page_effects {
                    routes.get(
                        "/page-effects",
                        oxwire::page::<page_effects::PageEffects>().handler(),
                    );
                    routes.get("/page-effects-next", || async {
                        oxwire::view("counter-fixture::page-effects-next", ())
                    });
                    routes.get("/build/page-effects.js", || async {
                        Response::new("/* fixture module */").with_header("content-type", "text/javascript")
                    });
                    routes.get("/build/page-effects.css", || async {
                        Response::new("/* fixture stylesheet */").with_header("content-type", "text/css")
                    });
                }
                if request_followups {
                    routes.get("/{tenant}/request-followups", request_followups::page);
                }
                if page_context {
                    routes
                        .get(
                            "/page-context/{entry}/{amount}",
                            oxwire::page::<page_context::PageContext>().handler(),
                        )
                        .middleware(page_context::PageLocale(csp))
                        .middleware(page_context::OriginalRoute::<1>)
                        .middleware(page_context::OriginalRoute::<2>);
                }
                for (path, template) in [
                    ("/events", "counter-fixture::events-page"),
                    ("/blade-effects", "counter-fixture::blade-effects-page"),
                    ("/island-effects", "counter-fixture::island-effects-page"),
                    ("/layout-stacks", "counter-fixture::layout-stacks-page"),
                    ("/islands-inline", "counter-fixture::islands-inline-page"),
                    ("/islands-repeated", "counter-fixture::islands-repeated-page"),
                    ("/islands-nested", "counter-fixture::islands-nested-page"),
                    ("/nesting", "counter-fixture::nesting-page"),
                    ("/lazy", "counter-fixture::lazy-page"),
                    ("/model", "counter-fixture::model-page"),
                    #[cfg(feature = "database-sqlite")]
                    ("/pagination", "counter-fixture::pagination-page"),
                    #[cfg(feature = "database-sqlite")]
                    ("/pagination-local", "counter-fixture::pagination-local-page"),
                    ("/legacy", "counter-fixture::legacy-page"),
                    ("/lazy-bundle", "counter-fixture::lazy-bundle-page"),
                    ("/reactivity", "counter-fixture::reactivity-page"),
                    ("/slots", "counter-fixture::slots-page"),
                    ("/modelable", "counter-fixture::modelable-page"),
                    ("/action-effects", "counter-fixture::action-effects-page"),
                    ("/uploads", "counter-fixture::uploads-page"),
                    ("/uploads-s3", "counter-fixture::uploads-s3-page"),
                    ("/modules", "counter-fixture::modules-page"),
                    ("/streaming", "counter-fixture::streaming-page"),
                    ("/counter", "counter-fixture::page"),
                    ("/cart", "counter-fixture::cart-page"),
                    ("/checkout", "counter-fixture::checkout-page"),
                    ("/lifecycle", "counter-fixture::lifecycle-page"),
                    ("/preferences", "counter-fixture::preferences-page"),
                ] {
                    routes.get(path, move || async move {
                        let mut response = Response::new(oxwire::view(template, ()));
                        if csp {
                            response.headers_mut().insert(
                                "content-security-policy",
                                laravel::http::HeaderValue::from_static(
                                    "script-src 'self'; object-src 'none'; base-uri 'none'",
                                ),
                            );
                        }
                        response
                    });
                }
            });
        })
        .try_create()?;
    app.scope(async || -> oxwire::Result<()> {
        laravel::db::query!("CREATE TABLE fixture_rows (id INTEGER PRIMARY KEY, title TEXT NOT NULL)")
            .statement()
            .await?;
        laravel::db::query!("INSERT INTO fixture_rows VALUES (1, 'First'), (2, 'Second')")
            .statement()
            .await?;
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?;
    let router = OxwireServiceProvider::router(app)
        .await
        .map_err(|error| error.to_string())?;
    println!("OXWIRE_FIXTURE {origin}");
    axum::serve(listener, router).await?;
    Ok(())
}
