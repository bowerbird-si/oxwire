//! Action model bindings, authorization ordering and request-local route parameters.

#![cfg(feature = "testing")]

use std::{
    rc::Rc,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use laravel::{
    Application,
    config::Env,
    http::{Middleware, Next, Request, Response},
    model::model,
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{Model, OxwireConfig, OxwireServiceProvider, WireModel, prelude::*};

static LOADS: AtomicUsize = AtomicUsize::new(0);
static REPLAY_TAGS: LazyLock<Mutex<Vec<String>>> = LazyLock::new(|| Mutex::new(Vec::new()));

fn replay_tag_count(tag: &str) -> usize {
    REPLAY_TAGS
        .lock()
        .map(|tags| tags.iter().filter(|seen| seen.as_str() == tag).count())
        .unwrap_or(0)
}

struct Record(String);

impl WireModel for Record {
    type Key = String;

    fn wire_key(&self) -> String {
        self.0.clone()
    }

    async fn load(key: String) -> Result<Option<Self>> {
        LOADS.fetch_add(1, Ordering::Relaxed);
        Ok(matches!(key.as_str(), "visible" | "private" | "other-tenant" | "deleted").then_some(Self(key)))
    }

    async fn load_many(keys: Vec<String>) -> Result<Vec<Self>> {
        assert_eq!(scoped_tenant()?, "fruit & veg");
        tokio::task::yield_now().await;
        assert_eq!(scoped_tenant()?, "fruit & veg");
        let mut visible = Vec::new();
        for key in keys {
            if let Some(record) = Self::load(key).await?
                && !matches!(record.0.as_str(), "other-tenant" | "deleted")
            {
                visible.push(record);
            }
        }
        Ok(visible)
    }
}

type BoundRecord = Model<Record>;

// Compile-pass regression: the alias does not identify a model, and the
// decoded value cannot live across even an immediately-ready await.
type LocalString = LocalValue;

#[derive(Deserialize)]
struct LocalValue(#[serde(deserialize_with = "local_value")] Rc<String>);

fn local_value<'de, D: serde::Deserializer<'de>>(value: D) -> std::result::Result<Rc<String>, D::Error> {
    String::deserialize(value).map(Rc::new)
}

#[model]
#[derive(WireModel)]
struct FrameworkPost {
    id: i64,
    owner_id: i64,
}

#[derive(Clone, laravel::auth::Authenticatable)]
struct PostUser {
    id: i64,
    password: Option<laravel::hash::PasswordHash>,
    remember_token: Option<laravel::auth::RememberToken>,
}

tokio::task_local! { static ACTIVE_TENANT: String; }

struct GlobalTenant;

impl Middleware for GlobalTenant {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        let tenant = request.header("x-active-tenant").unwrap_or_default().to_owned();
        Ok(ACTIVE_TENANT.scope(tenant, next.run(request)).await)
    }
}

struct ExpectUpdateTenant(&'static str);

impl Middleware for ExpectUpdateTenant {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        assert_eq!(request.route("tenant"), Some(self.0));
        Ok(next.run(request).await)
    }
}

fn scoped_tenant() -> Result<String> {
    ACTIVE_TENANT
        .try_with(Clone::clone)
        .map_err(|error| laravel::Error::new(500, error))
}

#[oxwire::component(template = "<div>{{ selected }}</div>")]
#[derive(Serialize, Deserialize, Default)]
struct Picker {
    selected: String,
}

async fn permitted(_: &mut Cx, row: &BoundRecord) -> bool {
    row.get().is_ok_and(|record| record.0 == "visible")
}

async fn denied(_: &mut Cx) -> bool {
    false
}

#[oxwire::actions]
impl Picker {
    pub fn local(&mut self, label: LocalString) -> String {
        label.0.as_str().to_owned()
    }

    #[json]
    pub fn select_json(&mut self, row: Model<Record>) -> Result<String> {
        Ok(row.get()?.0.clone())
    }

    // Compile-check the consuming framework delete pattern from the guide.
    pub async fn delete(&mut self, post: Model<FrameworkPost>, #[cx] cx: &mut Cx) -> Result<()> {
        let post = post.get()?;
        cx.authorize(
            |user: &PostUser, owner_id: i64| user.id == owner_id,
            post.owner_id,
        )
        .await?;
        (*post).clone().delete().await?;
        Ok(())
    }

    pub fn mount(&mut self) -> Result<()> {
        self.selected = scoped_tenant()?;
        Ok(())
    }

    pub fn ordinary(&mut self) -> Result<String> {
        scoped_tenant()
    }

    pub fn record_replay(&mut self, tag: String) -> String {
        if let Ok(mut tags) = REPLAY_TAGS.lock() {
            tags.push(tag.clone());
        }
        tag
    }

    pub async fn streaming(&mut self, #[cx] cx: &mut Cx) -> Result<String> {
        cx.stream("tenant").append(scoped_tenant()?).await?;
        tokio::task::yield_now().await;
        scoped_tenant()
    }

    #[authorize(permitted, row)]
    pub fn select(&mut self, row: BoundRecord, suffix: String) -> Result<()> {
        self.selected = format!("{}{}", row.get()?.0, suffix);
        Ok(())
    }

    #[authorize(denied)]
    pub fn forbidden(&mut self, row: Model<Record>) {
        self.selected.clone_from(row.key());
    }

    pub fn optional(&mut self, row: Option<BoundRecord>) -> Result<String> {
        Ok(row
            .map(|row| row.get().map(|record| record.0.clone()))
            .transpose()?
            .unwrap_or_default())
    }
}

#[test]
fn action_models_load_only_for_well_formed_calls_and_require_separate_authorization()
-> std::result::Result<(), serde_json::Error> {
    oxwire::test::run(async {
        let app = app(|_| {});
        let mut picker = oxwire::test::<Picker>(&app)
            .with_route_params([("tenant", "fruit & veg")])
            .with_headers([("x-active-tenant", "fruit & veg")])
            .mount(())
            .await;
        picker.assert_ok().assert_set("selected", "fruit & veg");
        picker
            .call("ordinary", ())
            .await
            .assert_ok()
            .assert_returned("fruit & veg");
        picker
            .call("streaming", ())
            .await
            .assert_ok()
            .assert_returned("fruit & veg");
        assert_eq!(picker.response().headers()["x-livewire-stream"], "1");
        picker
            .call("local", json!(["local value"]))
            .await
            .assert_ok()
            .assert_returned("local value");
        picker
            .call("forbidden", json!(["private"]))
            .await
            .assert_forbidden();
        assert_eq!(LOADS.load(Ordering::Relaxed), 0);
        picker
            .call("select", json!(["visible", 42]))
            .await
            .assert_status(419);
        picker
            .call("select", json!(["visible", "", "extra"]))
            .await
            .assert_status(419);
        picker
            .call("select", json!([{"key":"visible"}, ""]))
            .await
            .assert_status(419);
        assert_eq!(LOADS.load(Ordering::Relaxed), 0);

        picker
            .call("select", json!({"row": "visible", "suffix": "!"}))
            .await
            .assert_ok()
            .assert_see("visible!");
        picker
            .call("select", json!(["private", "!"]))
            .await
            .assert_forbidden();
        picker
            .call("select", json!(["missing", "!"]))
            .await
            .assert_not_found();
        assert_eq!(LOADS.load(Ordering::Relaxed), 3);

        picker
            .call("optional", json!([]))
            .await
            .assert_ok()
            .assert_returned("");
        picker
            .call("optional", json!([null]))
            .await
            .assert_ok()
            .assert_returned("");
        assert_eq!(LOADS.load(Ordering::Relaxed), 3);
        picker
            .call("optional", json!(["visible"]))
            .await
            .assert_ok()
            .assert_returned("visible");
        picker
            .call("optional", json!(["missing"]))
            .await
            .assert_not_found();
        assert_eq!(LOADS.load(Ordering::Relaxed), 5);
        for key in ["other-tenant", "deleted"] {
            picker.call("select", json!([key, "!"])).await.assert_not_found();
        }
        picker
            .call("select_json", json!(["other-tenant"]))
            .await
            .assert_ok()
            .assert_returned(Value::Null);
        let response: Value = serde_json::from_str(picker.response().body())?;
        assert_eq!(
            response["components"][0]["effects"]["returnsMeta"],
            json!([{"status": 404}])
        );
        Ok(())
    })
}

fn app(register: impl FnOnce(&mut laravel::routing::Router) + 'static) -> Application {
    app_with_update_tenant("fruit & veg", register)
}

fn app_with_update_tenant(
    expected_tenant: &'static str,
    register: impl FnOnce(&mut laravel::routing::Router) + 'static,
) -> Application {
    Application::configure()
        .replace_env(Env::default())
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_env("SESSION_DRIVER", "memory")
        .with_middleware(|global, _| {
            global.prepend(GlobalTenant);
        })
        .with_providers(move |providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(
                OxwireServiceProvider::default()
                    .update_route_parameter(|request, name| request.route(name).map(str::to_owned))
                    .update_middleware(ExpectUpdateTenant(expected_tenant)),
            );
        })
        .with_config(|config, _| {
            config.section_mut::<OxwireConfig>().update_uri = Some("/{tenant}/actions".into());
        })
        .with_routing(move |routing, _| {
            routing.web(register);
        })
        .create()
}

#[test]
fn parameterized_update_is_not_advertised_when_shadowed_or_unresolved() {
    oxwire::test::run(async {
        // Under per-method routing, a literal GET does not hide the update POST.
        let _ = OxwireServiceProvider::router(app(|routes| {
            routes.get("/reports/actions", || async { "Get only" });
        }))
        .await
        .expect("a literal GET route must not shadow the update POST");

        let Err(error) = OxwireServiceProvider::router(app(|routes| {
            routes.post("/reports/actions", || async { "Not Livewire" });
        }))
        .await
        else {
            panic!("a literal POST route hides the update POST");
        };
        assert_eq!(error.status().as_u16(), 500);
        assert!(error.to_string().contains("/reports/actions"));

        oxwire::test::<Picker>(&app(|_| {}))
            .mount(())
            .await
            .assert_status(500);
    });
}

#[test]
fn api_fallback_does_not_shadow_parameterized_update_route() -> Result<()> {
    oxwire::test::run(async {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "https://example.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_middleware(|global, _| {
                global.prepend(GlobalTenant);
            })
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(
                    OxwireServiceProvider::default()
                        .update_route_parameter(|request, name| request.route(name).map(str::to_owned))
                        .update_middleware(ExpectUpdateTenant("api")),
                );
            })
            .with_config(|config, _| {
                config.section_mut::<OxwireConfig>().update_uri = Some("/{tenant}/actions".into());
            })
            .with_routing(|routing, _| {
                routing.api(|api| {
                    api.get("/status", || async { "ok" });
                });
            })
            .create();

        assert!(
            app.routes().iter().any(|route| route.uri == "/api/{fallback}"
                && route.handler == "laravel::routing::table::not_found"),
            "Laravel 0.3 API route files must register the built-in /api/{{fallback}}"
        );

        let _ = OxwireServiceProvider::router(app.clone()).await?;

        let mut picker = oxwire::test::<Picker>(&app)
            .with_route_params([("tenant", "api")])
            .with_headers([("x-active-tenant", "routed")])
            .mount(())
            .await;
        picker.assert_ok();
        picker
            .call("ordinary", ())
            .await
            .assert_ok()
            .assert_returned("routed");

        let safe_get = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "https://example.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_config(|config, _| {
                config.section_mut::<OxwireConfig>().update_uri = Some("/{tenant}/actions".into());
            })
            .with_routing(|routing, _| {
                routing.api(|api| {
                    api.get("/actions", || async { "get-only api route" });
                });
            })
            .create();
        let _ = OxwireServiceProvider::router(safe_get).await?;

        let conflicting = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "https://example.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_config(|config, _| {
                config.section_mut::<OxwireConfig>().update_uri = Some("/{tenant}/actions".into());
            })
            .with_routing(|routing, _| {
                routing.api(|api| {
                    api.post("/actions", || async { "shadowing api route" });
                });
            })
            .create();
        let Err(error) = OxwireServiceProvider::router(conflicting).await else {
            panic!("an ordinary POST /api/actions route must still fail preflight");
        };
        assert_eq!(error.status().as_u16(), 500);
        assert!(error.to_string().contains("/api/actions"));
        Ok(())
    })
}

#[test]
fn update_preflight_checks_only_paths_oxwire_can_advertise() -> Result<()> {
    oxwire::test::run(async {
        // These literals match their raw path, not the canonical URL that
        // Oxwire generates. An encoded slash is not a valid tenant value,
        // but the literal string "%2F" is and gets its percent sign escaped.
        for (literal, tenant) in [
            ("/reports+archive/actions", "reports+archive"),
            ("/reports%2barchive/actions", "reports+archive"),
            ("/reports+archive/actions", "reports%2Barchive"),
            ("/reports%2Farchive/actions", "reports%2Farchive"),
            ("/reports+archive/actions", "café archive"),
        ] {
            let app = app_with_update_tenant(tenant, move |routes| {
                routes.post(literal, || async { "Not Livewire" });
            });
            let mut picker = oxwire::test::<Picker>(&app)
                .with_route_params([("tenant", tenant)])
                .with_headers([("x-active-tenant", "routed")])
                .mount(())
                .await;
            picker.assert_ok();
            picker
                .call("ordinary", ())
                .await
                .assert_ok()
                .assert_returned("routed");
        }

        for (literal, encoded) in [
            ("/reports%2Barchive/actions", "/reports%2Barchive/actions"),
            ("/reports%252Barchive/actions", "/reports%252Barchive/actions"),
            ("/reports%252Farchive/actions", "/reports%252Farchive/actions"),
            ("/reports archive/actions", "/reports%20archive/actions"),
            ("/café/actions", "/caf%C3%A9/actions"),
        ] {
            let Err(error) = OxwireServiceProvider::router(app(move |routes| {
                routes.post(literal, || async { "Not Livewire" });
            }))
            .await
            else {
                panic!("{literal} hides the encoded update URL {encoded}");
            };
            assert_eq!(error.status().as_u16(), 500);
            assert!(error.to_string().contains(&format!("shadowed at {encoded}")));
        }
        Ok(())
    })
}

#[test]
fn mount_refuses_a_named_domain_prefixed_catch_all_missed_at_boot()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use axum::{
        body::{Body, to_bytes},
        http::Request as HttpRequest,
    };
    use tower::ServiceExt as _;

    oxwire::test::run(async {
        const HOST: &str = "blue.example.test";
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("APP_URL", format!("http://{HOST}"))
            .with_env("SESSION_DRIVER", "memory")
            .with_middleware(|global, _| {
                global.prepend(GlobalTenant);
            })
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(
                    OxwireServiceProvider::default()
                        .update_route_parameter(|request, name| request.route(name).map(str::to_owned)),
                );
            })
            .with_config(|config, _| {
                let config = config.section_mut::<OxwireConfig>();
                config.update_uri = Some("/{tenant}/actions".into());
                config.inject_assets = false;
            })
            .with_views(|views, _| {
                views.namespace("request-followups", laravel::embed!("tests/views"));
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get(
                        "/page/{tenant}/show",
                        oxwire::page::<Picker>()
                            .layout("request-followups::guard-layout")
                            .handler(),
                    );
                });
                routing.routes(|routes| {
                    // Place the shadowing route beyond BOOT_ROUTE_LIMIT so boot
                    // preflight skips it and mount-time resolution must catch it.
                    for i in 0..1030 {
                        routes.get(&format!("/filler/{i}"), || async { "filler" });
                    }
                    routes.domain(HOST).group(|routes| {
                        routes.post("/pre-{*rest}", |request: Request| async move {
                            assert_eq!(request.route("rest"), Some("/actions"));
                            Response::default().with_header("x-shadow-handler", "yes")
                        });
                    });
                });
            })
            .try_create()?;
        let router = OxwireServiceProvider::router(app).await?;
        let real_post = router
            .clone()
            .oneshot(HttpRequest::post(format!("http://{HOST}/pre-/actions")).body(Body::empty())?)
            .await?;
        assert_eq!(real_post.headers()["x-shadow-handler"], "yes");

        for (tenant, expected) in [("acme", 200), ("pre-", 500)] {
            let page = router
                .clone()
                .oneshot(HttpRequest::get(format!("http://{HOST}/page/{tenant}/show")).body(Body::empty())?)
                .await?;
            assert_eq!(page.status().as_u16(), expected);
            let html = String::from_utf8(to_bytes(page.into_body(), 1_000_000).await?.to_vec())?;
            assert_eq!(html.contains("wire:snapshot"), expected == 200);
            assert!(!html.contains("data-update-uri"));
        }
        Ok(())
    })
}

#[test]
fn update_preflight_treats_ambiguous_routes_as_competitors() -> Result<()> {
    oxwire::test::run(async {
        let trailing = app(|routes| {
            routes.any("/reports/{fallback}", || async { "Ordinary any route" });
            routes.fallback(|| async { "Real fallback" });
        });
        let Err(error) = OxwireServiceProvider::router(trailing).await else {
            panic!("the trailing ordinary route could take the update POST");
        };
        assert_eq!(error.status().as_u16(), 500);
        assert!(error.to_string().contains("/reports/actions"));

        let optional_get = app(|routes| {
            routes.get("/reports/actions/{view?}", || async { "Report" });
        });
        let _ = OxwireServiceProvider::router(optional_get).await?;

        let optional_post = app(|routes| {
            routes.post("/reports/actions/{view?}", || async { "Report" });
        });
        let Err(error) = OxwireServiceProvider::router(optional_post).await else {
            panic!("the shortened optional POST route takes the update path");
        };
        assert!(error.to_string().contains("/reports/actions"));

        let domain = app(|routes| {
            routes.domain("reports.example.test").group(|routes| {
                routes.post("/{*path}", || async { "Named domain takes priority" });
            });
        });
        let Err(error) = OxwireServiceProvider::router(domain).await else {
            panic!("a named domain POST wins even with a less specific path");
        };
        assert!(error.to_string().contains("shadowed"));

        // An identical path with only GET and an ordinary less-specific
        // path do not hide the POST. Nor does an unrelated real fallback.
        let safe = app(|routes| {
            routes.get("/{tenant}/actions", || async { "Same path, different method" });
            routes.any("/{tenant}/{page}", || async { "Less specific route" });
            routes.fallback(|| async { "Real fallback" });
        });
        let _router = OxwireServiceProvider::router(safe).await?;
        Ok(())
    })
}

fn html_attr(
    html: &str,
    name: &str,
) -> std::result::Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let marker = format!("{name}=\"");
    let rest = html
        .split_once(&marker)
        .ok_or_else(|| format!("missing attribute {name}"))?
        .1;
    let value = rest
        .split_once('"')
        .ok_or_else(|| format!("unterminated attribute {name}"))?
        .0;
    Ok(value
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&"))
}

fn cookie_header(headers: &axum::http::HeaderMap) -> String {
    headers
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|cookie| cookie.split(';').next())
        .collect::<Vec<_>>()
        .join("; ")
}

#[test]
fn replay_rejects_snapshot_when_ambiguous_trailing_get_takes_the_page_route()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use axum::{
        body::{Body, to_bytes},
        http::Request as HttpRequest,
    };
    use serde_json::json;
    use tower::ServiceExt as _;

    oxwire::test::run(async {
        const HOST: &str = "blue.example.test";
        let build = |with_trailing_get: bool| -> std::result::Result<Application, Box<dyn std::error::Error + Send + Sync>> {
            Ok(Application::configure()
                .replace_env(Env::default())
                .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
                .with_env("APP_URL", format!("http://{HOST}"))
                .with_env("SESSION_DRIVER", "cookie")
                .with_middleware(|global, _| {
                    global.prepend(GlobalTenant);
                })
                .with_providers(|providers| {
                    providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                    providers.add(OxwireServiceProvider::default());
                })
                .with_config(|config, _| {
                    let wire = config.section_mut::<OxwireConfig>();
                    wire.release = "replay-release-1".into();
                })
                .with_views(|views, _| {
                    views.namespace("request-followups", laravel::embed!("tests/views"));
                })
                .with_routing(move |routing, _| {
                    routing.web(move |routes| {
                        routes.get(
                            "/{section}/{item}",
                            oxwire::page::<Picker>()
                                .layout("request-followups::guard-layout")
                                .handler(),
                        );
                        if with_trailing_get {
                            routes.get("/reports/{fallback}", || async {
                                Response::default().with_header("x-new-route", "reports")
                            });
                            routes.fallback(|| async { "fallback" });
                        }
                    });
                })
                .try_create()?)
        };

        let router_one = OxwireServiceProvider::router(build(false)?).await?;
        let app_two = build(true)?;
        let router_two = OxwireServiceProvider::router(app_two).await?;

        // Confirm Laravel itself dispatches /reports/q1 to the newly added trailing GET route.
        let routed_new = router_two
            .clone()
            .oneshot(HttpRequest::get(format!("http://{HOST}/reports/q1")).body(Body::empty())?)
            .await?;
        assert_eq!(routed_new.status().as_u16(), 200);
        assert_eq!(
            routed_new
                .headers()
                .get("x-new-route")
                .and_then(|value| value.to_str().ok()),
            Some("reports")
        );

        let mount = |path: &str| {
            let router = router_one.clone();
            let path = path.to_owned();
            async move {
                let response = router
                    .oneshot(HttpRequest::get(format!("http://{HOST}{path}")).body(Body::empty())?)
                    .await?;
                assert_eq!(response.status().as_u16(), 200);
                let cookie = cookie_header(response.headers());
                let html = String::from_utf8(to_bytes(response.into_body(), 1_000_000).await?.to_vec())?;
                let csrf = html_attr(&html, "data-csrf")?;
                let snapshot = html_attr(&html, "wire:snapshot")?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>((cookie, csrf, snapshot))
            }
        };

        let (reports_cookie, reports_csrf, reports_snapshot) = mount("/reports/q1").await?;
        let (finance_cookie, finance_csrf, finance_snapshot) = mount("/finance/q1").await?;

        let send_update = |cookie: String, csrf: String, snapshot: String, tag: &'static str| {
            let router = router_two.clone();
            async move {
                let payload = json!({
                    "_token": csrf,
                    "components": [{
                        "snapshot": snapshot,
                        "updates": {},
                        "calls": [{"method": "record_replay", "params": [tag], "metadata": {}}]
                    }]
                })
                .to_string();
                let request = HttpRequest::post(format!("http://{HOST}/oxwire/update"))
                    .header("cookie", cookie)
                    .header("content-type", "application/json")
                    .header("x-livewire", "1")
                    .body(Body::from(payload))?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(router.oneshot(request).await?)
            }
        };

        let hijacked = send_update(
            reports_cookie,
            reports_csrf,
            reports_snapshot,
            "ambiguous-reports",
        )
        .await?;
        assert_eq!(hijacked.status().as_u16(), 404);
        assert_eq!(
            replay_tag_count("ambiguous-reports"),
            0,
            "action must not run when an ambiguous trailing GET overtakes the signed page route"
        );

        let unaffected = send_update(
            finance_cookie,
            finance_csrf,
            finance_snapshot,
            "ambiguous-finance",
        )
        .await?;
        assert_eq!(unaffected.status().as_u16(), 200);
        assert_eq!(replay_tag_count("ambiguous-finance"), 1);
        Ok(())
    })
}

#[test]
fn mount_refuses_ambiguous_trailing_get_shadowing_update_beyond_boot_limit()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use axum::{
        body::{Body, to_bytes},
        http::Request as HttpRequest,
    };
    use tower::ServiceExt as _;

    oxwire::test::run(async {
        const HOST: &str = "blue.example.test";
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("APP_URL", format!("http://{HOST}"))
            .with_env("SESSION_DRIVER", "memory")
            .with_middleware(|global, _| {
                global.prepend(GlobalTenant);
            })
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(
                    OxwireServiceProvider::default()
                        .update_route_parameter(|request, name| request.route(name).map(str::to_owned)),
                );
            })
            .with_config(|config, _| {
                let config = config.section_mut::<OxwireConfig>();
                config.update_uri = Some("/{tenant}/actions".into());
                config.inject_assets = false;
            })
            .with_views(|views, _| {
                views.namespace("request-followups", laravel::embed!("tests/views"));
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get(
                        "/page/{tenant}/show",
                        oxwire::page::<Picker>()
                            .layout("request-followups::guard-layout")
                            .handler(),
                    );
                });
                routing.api(|api| {
                    api.get("/status", || async { "ok" });
                });
                routing.routes(|routes| {
                    for i in 0..1030 {
                        routes.get(&format!("/filler/{i}"), || async { "filler" });
                    }
                    routes.any("/reports/{fallback}", || async {
                        Response::default().with_header("x-shadow-any", "yes")
                    });
                    routes.fallback(|| async { "real fallback" });
                });
            })
            .try_create()?;

        let router = OxwireServiceProvider::router(app).await?;
        // Confirm Laravel selects the trailing ANY /reports/{fallback} for POST /reports/actions.
        let shadowed_post = router
            .clone()
            .oneshot(HttpRequest::post(format!("http://{HOST}/reports/actions")).body(Body::empty())?)
            .await?;
        assert_eq!(shadowed_post.status().as_u16(), 200);
        assert_eq!(
            shadowed_post
                .headers()
                .get("x-shadow-any")
                .and_then(|value| value.to_str().ok()),
            Some("yes")
        );

        for (tenant, expected) in [("reports", 500), ("acme", 200), ("api", 200)] {
            let page = router
                .clone()
                .oneshot(HttpRequest::get(format!("http://{HOST}/page/{tenant}/show")).body(Body::empty())?)
                .await?;
            assert_eq!(page.status().as_u16(), expected, "tenant {tenant}");
            let html = String::from_utf8(to_bytes(page.into_body(), 1_000_000).await?.to_vec())?;
            assert_eq!(html.contains("wire:snapshot"), expected == 200, "tenant {tenant}");
            assert!(!html.contains("data-update-uri"));
        }
        Ok(())
    })
}

#[test]
fn replay_allows_generic_page_when_named_domain_literal_masks_trailing_get()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use axum::{
        body::{Body, to_bytes},
        http::Request as HttpRequest,
    };
    use serde_json::json;
    use tower::ServiceExt as _;

    oxwire::test::run(async {
        const HOST: &str = "blue.example.test";
        let build = |with_named_domain: bool| -> std::result::Result<Application, Box<dyn std::error::Error + Send + Sync>> {
            Ok(Application::configure()
                .replace_env(Env::default())
                .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
                .with_env("APP_URL", format!("http://{HOST}"))
                .with_env("SESSION_DRIVER", "cookie")
                .with_middleware(|global, _| {
                    global.prepend(GlobalTenant);
                })
                .with_providers(|providers| {
                    providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                    providers.add(OxwireServiceProvider::default());
                })
                .with_config(|config, _| {
                    config.section_mut::<OxwireConfig>().release = "masked-domain-release".into();
                })
                .with_views(|views, _| {
                    views.namespace("request-followups", laravel::embed!("tests/views"));
                })
                .with_routing(move |routing, _| {
                    routing.web(|routes| {
                        routes.get(
                            "/reports/q1",
                            oxwire::page::<Picker>()
                                .layout("request-followups::guard-layout")
                                .handler(),
                        );
                        routes.get(
                            "/reports/q2",
                            oxwire::page::<Picker>()
                                .layout("request-followups::guard-layout")
                                .handler(),
                        );
                        routes.get(
                            "/finance/q1",
                            oxwire::page::<Picker>()
                                .layout("request-followups::guard-layout")
                                .handler(),
                        );
                    });
                    if with_named_domain {
                        routing.routes(|routes| {
                            routes.domain(HOST).group(|routes| {
                                routes.post("/reports/q1", || async { "named domain post" });
                                routes.get("/reports/{fallback}", || async {
                                    Response::default().with_header("x-named-get", "yes")
                                });
                            });
                            routes.fallback(|| async { "fallback" });
                        });
                    }
                })
                .try_create()?)
        };

        let router_before = OxwireServiceProvider::router(build(false)?).await?;
        let router_after = OxwireServiceProvider::router(build(true)?).await?;

        // Under per-method routing, named-domain POST /reports/q1 does NOT mask
        // named-domain GET /reports/{fallback}: Laravel serves the named-domain GET
        // on both /reports/q1 and /reports/q2, so snapshots mounted before the
        // named-domain route was added must be rejected with 404 for both paths.
        for path in ["/reports/q1", "/reports/q2"] {
            let routed = router_after
                .clone()
                .oneshot(HttpRequest::get(format!("http://{HOST}{path}")).body(Body::empty())?)
                .await?;
            assert_eq!(routed.status().as_u16(), 200);
            assert_eq!(
                routed
                    .headers()
                    .get("x-named-get")
                    .and_then(|value| value.to_str().ok()),
                Some("yes"),
                "path {path}"
            );
        }

        let mount_before = |host: &'static str, path: &'static str| {
            let router = router_before.clone();
            async move {
                let page = router
                    .oneshot(HttpRequest::get(format!("http://{host}{path}")).body(Body::empty())?)
                    .await?;
                assert_eq!(page.status().as_u16(), 200);
                let cookie = cookie_header(page.headers());
                let html = String::from_utf8(to_bytes(page.into_body(), 1_000_000).await?.to_vec())?;
                let csrf = html_attr(&html, "data-csrf")?;
                let snapshot = html_attr(&html, "wire:snapshot")?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>((cookie, csrf, snapshot))
            }
        };

        let (q1_cookie, q1_csrf, q1_snapshot) = mount_before(HOST, "/reports/q1").await?;
        let (q2_cookie, q2_csrf, q2_snapshot) = mount_before(HOST, "/reports/q2").await?;
        let (other_cookie, other_csrf, other_snapshot) = mount_before(HOST, "/finance/q1").await?;

        let send_update =
            |host: &'static str, cookie: String, csrf: String, snapshot: String, tag: &'static str| {
                let router = router_after.clone();
                async move {
                    let payload = json!({
                        "_token": csrf,
                        "components": [{
                            "snapshot": snapshot,
                            "updates": {},
                            "calls": [{"method": "record_replay", "params": [tag], "metadata": {}}]
                        }]
                    })
                    .to_string();
                    let request = HttpRequest::post(format!("http://{host}/oxwire/update"))
                        .header("cookie", cookie)
                        .header("content-type", "application/json")
                        .header("x-livewire", "1")
                        .body(Body::from(payload))?;
                    Ok::<_, Box<dyn std::error::Error + Send + Sync>>(router.oneshot(request).await?)
                }
            };

        let q1_update = send_update(HOST, q1_cookie, q1_csrf, q1_snapshot, "masked-q1").await?;
        assert_eq!(q1_update.status().as_u16(), 404);
        assert_eq!(replay_tag_count("masked-q1"), 0);

        let q2_update = send_update(HOST, q2_cookie, q2_csrf, q2_snapshot, "masked-q2").await?;
        assert_eq!(q2_update.status().as_u16(), 404);
        assert_eq!(replay_tag_count("masked-q2"), 0);

        let other_update = send_update(
            HOST,
            other_cookie,
            other_csrf,
            other_snapshot,
            "unmatched-path-q1",
        )
        .await?;
        assert_eq!(other_update.status().as_u16(), 200);
        assert_eq!(replay_tag_count("unmatched-path-q1"), 1);
        Ok(())
    })
}

#[test]
fn replay_ignores_application_fallbacks_after_verified_api_fallback()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use axum::{
        body::{Body, to_bytes},
        http::Request as HttpRequest,
    };
    use serde_json::json;
    use tower::ServiceExt as _;

    oxwire::test::run(async {
        const HOST: &str = "blue.example.test";
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("APP_URL", format!("http://{HOST}"))
            .with_env("SESSION_DRIVER", "cookie")
            .with_middleware(|global, _| {
                global.prepend(GlobalTenant);
            })
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_views(|views, _| {
                views.namespace("request-followups", laravel::embed!("tests/views"));
            })
            .with_routing(|routing, _| {
                routing.api(|api| {
                    api.get("/status", || async { "ok" });
                });
                routing.web(|routes| {
                    routes.get(
                        "/{section}/{item}",
                        oxwire::page::<Picker>()
                            .layout("request-followups::guard-layout")
                            .handler(),
                    );
                    routes.prefix("/reports").group(|routes| {
                        routes.fallback(|| async { "reports fallback" });
                    });
                });
            })
            .try_create()?;

        let api_fb = app
            .routes()
            .iter()
            .position(|route| {
                route.uri == "/api/{fallback}" && route.handler == "laravel::routing::table::not_found"
            })
            .ok_or("missing verified /api/{fallback}")?;
        let reports_fb = app
            .routes()
            .iter()
            .position(|route| route.uri == "/reports/{fallback}")
            .ok_or("missing /reports/{fallback}")?;
        assert!(api_fb < reports_fb);

        let router = OxwireServiceProvider::router(app).await?;
        let page = router
            .clone()
            .oneshot(HttpRequest::get(format!("http://{HOST}/reports/q1")).body(Body::empty())?)
            .await?;
        assert_eq!(page.status().as_u16(), 200);
        let cookie = cookie_header(page.headers());
        let html = String::from_utf8(to_bytes(page.into_body(), 1_000_000).await?.to_vec())?;
        let csrf = html_attr(&html, "data-csrf")?;
        let snapshot = html_attr(&html, "wire:snapshot")?;

        let payload = json!({
            "_token": csrf,
            "components": [{
                "snapshot": snapshot,
                "updates": {},
                "calls": [{"method": "record_replay", "params": ["after-api-fallback"], "metadata": {}}]
            }]
        })
        .to_string();
        let update = router
            .oneshot(
                HttpRequest::post(format!("http://{HOST}/oxwire/update"))
                    .header("cookie", cookie)
                    .header("content-type", "application/json")
                    .header("x-livewire", "1")
                    .body(Body::from(payload))?,
            )
            .await?;
        assert_eq!(update.status().as_u16(), 200);
        assert_eq!(replay_tag_count("after-api-fallback"), 1);
        Ok(())
    })
}

#[test]
fn equal_shape_prefixed_fallback_does_not_block_update_preflight_or_dispatch() -> Result<()> {
    oxwire::test::run(async {
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "https://example.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_middleware(|global, _| {
                global.prepend(GlobalTenant);
            })
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(
                    OxwireServiceProvider::default()
                        .update_route_parameter(|request, name| request.route(name).map(str::to_owned))
                        .update_middleware(ExpectUpdateTenant("acme")),
                );
            })
            .with_config(|config, _| {
                config.section_mut::<OxwireConfig>().update_uri = Some("/actions/{tenant}".into());
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.prefix("/actions").group(|routes| {
                        routes.fallback(|| async { "actions fallback" });
                    });
                });
            })
            .create();

        assert!(
            app.routes()
                .iter()
                .any(|route| route.uri == "/actions/{fallback}")
        );
        let _ = OxwireServiceProvider::router(app.clone()).await?;

        let mut picker = oxwire::test::<Picker>(&app)
            .with_route_params([("tenant", "acme")])
            .with_headers([("x-active-tenant", "routed")])
            .mount(())
            .await;
        picker.assert_ok();
        picker
            .call("ordinary", ())
            .await
            .assert_ok()
            .assert_returned("routed");
        Ok(())
    })
}

#[test]
fn web_only_prefixed_fallback_allows_updates_while_ordinary_trailing_get_still_shadows()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use axum::{
        body::{Body, to_bytes},
        http::Request as HttpRequest,
    };
    use serde_json::json;
    use tower::ServiceExt as _;

    oxwire::test::run(async {
        const HOST: &str = "blue.example.test";
        let web_only = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("APP_URL", format!("http://{HOST}"))
            .with_env("SESSION_DRIVER", "cookie")
            .with_middleware(|global, _| {
                global.prepend(GlobalTenant);
            })
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_views(|views, _| {
                views.namespace("request-followups", laravel::embed!("tests/views"));
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get(
                        "/{section}/{item}",
                        oxwire::page::<Picker>()
                            .layout("request-followups::guard-layout")
                            .handler(),
                    );
                    routes.prefix("/reports").group(|routes| {
                        routes.fallback(|| async { "web-only reports fallback" });
                    });
                });
            })
            .try_create()?;

        assert!(
            web_only
                .routes()
                .iter()
                .all(|route| route.uri != "/api/{fallback}"),
            "web-only app has no API fallback marker"
        );
        let router = OxwireServiceProvider::router(web_only).await?;
        let page = router
            .clone()
            .oneshot(HttpRequest::get(format!("http://{HOST}/reports/q1")).body(Body::empty())?)
            .await?;
        assert_eq!(page.status().as_u16(), 200);
        let cookie = cookie_header(page.headers());
        let html = String::from_utf8(to_bytes(page.into_body(), 1_000_000).await?.to_vec())?;
        let csrf = html_attr(&html, "data-csrf")?;
        let snapshot = html_attr(&html, "wire:snapshot")?;

        let payload = json!({
            "_token": csrf,
            "components": [{
                "snapshot": snapshot,
                "updates": {},
                "calls": [{"method": "record_replay", "params": ["web-only-fallback"], "metadata": {}}]
            }]
        })
        .to_string();
        let update = router
            .oneshot(
                HttpRequest::post(format!("http://{HOST}/oxwire/update"))
                    .header("cookie", cookie)
                    .header("content-type", "application/json")
                    .header("x-livewire", "1")
                    .body(Body::from(payload))?,
            )
            .await?;
        assert_eq!(update.status().as_u16(), 200);
        assert_eq!(replay_tag_count("web-only-fallback"), 1);

        // With `/{tenant}/actions`, a web-only prefixed fallback or GET-only
        // route allows startup under per-method routing, whereas an ordinary
        // POST-accepting `/reports/{fallback}` route still blocks startup.
        let allowed_update = app(|routes| {
            routes.prefix("/reports").group(|routes| {
                routes.fallback(|| async { "web-only reports fallback" });
            });
        });
        let _ = OxwireServiceProvider::router(allowed_update).await?;

        let allowed_get = app(|routes| {
            routes.get("/reports/{fallback}", || async { "ordinary trailing get" });
            routes.fallback(|| async { "real fallback" });
        });
        let _ = OxwireServiceProvider::router(allowed_get).await?;

        let shadowed_update = app(|routes| {
            routes.any("/reports/{fallback}", || async { "ordinary trailing any" });
            routes.fallback(|| async { "real fallback" });
        });
        let Err(error) = OxwireServiceProvider::router(shadowed_update).await else {
            panic!("ordinary ANY /reports/{{fallback}} must still block conflicting update URL");
        };
        assert_eq!(error.status().as_u16(), 500);
        assert!(error.to_string().contains("/reports/actions"));
        Ok(())
    })
}
