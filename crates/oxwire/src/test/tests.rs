use std::panic::{AssertUnwindSafe, catch_unwind};

use futures_util::FutureExt as _;
use laravel::{
    auth::{Auth, Authenticatable, RememberToken, UserProvider},
    config::Env,
    hash::PasswordHash,
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use serde::Deserialize;

use super::*;

#[derive(Clone, Authenticatable)]
struct Member {
    id: i64,
    password: Option<PasswordHash>,
    remember_token: Option<RememberToken>,
}

struct Members;

impl UserProvider for Members {
    type User = Member;

    async fn find(&self, id: &i64) -> Result<Option<Member>> {
        Ok((*id == 7).then(member))
    }

    async fn find_for_login(&self, _: &str) -> Result<Option<Member>> {
        Ok(None)
    }
    async fn update_password(&self, _: &Member, _: &PasswordHash) -> Result<()> {
        Ok(())
    }
    async fn update_remember_token(&self, _: &Member, _: &str) -> Result<()> {
        Ok(())
    }
}

fn member() -> Member {
    Member {
        id: 7,
        password: None,
        remember_token: None,
    }
}

#[crate::component(
    template = r#"<div title="attribute-only"><b>{{ this.total }}</b><i>{{ this.count }}</i><p>{{ q }}</p><small>{{ this.id }}</small></div>"#
)]
#[derive(Default, Serialize, Deserialize, crate::Rules)]
struct Panel {
    count: i32,
    open: bool,
    items: Vec<i32>,
    #[rules(message(required, "Enter a title."))]
    title: String,
    #[rules(required)]
    other: String,
    #[url(as = "search")]
    q: String,
    #[wire(as_string)]
    wide: u64,
    #[wire(skip)]
    private: usize,
}

#[crate::actions]
impl Panel {
    async fn mount(&mut self, #[cx] cx: &mut Cx, initial: Option<i32>, skip: Option<bool>) -> Result<()> {
        self.count = initial.unwrap_or_default();
        self.items = vec![1, 2];
        self.wide = u64::MAX;
        self.private = 19;
        let session = cx.session().ok_or_else(|| laravel::abort(500))?;
        let user = cx.extract::<Auth<Member>>().await?.user().await?;
        let headers = cx.extract::<HeaderMap>().await?;
        session.put("seen", 1);
        session.put("mount_user", user.map(|user| user.id));
        session.put("mount_cookie", has_theme_cookie(&headers));
        if skip == Some(true) {
            cx.skip_render();
        }
        Ok(())
    }

    fn with(&self) -> Value {
        json!({"view_only": 42, "count": -1})
    }

    #[computed]
    fn total(&self) -> i32 {
        self.count * 2
    }

    #[on("add-count")]
    fn add(&mut self, by: i32) {
        self.count += by;
    }

    pub fn skip(&mut self, #[cx] cx: &mut Cx) {
        self.count += 1;
        cx.skip_render();
    }

    pub async fn validate_form(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.validate(self).await.map(|_| ())
    }

    pub async fn browser(&mut self, #[cx] cx: &mut Cx) -> Result<Value> {
        let session = cx.session().ok_or_else(|| laravel::abort(500))?;
        let user = cx.extract::<Auth<Member>>().await?.user().await?;
        let headers = cx.extract::<HeaderMap>().await?;
        session.regenerate_token()?;
        Ok(json!({
            "seen": session.get::<i32>("seen"),
            "user": user.map(|user| user.id),
            "header": headers.get("x-test").and_then(|value| value.to_str().ok()),
            "cookie": has_theme_cookie(&headers),
            "mount_user": session.get::<i64>("mount_user"),
            "mount_cookie": session.get::<bool>("mount_cookie"),
        }))
    }

    pub fn emit(&mut self, #[cx] cx: &mut Cx) -> i32 {
        cx.dispatch("saved")
            .with(json!({"count": self.count}))
            .to::<Self>();
        cx.redirect("https://test.example/done/5");
        cx.js_with("notify", json!([5]));
        self.count
    }

    pub fn download(&mut self) -> crate::Download {
        crate::Download::new("note.txt", b"hi".to_vec()).content_type("text/plain")
    }

    pub fn reported_failure(&mut self) -> Result<()> {
        Err(laravel::Error::new(500, TestFailure))
    }

    pub fn fail(&mut self, status: u16) -> Result<()> {
        Err(laravel::abort(status))
    }
}

fn has_theme_cookie(headers: &HeaderMap) -> bool {
    headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("theme=dark"))
}

async fn done() -> &'static str {
    "Done"
}

#[derive(Clone)]
struct EmptyResponse;

impl laravel::http::Middleware for EmptyResponse {
    async fn handle(
        &self,
        request: LaravelRequest,
        next: laravel::http::Next,
    ) -> Result<laravel::http::Response> {
        if let Some(case) = request.header("x-test-wp7-json-oracle") {
            let fixture = json_assertion_oracle();
            let body = fixture[case]["body"].as_str().expect("missing oracle body");
            return Ok(laravel::http::Response::new(body.to_owned()).with_status(422));
        }
        if let Some(case) = request.header("x-test-wp7-invalid-body") {
            let bytes: &'static [u8] = if case == "utf8" {
                b"{\"value\":\"\xff\"}"
            } else {
                b"{\"value\":}"
            };
            return Ok(laravel::http::Response::new(Body::from(bytes)).with_status(422));
        }
        if request.header("x-test-wp7-json").is_some() {
            let session = request.session()?;
            session.put("errors", json!({"checkout": {"name": ["Required"]}}));
            session.put("_old_input", json!({"name": "Example"}));
            let body = laravel::http::Json(json!({"errors":{"name":["Required"]},"items":[2,1]}));
            return Ok(laravel::http::Response::new(body)
                .with_status(422)
                .with_header("x-example", "value")
                .with_cookie(WebCookie::new("theme", "dark"))
                .without_cookie("obsolete"));
        }
        if request.header("x-test-wp7-head").is_some() {
            let html =
                laravel::view::Html::raw("<html><head><title>Example</title></head><body></body></html>");
            return Ok(laravel::http::Response::new(html).with_status(202));
        }
        if request.header("x-test-wp7-stream").is_some() {
            return Ok(laravel::http::Response::new(laravel::http::Streamed::channel(
                |sender| async move {
                    sender.send("Partial").await?;
                    Err(laravel::Error::new(500, TestFailure))
                },
            )));
        }
        if request.header("x-test-empty").is_some() {
            Ok(laravel::http::Response::new(laravel::http::NoContent))
        } else {
            let tag_post_csrf = request.header("x-test-post-csrf-403").is_some();
            let mut response = next.run(request).await;
            if tag_post_csrf && response.status() == 403 {
                response.headers_mut().insert(
                    axum::http::header::HeaderName::from_static("x-csrf-error"),
                    axum::http::HeaderValue::from_static("token-mismatch"),
                );
            }
            Ok(response)
        }
    }
}

fn app() -> Application {
    app_with_sessions("cookie")
}

fn app_with_sessions(driver: &str) -> Application {
    Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", "https://test.example")
        .with_env("APP_ENV", "testing")
        .with_env("SESSION_DRIVER", driver)
        .with_env("SESSION_COOKIE", "laravel_session")
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(OxwireServiceProvider::default());
        })
        .with_services(|services| {
            services.instance(Members);
        })
        .with_auth(|auth, _| {
            auth.discover(env!("CARGO_CRATE_NAME")).session::<Members>();
        })
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.append(EmptyResponse);
            });
        })
        .with_routing(|routes, _| {
            routes.web(|web| {
                web.get("/done/{id}", done);
            });
        })
        .create()
}

macro_rules! fails {
    ($expression:expr) => {
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                $expression;
            }))
            .is_err(),
            "{} should fail",
            stringify!($expression)
        );
    };
}

#[test]
fn real_mount_updates_preserve_the_browser_and_typed_instance() {
    crate::test::run(async {
        let user = member();
        let mut panel = test::<Panel>(&app())
            .acting_as(&user)
            .with_query_params(json!({"search": "old"}))
            .with_url_params(json!({"search": "<draft>"}))
            .with_cookies([("theme", "dark")])
            .with_headers([("x-test", "yes")])
            .without_lazy_loading()
            .mount(json!({"initial": 5}))
            .await;
        assert_eq!(panel.instance().private, 19);
        assert_eq!(panel.view_data()["view_only"], 42);
        assert!(panel.html().contains(panel.id()));
        panel
            .assert_ok()
            .assert_successful()
            .assert_set("q", "<draft>")
            .assert_see_html("<i>5</i>");

        let id = panel.id().to_owned();
        let expected = json!({"seen": 1, "user": 7, "header": "yes", "cookie": true, "mount_user": 7, "mount_cookie": true});
        panel
            .call("browser", ())
            .await
            .assert_returned(&expected)
            .call("browser", ())
            .await
            .assert_returned(&expected);
        assert_eq!(panel.id(), id);
        assert_eq!(panel.instance().private, 0);

        panel.cross_site_commit().await.assert_csrf_rejected();
        panel.set("count", "abc").await.assert_status(419);
        panel
            .toggle("open")
            .await
            .assert_set("open", true)
            .fill(json!({"count": 6, "title": "draft"}))
            .await
            .assert_set("title", "draft")
            .dispatch("add-count", json!({"by": 2}))
            .await
            .assert_set("count", 8)
            .call("add", [2])
            .await
            .assert_status(419)
            .refresh()
            .await
            .assert_ok()
            .assert_render_not_skipped();
        panel
            .call("$set", ("count", 9))
            .await
            .assert_set("count", 9)
            .call("$set", [json!({"count": 10, "open": false})])
            .await
            .assert_set("count", 10)
            .call("$refresh", ())
            .await
            .assert_ok()
            .assert_render_not_skipped();
        assert!(
            panel
                .upload("photo", [Upload::new("photo.png", Vec::new())])
                .await
                .is_err()
        );
    })
}

#[test]
fn property_and_render_assertions() {
    crate::test::run(async {
        let mut panel = test::<Panel>(&app()).mount(json!({"initial": 5})).await;
        panel
            .assert_set("count", "5")
            .assert_not_set("count", 6)
            .assert_set_strict("count", 5)
            .assert_not_set_strict("count", "5")
            .assert_set_where("count", |x| x == 5)
            .assert_count("items", 2)
            .assert_snapshot_set_strict("items.0", 1)
            .assert_snapshot_set("count", "5")
            .assert_snapshot_not_set("count", 6)
            .assert_snapshot_set_strict("wide", u64::MAX.to_string())
            .assert_snapshot_not_set_strict("wide", u64::MAX)
            .assert_snapshot_set_where("count", |x| x == 5)
            .assert_snapshot_not_set_where("count", |x| x.is_null());
        fails!(panel.assert_set("count", 6));
        fails!(panel.assert_not_set("count", "5"));
        fails!(panel.assert_set_strict("count", "5"));
        fails!(panel.assert_not_set_strict("count", 5));
        fails!(panel.assert_set_where("count", |_| false));
        fails!(panel.assert_count("items", 1));
        fails!(panel.assert_snapshot_set("count", 6));
        fails!(panel.assert_snapshot_not_set("count", "5"));
        fails!(panel.assert_snapshot_set_strict("wide", u64::MAX));
        fails!(panel.assert_snapshot_not_set_strict("wide", u64::MAX.to_string()));
        fails!(panel.assert_snapshot_set_where("count", |_| false));
        fails!(panel.assert_snapshot_not_set_where("count", |_| true));

        panel
            .assert_see("attribute-only")
            .assert_dont_see("wire:snapshot")
            .assert_see_html("<b>10</b>")
            .assert_dont_see_html("<b>11</b>")
            .assert_see_html_in_order(["<b>10</b>", "<i>5</i>"])
            .assert_see_text("105")
            .assert_dont_see_text("attribute-only");
        fails!(panel.assert_see("<b>10</b>"));
        fails!(panel.assert_dont_see("attribute-only"));
        fails!(panel.assert_see_html("<b>11</b>"));
        fails!(panel.assert_dont_see_html("<b>10</b>"));
        fails!(panel.assert_see_html_in_order(["<i>5</i>", "<b>10</b>"]));
        fails!(panel.assert_see_text("attribute-only"));
        fails!(panel.assert_dont_see_text("105"));
        panel.response().assert_see_oxwire::<Panel>();
        "".assert_dont_see_oxwire::<Panel>();
        fails!(panel.response().assert_dont_see_oxwire::<Panel>());
        fails!("<!-- <div wire:name=\"panel\"></div> -->".assert_see_oxwire::<Panel>());

        let mut skipped = test::<Panel>(&app()).mount(json!({"skip": true})).await;
        skipped.assert_render_skipped();
        fails!(skipped.assert_render_not_skipped());

        panel.assert_render_not_skipped();
        fails!(panel.assert_render_skipped());
        let html = panel.html().to_owned();
        panel
            .call("skip", ())
            .await
            .assert_render_skipped()
            .assert_set("count", 6);
        assert_eq!(panel.html(), html);
        fails!(panel.assert_render_not_skipped());
        panel
            .commit()
            .await
            .assert_render_not_skipped()
            .assert_see_html("<b>12</b>");
    })
}

#[test]
fn validation_assertions() {
    crate::test::run(async {
        let mut panel = test::<Panel>(&app()).mount(()).await;
        panel.assert_has_no_errors();
        fails!(panel.assert_has_errors(["title"]));
        panel
            .call("validate_form", ())
            .await
            .assert_has_errors(["title", "other"])
            .assert_only_has_errors([
                ErrorExpectation::Rule("title", "required"),
                ErrorExpectation::Field("other"),
            ])
            .assert_has_errors([ErrorExpectation::Message("title", "Enter a title.")]);
        fails!(panel.assert_only_has_errors(["title"]));
        fails!(panel.assert_has_errors([ErrorExpectation::Rule("title", "email")]));
        fails!(panel.assert_has_errors([ErrorExpectation::Message("title", "A different message")]));
        fails!(panel.assert_has_no_errors());
        panel
            .commit()
            .await
            .assert_has_errors([ErrorExpectation::Rule("title", "required")]);
        panel
            .fill(json!({"title": "Set", "other": "Set"}))
            .await
            .call("validate_form", ())
            .await
            .assert_has_no_errors();
    })
}

#[test]
fn effect_assertions() {
    crate::test::run(async {
        let mut panel = test::<Panel>(&app()).mount(json!({"initial": 5})).await;
        panel
            .assert_not_dispatched("saved")
            .assert_no_redirect()
            .assert_no_js()
            .assert_no_file_downloaded();
        panel
            .call("emit", ())
            .await
            .assert_returned(5)
            .assert_returned_where(|x| x == 5)
            .assert_dispatched("saved")
            .assert_dispatched_with("saved", json!({"count": 5}))
            .assert_dispatched_where("saved", |p| p["count"] == 5)
            .assert_dispatched_to("panel", "saved")
            .assert_redirect("/done/5")
            .assert_redirect(None)
            .assert_redirect_contains("done")
            .assert_redirect_to_route(done, 5)
            .await
            .assert_js("notify", [5]);
        fails!(panel.assert_returned(6));
        fails!(panel.assert_returned_where(|_| false));
        fails!(panel.assert_dispatched("other"));
        fails!(panel.assert_not_dispatched("saved"));
        fails!(panel.assert_dispatched_with("saved", json!({"count": "5"})));
        fails!(panel.assert_dispatched_where("saved", |_| false));
        fails!(panel.assert_dispatched_to("other", "saved"));
        fails!(panel.assert_redirect("/other"));
        fails!(panel.assert_redirect_contains("other"));
        assert!(
            AssertUnwindSafe(panel.assert_redirect_to_route(done, 6))
                .catch_unwind()
                .await
                .is_err()
        );
        fails!(panel.assert_no_redirect());
        fails!(panel.assert_js("notify", [6]));
        fails!(panel.assert_no_js());
        fails!(panel.assert_file_downloaded("note.txt"));
        panel
            .call("download", ())
            .await
            .assert_file_downloaded("note.txt")
            .assert_file_downloaded(None)
            .assert_file_downloaded_with(Some("note.txt"), Some(b"hi"), Some("text/plain"));
        fails!(panel.assert_file_downloaded("wrong.txt"));
        fails!(panel.assert_file_downloaded_with(None, Some(b"wrong"), None));
        fails!(panel.assert_no_file_downloaded());
    })
}

#[test]
fn response_assertions_and_private_mount_route() {
    crate::test::run(async {
        let app = app();
        let router = OxwireServiceProvider::router(app.clone()).await;
        if let Ok(router) = router {
            let request = Request::builder().uri(PAGE).body(Body::empty());
            let Ok(request) = request else {
                panic!("invalid test page request")
            };
            let Ok(response) = router.oneshot(request).await;
            assert_eq!(response.status(), 404);
        } else {
            panic!("router failed")
        }
        let mut panel = test::<Panel>(&app).mount(()).await;
        fails!(panel.assert_csrf_rejected());
        fails!(panel.assert_status(403));
        fails!(panel.assert_client_error());
        fails!(panel.assert_server_error());
        panel
            .cross_site_commit()
            .await
            .assert_status(419)
            .assert_csrf_rejected()
            .assert_client_error();
        fails!(panel.assert_successful());
        panel.call("fail", [403]).await.assert_status(403);
        fails!(panel.assert_csrf_rejected());
        let mut tagged = test::<Panel>(&app)
            .with_headers([("x-test-post-csrf-403", "1")])
            .mount(())
            .await;
        tagged
            .call("fail", [403])
            .await
            .assert_status(403)
            .assert_header("x-csrf-error", "token-mismatch");
        fails!(tagged.assert_csrf_rejected());
        panel.call("fail", [419]).await.assert_status(419);
        fails!(panel.assert_csrf_rejected());
        macro_rules! statuses {
        ($($code:literal => $assertion:ident),* $(,)?) => {$(
            panel.refresh().await.assert_ok();
            fails!(panel.$assertion());
            panel.call("fail", [$code]).await.$assertion();
            fails!(panel.assert_ok());
        )*}
    }
        statuses!(
            201 => assert_created,
            202 => assert_accepted,
            301 => assert_moved_permanently,
            302 => assert_found,
            304 => assert_not_modified,
            307 => assert_temporary_redirect,
            308 => assert_permanent_redirect,
            400 => assert_bad_request,
            401 => assert_unauthorized,
            402 => assert_payment_required,
            403 => assert_forbidden,
            404 => assert_not_found,
            405 => assert_method_not_allowed,
            406 => assert_not_acceptable,
            408 => assert_request_timeout,
            409 => assert_conflict,
            410 => assert_gone,
            415 => assert_unsupported_media_type,
            422 => assert_unprocessable,
            424 => assert_failed_dependency,
            429 => assert_too_many_requests,
            500 => assert_internal_server_error,
            503 => assert_service_unavailable,
        );
        panel.call("fail", [500]).await.assert_server_error();
        panel.call("fail", [204]).await.assert_status(204);
        fails!(panel.assert_no_content());
        panel
            .browser
            .headers
            .insert("x-test-empty", HeaderValue::from_static("1"));
        panel.commit().await.assert_no_content();
    })
}

#[crate::component(
    template = r#"<div>@if(!empty(photo))<a href="{{ oxwire::temporary_url(photo) }}">Preview</a>@endif</div>"#
)]
#[derive(Default, Serialize, Deserialize, crate::Rules)]
struct UploadPanel {
    #[upload]
    photo: Option<crate::TemporaryUpload>,
    #[upload(image)]
    checked: Option<crate::TemporaryUpload>,
}

#[derive(Deserialize)]
struct UploadSelection {
    files: Vec<crate::TemporaryUpload>,
}

#[crate::actions]
impl UploadPanel {
    pub fn file_size(&mut self, file: crate::TemporaryUpload) -> u64 {
        file.size()
    }

    pub async fn store_selection(&mut self, selection: UploadSelection) -> Result<String> {
        let file = selection.files.first().ok_or_else(|| laravel::abort(422))?;
        file.store("uploads").await
    }

    pub async fn read_bytes(&mut self, max_bytes: u64) -> Result<String> {
        let photo = self.photo.as_ref().ok_or_else(|| laravel::abort(404))?;
        let bytes = photo.bytes(max_bytes).await?;
        String::from_utf8(bytes).map_err(|_| laravel::abort(422))
    }

    pub async fn read_arg_bytes(&mut self, file: crate::TemporaryUpload, max_bytes: u64) -> Result<String> {
        let bytes = file.bytes(max_bytes).await?;
        String::from_utf8(bytes).map_err(|_| laravel::abort(422))
    }

    pub async fn delete_photo(&mut self) -> Result<()> {
        if let Some(photo) = &self.photo {
            photo.delete().await?;
        }
        Ok(())
    }

    pub async fn save(&mut self, #[cx] cx: &mut Cx) -> Result<Option<String>> {
        cx.validate(self).await?;
        if let Some(photo) = &self.photo {
            return photo.store_as("avatars", "avatar.svg").await.map(Some);
        }
        Ok(None)
    }
}

#[test]
fn temporary_files_are_scoped_and_served_as_attachments() -> Result<()> {
    crate::test::run(async {
        let path = std::env::temp_dir().join(format!("oxwire-test-{}", laravel::str::random(32)));
        struct Directory(std::path::PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Directory(path);
        let setting = dir.0.clone();
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "https://test.example")
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_config(move |config, _| {
                config
                    .filesystems
                    .add_disk("local", laravel::config::filesystems::LocalDisk::new(&setting));
            })
            .create();
        let mut panel = test::<UploadPanel>(&app).mount(()).await;
        let mut another = test::<UploadPanel>(&app).mount(()).await;
        assert_eq!(
            panel.response().status(),
            StatusCode::OK,
            "{}",
            panel.response().body()
        );
        another.assert_ok();
        let svg = || {
            Upload::new(
                "safe-name.svg",
                b"<svg xmlns='http://www.w3.org/2000/svg'></svg>".to_vec(),
            )
        };
        let info = json!([{"name":"safe-name.svg","type":"image/svg+xml","size":45}]);
        panel
            .call("_startUpload", json!(["photo", info, false]))
            .await
            .assert_ok();
        let url = panel.effects["dispatches"][0]["params"]["url"]
            .as_str()
            .ok_or_else(|| laravel::abort(500))?
            .to_owned();
        let response = another
            .browser
            .send(multipart_request(&url, &another.csrf, &[svg()])?)
            .await;
        assert_eq!(response.status, StatusCode::FORBIDDEN);
        let response = panel
            .browser
            .send(multipart_request(&url, "invalid", &[svg()])?)
            .await;
        assert_eq!(response.status, StatusCode::FORBIDDEN);
        assert_eq!(
            response
                .headers
                .get("x-csrf-error")
                .and_then(|value| value.to_str().ok()),
            Some("token-mismatch")
        );

        panel
            .upload("checked", [svg()])
            .await?
            .assert_ok()
            .assert_has_errors(["checked"]);
        panel.upload("photo", [svg()]).await?;
        assert_eq!(
            panel.response().status(),
            StatusCode::OK,
            "{}",
            panel.response().body()
        );
        let handle = panel.effects["dispatches"][0]["params"]["tmpFilenames"][0]
            .as_str()
            .ok_or_else(|| laravel::abort(500))?
            .to_owned();
        panel.set("photo", Value::Null).await;
        assert_eq!(panel.response().status().as_u16(), 419);
        panel
            .call("_finishUpload", json!(["checked", [handle], false, false]))
            .await;
        assert_eq!(panel.response().status(), StatusCode::FORBIDDEN);

        let preview = {
            let document = scraper::Html::parse_fragment(panel.html());
            let selector =
                scraper::Selector::parse("a").map_err(|error| laravel::Error::msg(error.to_string()))?;
            document
                .select(&selector)
                .next()
                .and_then(|a| a.value().attr("href"))
                .ok_or_else(|| laravel::abort(500))?
                .to_owned()
        };
        let response = panel
            .browser
            .send(Request::get(preview.as_str()).body(Body::empty())?)
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        assert_eq!(
            response.headers()["content-security-policy"],
            "sandbox; default-src 'none'"
        );
        assert!(
            response.headers()[header::CONTENT_DISPOSITION]
                .to_str()?
                .starts_with("attachment")
        );
        let other = another
            .browser
            .send(Request::get(preview.as_str()).body(Body::empty())?)
            .await;
        assert_eq!(other.status(), StatusCode::FORBIDDEN);

        let file = panel
            .instance()
            .photo
            .as_ref()
            .ok_or_else(|| laravel::abort(500))?;
        let size = file.size();
        let mut reference = serde_json::to_value(file)?;
        if let Value::Object(object) = &mut reference {
            object.shift_remove("meta");
        }
        panel
            .call("file_size", json!([&reference]))
            .await
            .assert_ok()
            .assert_returned(size);
        panel
            .call("store_selection", json!([{"files": [reference]}]))
            .await
            .assert_ok()
            .assert_returned_where(|value| {
                value
                    .as_str()
                    .is_some_and(|path| path.ends_with(".svg") && dir.0.join(path).is_file())
            });

        panel.call("save", ()).await.assert_ok();
        assert!(dir.0.join("avatars/avatar.svg").is_file());
        let expected_svg = "<svg xmlns='http://www.w3.org/2000/svg'></svg>";
        panel
            .call("read_bytes", json!([expected_svg.len() as u64]))
            .await
            .assert_ok()
            .assert_returned(expected_svg);
        panel
            .call("read_bytes", json!([expected_svg.len() as u64 - 1]))
            .await
            .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
        let temp_file = std::fs::read_dir(dir.0.join("oxwire-tmp"))?
            .filter_map(std::result::Result::ok)
            .map(|entry| entry.path())
            .find(|path| path.is_file() && path.extension().is_none())
            .ok_or_else(|| laravel::abort(500))?;
        std::fs::write(&temp_file, format!("{expected_svg}extra"))?;
        panel
            .call("read_bytes", json!([1024]))
            .await
            .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
        std::fs::write(&temp_file, "<svg>")?;
        panel
            .call("read_bytes", json!([1024]))
            .await
            .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
        std::fs::write(&temp_file, expected_svg)?;
        panel
            .call("_removeUpload", json!(["checked", handle]))
            .await
            .assert_ok();
        panel.call("delete_photo", ()).await.assert_ok();
        panel
            .call("read_bytes", json!([1024]))
            .await
            .assert_status(StatusCode::NOT_FOUND);
        panel
            .call("_removeUpload", json!(["photo", handle]))
            .await
            .assert_ok();
        assert!(panel.instance().photo.is_none());
        let missing = panel
            .browser
            .send(Request::get(preview.as_str()).body(Body::empty())?)
            .await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        Ok(())
    })
}

#[test]
fn seeded_sessions_without_cookies_support_uploads_and_revoke_on_rotation() -> Result<()> {
    crate::test::run(async {
        use laravel_http::session::SessionSeed;
        use std::collections::HashSet;
        use tower::ServiceExt as _;

        #[derive(Clone)]
        struct Seed {
            token: String,
            bind: String,
        }

        let path = std::env::temp_dir().join(format!("oxwire-seed-{}", laravel::str::random(32)));
        struct Directory(std::path::PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Directory(path);
        let views_dir = dir.0.join("views");
        std::fs::create_dir_all(&views_dir)?;
        std::fs::write(
            views_dir.join("embed.blade.html"),
            "<!doctype html><html><body>@oxwire('upload-panel')</body></html>",
        )?;
        let setting = dir.0.clone();
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "https://test.example/docs")
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "cookie")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_config(move |config, _| {
                config
                    .filesystems
                    .add_disk("local", laravel::config::filesystems::LocalDisk::new(&setting));
                let wire = config.section_mut::<OxwireConfig>();
                wire.path = "/docs/wire".into();
                wire.update_uri = Some("/docs/wire/update".into());
                wire.bind = crate::BindMode::Session;
                wire.temporary_file_upload.session_binding = crate::UploadSessionBinding::SessionBinding;
            })
            .with_views(move |views, _| {
                views.namespace("embed", views_dir.clone());
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get("/docs/embed", || async { crate::view("embed::embed", json!({})) });
                });
            })
            .create();
        let router = OxwireServiceProvider::router(app).await?;

        let seed = Seed {
            token: "embedded-csrf-token-1".into(),
            bind: "embedded-bind-secret-1".into(),
        };
        // Every request below omits cookies and strips Set-Cookie, so Laravel
        // allocates a brand-new ephemeral session.id() on every single call.
        let send = |mut req: Request<Body>, seed: Seed| {
            let router = router.clone();
            async move {
                let mut map = serde_json::Map::new();
                map.insert("_token".into(), json!(seed.token));
                map.insert("_oxwire_bind".into(), json!(seed.bind));
                req.extensions_mut().insert(SessionSeed(map));
                let mut response = router.oneshot(req).await.unwrap_or_else(|e| match e {});
                let session_id = response
                    .extensions()
                    .get::<laravel::session::Session>()
                    .map(laravel::session::Session::id);
                response.headers_mut().remove(header::SET_COOKIE);
                let status = response.status();
                let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
                    .await
                    .map_err(|_| laravel::abort(500))?;
                Ok::<_, laravel::Error>((status, String::from_utf8_lossy(&bytes).into_owned(), session_id))
            }
        };

        let mut seen_session_ids = HashSet::new();
        let (status, html, sid) = send(
            Request::get("https://test.example/docs/embed").body(Body::empty())?,
            seed.clone(),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{html}");
        assert!(seen_session_ids.insert(sid.expect("session extension")));
        let mut snapshot = {
            let document = scraper::Html::parse_document(&html);
            let selector = scraper::Selector::parse("[wire\\:snapshot]")
                .map_err(|error| laravel::Error::msg(error.to_string()))?;
            document
                .select(&selector)
                .next()
                .and_then(|el| el.value().attr("wire:snapshot"))
                .ok_or_else(|| laravel::abort(500))?
                .to_owned()
        };

        let update = |snapshot: String, calls: Value, seed: Seed| {
            let body = json!({
                "_token": seed.token,
                "components": [{ "snapshot": snapshot, "updates": {}, "calls": calls }],
            });
            let req = Request::post("https://test.example/docs/wire/update")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-csrf-token", &seed.token)
                .header("x-livewire", "1")
                .body(Body::from(body.to_string()));
            async move {
                let (status, text, sid) = send(req?, seed).await?;
                Ok::<_, laravel::Error>((
                    status,
                    serde_json::from_str::<Value>(&text).unwrap_or(Value::Null),
                    sid,
                ))
            }
        };

        let svg = b"<svg xmlns='http://www.w3.org/2000/svg'><rect/></svg>".to_vec();
        let info = json!([{"name": "diagram.svg", "type": "image/svg+xml", "size": svg.len()}]);
        let (status, started, sid) = update(
            snapshot,
            json!([{"method": "_startUpload", "params": ["photo", info, false]}]),
            seed.clone(),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{started}");
        assert!(seen_session_ids.insert(sid.expect("session extension")));
        snapshot = started["components"][0]["snapshot"]
            .as_str()
            .ok_or_else(|| laravel::abort(500))?
            .to_owned();
        let upload_url = started["components"][0]["effects"]["dispatches"][0]["params"]["url"]
            .as_str()
            .ok_or_else(|| laravel::abort(500))?
            .to_owned();
        assert!(
            upload_url.starts_with("https://test.example/docs/wire/upload?"),
            "unexpected upload URL under subpath: {upload_url}"
        );

        // A rotated bind secret or CSRF token must reject the signed upload ticket.
        let wrong_bind = Seed {
            bind: "embedded-bind-secret-rotated".into(),
            ..seed.clone()
        };
        let (status, _, _) = send(
            multipart_request(
                &upload_url,
                &wrong_bind.token,
                &[Upload::new("diagram.svg", svg.clone())],
            )?,
            wrong_bind.clone(),
        )
        .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let wrong_csrf = Seed {
            token: "embedded-csrf-token-rotated".into(),
            ..seed.clone()
        };
        let (status, _, _) = send(
            multipart_request(
                &upload_url,
                &wrong_csrf.token,
                &[Upload::new("diagram.svg", svg.clone())],
            )?,
            wrong_csrf.clone(),
        )
        .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // With the matching seeded binding + CSRF token (and a fresh session.id()), upload succeeds.
        let (status, uploaded_body, sid) = send(
            multipart_request(
                &upload_url,
                &seed.token,
                &[Upload::new("diagram.svg", svg.clone())],
            )?,
            seed.clone(),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{uploaded_body}");
        assert!(seen_session_ids.insert(sid.expect("session extension")));
        let paths = serde_json::from_str::<Value>(&uploaded_body)?["paths"].clone();

        let (status, finished, sid) = update(
            snapshot,
            json!([{"method": "_finishUpload", "params": ["photo", paths, false, false]}]),
            seed.clone(),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{finished}");
        assert!(seen_session_ids.insert(sid.expect("session extension")));
        snapshot = finished["components"][0]["snapshot"]
            .as_str()
            .ok_or_else(|| laravel::abort(500))?
            .to_owned();
        let rendered = finished["components"][0]["effects"]["html"]
            .as_str()
            .ok_or_else(|| laravel::abort(500))?;
        let preview = {
            let doc = scraper::Html::parse_fragment(rendered);
            let a = scraper::Selector::parse("a").map_err(|error| laravel::Error::msg(error.to_string()))?;
            doc.select(&a)
                .next()
                .and_then(|el| el.value().attr("href"))
                .ok_or_else(|| laravel::abort(500))?
                .to_owned()
        };
        assert!(
            preview.starts_with("https://test.example/docs/wire/preview/"),
            "unexpected preview URL under subpath: {preview}"
        );

        // Preview works under a fresh session.id() with the same seed, and fails after rotation.
        let (status, body, sid) =
            send(Request::get(preview.as_str()).body(Body::empty())?, seed.clone()).await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_bytes(), svg.as_slice());
        assert!(seen_session_ids.insert(sid.expect("session extension")));

        let (status, _, _) = send(Request::get(preview.as_str()).body(Body::empty())?, wrong_bind).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) = send(Request::get(preview.as_str()).body(Body::empty())?, wrong_csrf).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Missing `_oxwire_bind` (even with the matching CSRF token) is also rejected.
        let mut no_bind_req = Request::get(preview.as_str()).body(Body::empty())?;
        let mut no_bind_map = serde_json::Map::new();
        no_bind_map.insert("_token".into(), json!(seed.token));
        no_bind_req.extensions_mut().insert(SessionSeed(no_bind_map));
        let no_bind_resp = router
            .clone()
            .oneshot(no_bind_req)
            .await
            .unwrap_or_else(|e| match e {});
        assert_eq!(no_bind_resp.status(), StatusCode::FORBIDDEN);

        // Action calling TemporaryUpload::bytes reads exact bytes across yet another fresh session.id(),
        // both via component property and via typed TemporaryUpload action argument resolution.
        let photo_tuple = serde_json::from_str::<Value>(&snapshot)?["data"]["photo"].clone();
        let handle = photo_tuple[0]
            .as_str()
            .ok_or_else(|| laravel::abort(500))?
            .to_owned();
        let arg_ref = json!({
            "handle": handle,
            "scope": photo_tuple[1]["scope"],
            "seal": photo_tuple[1]["seal"],
        });
        let (status, read_out, sid) = update(
            snapshot.clone(),
            json!([
                {"method": "read_bytes", "params": [svg.len() as u64]},
                {"method": "read_arg_bytes", "params": [arg_ref, svg.len() as u64]}
            ]),
            seed.clone(),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{read_out}");
        assert!(seen_session_ids.insert(sid.expect("session extension")));
        let expected_svg = String::from_utf8(svg).unwrap();
        assert_eq!(read_out["components"][0]["effects"]["returns"][0], expected_svg);
        assert_eq!(read_out["components"][0]["effects"]["returns"][1], expected_svg);
        assert_eq!(seen_session_ids.len(), 6);

        // Removing the upload clears component state and deletes the stored file and sidecar.
        let (blob_id, _, _) = crate::upload::parse_handle(&handle)?;
        let blob_path = dir.0.join("oxwire-tmp").join(blob_id);
        let sidecar_path = dir.0.join("oxwire-tmp").join(format!("{blob_id}.json"));
        assert!(blob_path.is_file() && sidecar_path.is_file());
        let (status, removed, _) = update(
            snapshot,
            json!([{"method": "_removeUpload", "params": ["photo", handle]}]),
            seed,
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{removed}");
        let removed_snapshot: Value = serde_json::from_str(
            removed["components"][0]["snapshot"]
                .as_str()
                .ok_or_else(|| laravel::abort(500))?,
        )?;
        assert!(removed_snapshot["data"]["photo"].is_null());
        assert!(!blob_path.exists() && !sidecar_path.exists());
        Ok(())
    })
}

#[test]
fn temporary_upload_bytes_returns_404_when_expired_and_403_when_seal_is_invalid() -> Result<()> {
    crate::test::run(async {
        use laravel_http::session::SessionSeed;
        use tower::ServiceExt as _;

        let path = std::env::temp_dir().join(format!("oxwire-exp-{}", laravel::str::random(32)));
        struct Directory(std::path::PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Directory(path);
        let setting = dir.0.clone();
        let id = "0123456789abcdef0123456789abcdef01234567";
        let payload = b"<svg xmlns='http://www.w3.org/2000/svg'></svg>";
        std::fs::create_dir_all(dir.0.join("oxwire-tmp"))?;
        std::fs::write(dir.0.join("oxwire-tmp").join(id), payload)?;
        std::fs::write(
            dir.0.join("oxwire-tmp").join(format!("{id}.json")),
            serde_json::to_vec(&json!({
                "policy": "test-policy",
                "name": "expired.svg",
                "size": payload.len(),
                "content_type": "image/svg+xml",
                "extension": "svg"
            }))?,
        )?;

        #[derive(Clone)]
        struct ProbeUpload(crate::TemporaryUpload);

        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "https://test.example")
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "cookie")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_config(move |config, _| {
                config
                    .filesystems
                    .add_disk("local", laravel::config::filesystems::LocalDisk::new(&setting));
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get("/probe-bytes", |req: LaravelRequest| async move {
                        let ProbeUpload(upload) = req
                            .extension::<ProbeUpload>()
                            .cloned()
                            .ok_or_else(|| laravel::abort(500))?;
                        let bytes = upload.bytes(1024).await?;
                        String::from_utf8(bytes).map_err(|_| laravel::abort(500))
                    });
                });
            })
            .create();
        let router = OxwireServiceProvider::router(app.clone()).await?;
        let runtime = app.resolve::<Arc<crate::provider::Runtime>>().await;
        let keys = runtime.keys()?;

        let csrf = "test-csrf-expired-bytes";
        let scope = crate::upload::Field {
            component: "upload-panel".into(),
            instance: "inst-1".into(),
            field: "photo".into(),
        };
        let expired_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
            .saturating_sub(60);
        let valid_at = expired_at.saturating_add(3600);
        let make_upload = |expires: u64, tamper_seal: bool| -> Result<crate::TemporaryUpload> {
            let file_mac = keys
                .sign_upload(&scope.mac("file", "sess", id, expires)?)
                .map_err(crate::component::protocol)?;
            let handle = format!("{id}.{expires}.{file_mac}");
            let mut seal = keys
                .sign_upload(&scope.mac("storage", csrf, id, expires)?)
                .map_err(crate::component::protocol)?;
            if tamper_seal {
                seal.replace_range(0..1, if seal.starts_with('0') { "1" } else { "0" });
            }
            let raw = json!({
                "handle": handle,
                "scope": scope,
                "seal": seal,
                "meta": {
                    "policy": "test-policy",
                    "name": "expired.svg",
                    "size": payload.len(),
                    "content_type": "image/svg+xml",
                    "extension": "svg"
                }
            });
            crate::upload::decode_verified(|| Ok(serde_json::from_value(raw)?))
        };

        let probe = |upload: crate::TemporaryUpload| {
            let router = router.clone();
            async move {
                let mut map = serde_json::Map::new();
                map.insert("_token".into(), json!(csrf));
                let mut req = Request::get("https://test.example/probe-bytes").body(Body::empty())?;
                req.extensions_mut().insert(SessionSeed(map));
                req.extensions_mut().insert(ProbeUpload(upload));
                let response = router.oneshot(req).await.unwrap_or_else(|e| match e {});
                let status = response.status();
                let body = axum::body::to_bytes(response.into_body(), 1024 * 1024)
                    .await
                    .map_err(|_| laravel::abort(500))?;
                Ok::<_, laravel::Error>((status, body))
            }
        };

        let (status, _) = probe(make_upload(expired_at, false)?).await?;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = probe(make_upload(expired_at, true)?).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = probe(make_upload(valid_at, true)?).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = probe(make_upload(valid_at, false)?).await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_ref(), payload);
        Ok(())
    })
}

#[test]
fn upload_session_binding_defaults_to_session_id_and_rejects_bind_mode_off() -> Result<()> {
    crate::test::run(async {
        let path = std::env::temp_dir().join(format!("oxwire-default-{}", laravel::str::random(32)));
        struct Directory(std::path::PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Directory(path);
        let setting = dir.0.clone();

        // Opting into SessionBinding under BindMode::Off must fail closed at boot.
        let misconfigured = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "https://test.example")
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_config(|config, _| {
                let wire = config.section_mut::<OxwireConfig>();
                wire.bind = crate::BindMode::Off;
                wire.temporary_file_upload.session_binding = crate::UploadSessionBinding::SessionBinding;
            })
            .create();
        let boot_err = OxwireServiceProvider::router(misconfigured)
            .await
            .err()
            .ok_or_else(|| laravel::abort(500))?;
        assert_eq!(boot_err.status(), StatusCode::INTERNAL_SERVER_ERROR);

        // Default SessionId mode stays two-way compatible with 0.2.1 session.id() handles
        // even when snapshot session binding is enabled.
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "https://test.example")
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_env("SESSION_COOKIE", "laravel_session")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_config(move |config, _| {
                config
                    .filesystems
                    .add_disk("local", laravel::config::filesystems::LocalDisk::new(&setting));
                let wire = config.section_mut::<OxwireConfig>();
                wire.bind = crate::BindMode::Session;
                assert_eq!(
                    wire.temporary_file_upload.session_binding,
                    crate::UploadSessionBinding::SessionId
                );
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get("/session-id", |session: laravel::session::Session| async move {
                        session.id()
                    });
                });
            })
            .create();
        let mut panel = test::<UploadPanel>(&app).mount(()).await;
        panel.assert_ok();

        let runtime = app.resolve::<Arc<crate::provider::Runtime>>().await;
        let keys = runtime.keys()?;
        let session_id = panel
            .browser
            .send(Request::get("https://test.example/session-id").body(Body::empty())?)
            .await
            .body()
            .to_owned();
        let scope = crate::upload::Field {
            component: "upload-panel".into(),
            instance: panel.id().to_owned(),
            field: "photo".into(),
        };
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
            .saturating_add(300);

        // A 0.2.1-format ingress ticket signed with session.id() uploads cleanly,
        // and the newly minted file handle verifies against session.id() as well (two-way).
        let ticket_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let ticket_mac = keys
            .sign_upload(&scope.mac("ingress", &session_id, ticket_id, expires)?)
            .map_err(crate::component::protocol)?;
        let ticket = format!("{ticket_id}.{expires}.{ticket_mac}");
        let mut params = scope.params().to_vec();
        params.push(("ticket", &ticket));
        let upload_url = app
            .scope(async || {
                laravel::url::temporary_signed_route(
                    crate::upload::upload,
                    laravel::time::Timestamp::from_second(expires as i64)
                        .map_err(|e| laravel::Error::new(500, e))?,
                    params,
                )
            })
            .await?;

        let svg = b"<svg xmlns='http://www.w3.org/2000/svg'><path/></svg>".to_vec();
        let response = panel
            .browser
            .send(multipart_request(
                &upload_url,
                &panel.csrf,
                &[Upload::new("rolling.svg", svg.clone())],
            )?)
            .await;
        assert_eq!(response.status(), StatusCode::OK, "{}", response.body());
        let handle = decode(response.body())["paths"][0]
            .as_str()
            .ok_or_else(|| laravel::abort(500))?
            .to_owned();
        let (blob_id, _, _) = crate::upload::parse_handle(&handle)?;
        assert_eq!(
            crate::upload::verify_at(keys, "file", &scope, &session_id, &handle, expires - 1)?,
            blob_id
        );

        panel
            .call("_finishUpload", json!(["photo", [&handle], false, false]))
            .await
            .assert_ok();
        let blob_path = dir.0.join("oxwire-tmp").join(blob_id);
        let sidecar_path = dir.0.join("oxwire-tmp").join(format!("{blob_id}.json"));
        assert!(blob_path.is_file() && sidecar_path.is_file());
        panel
            .call("_removeUpload", json!(["photo", handle]))
            .await
            .assert_ok();
        assert!(panel.instance().photo.is_none());
        assert!(!blob_path.exists() && !sidecar_path.exists());

        // Negative control + retained-upload enforcement under SessionBinding:
        // with the exact same storage session.id(), valid CSRF token, and present
        // `_oxwire_bind`, legacy session.id()-signed credentials must be rejected,
        // and rotating `_oxwire_bind` (keeping `_token` unchanged) must revoke
        // retained TemporaryUpload::bytes/store/delete while keeping expired -> 404.
        #[derive(Clone)]
        struct RetainedProbe {
            upload: crate::TemporaryUpload,
            rotate_bind: Option<String>,
            op: &'static str,
        }

        let dir_bound =
            Directory(std::env::temp_dir().join(format!("oxwire-bound-{}", laravel::str::random(32))));
        let setting_bound = dir_bound.0.clone();
        let bound_app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "https://test.example")
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_env("SESSION_COOKIE", "laravel_session")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default());
            })
            .with_config(move |config, _| {
                config.filesystems.add_disk(
                    "local",
                    laravel::config::filesystems::LocalDisk::new(&setting_bound),
                );
                let wire = config.section_mut::<OxwireConfig>();
                wire.bind = crate::BindMode::Session;
                wire.temporary_file_upload.session_binding = crate::UploadSessionBinding::SessionBinding;
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes.get("/session-id", |session: laravel::session::Session| async move {
                        session.id()
                    });
                    routes.get("/probe-retained", |req: LaravelRequest| async move {
                        let probe = req
                            .extension::<RetainedProbe>()
                            .cloned()
                            .ok_or_else(|| laravel::abort(500))?;
                        if let Some(new_bind) = probe.rotate_bind {
                            req.session()?.put("_oxwire_bind", new_bind);
                        }
                        match probe.op {
                            "bytes" => {
                                let bytes = probe.upload.bytes(1024).await?;
                                String::from_utf8(bytes).map_err(|_| laravel::abort(500))
                            }
                            "store" => probe.upload.store("avatars").await,
                            "delete" => {
                                probe.upload.delete().await?;
                                Ok("deleted".into())
                            }
                            _ => Err(laravel::abort(400)),
                        }
                    });
                });
            })
            .create();
        let mut bound_panel = test::<UploadPanel>(&bound_app).mount(()).await;
        bound_panel.assert_ok();
        let bound_runtime = bound_app.resolve::<Arc<crate::provider::Runtime>>().await;
        let bound_keys = bound_runtime.keys()?;
        let bound_sid = bound_panel
            .browser
            .send(Request::get("https://test.example/session-id").body(Body::empty())?)
            .await
            .body()
            .to_owned();
        let bound_scope = crate::upload::Field {
            component: "upload-panel".into(),
            instance: bound_panel.id().to_owned(),
            field: "photo".into(),
        };

        // Upload one real file under SessionBinding so we have a valid blob + retained TemporaryUpload.
        let bound_svg = b"<svg xmlns='http://www.w3.org/2000/svg'><g/></svg>".to_vec();
        bound_panel
            .upload("photo", [Upload::new("bound.svg", bound_svg.clone())])
            .await?
            .assert_ok();
        let retained = bound_panel
            .instance()
            .photo
            .clone()
            .ok_or_else(|| laravel::abort(500))?;
        let retained_json = serde_json::to_value(&retained)?;
        let retained_handle = retained_json["handle"]
            .as_str()
            .ok_or_else(|| laravel::abort(500))?;
        let (retained_blob_id, retained_exp, _) = crate::upload::parse_handle(retained_handle)?;

        // Present valid session.id()-signed legacy ticket, file handle, and preview URL
        // on the EXACT same active cookie session (same session.id(), valid _token, present _oxwire_bind).
        let legacy_ticket_mac = bound_keys
            .sign_upload(&bound_scope.mac("ingress", &bound_sid, ticket_id, expires)?)
            .map_err(crate::component::protocol)?;
        let legacy_ticket = format!("{ticket_id}.{expires}.{legacy_ticket_mac}");
        let mut legacy_params = bound_scope.params().to_vec();
        legacy_params.push(("ticket", &legacy_ticket));
        let legacy_upload_url = bound_app
            .scope(async || {
                laravel::url::temporary_signed_route(
                    crate::upload::upload,
                    laravel::time::Timestamp::from_second(expires as i64)
                        .map_err(|e| laravel::Error::new(500, e))?,
                    legacy_params,
                )
            })
            .await?;
        let legacy_ingress_resp = bound_panel
            .browser
            .send(multipart_request(
                &legacy_upload_url,
                &bound_panel.csrf,
                &[Upload::new("legacy.svg", bound_svg.clone())],
            )?)
            .await;
        assert_eq!(legacy_ingress_resp.status(), StatusCode::FORBIDDEN);

        let legacy_file_mac = bound_keys
            .sign_upload(&bound_scope.mac("file", &bound_sid, retained_blob_id, retained_exp)?)
            .map_err(crate::component::protocol)?;
        let legacy_file_handle = format!("{retained_blob_id}.{retained_exp}.{legacy_file_mac}");
        bound_panel
            .call(
                "_finishUpload",
                json!(["photo", [&legacy_file_handle], false, false]),
            )
            .await
            .assert_status(StatusCode::FORBIDDEN);

        let mut legacy_preview_params = bound_scope.params().to_vec();
        legacy_preview_params.push(("filename", &legacy_file_handle));
        let legacy_preview_url = bound_app
            .scope(async || {
                laravel::url::temporary_signed_route(
                    crate::upload::preview,
                    laravel::time::Timestamp::from_second(expires as i64)
                        .map_err(|e| laravel::Error::new(500, e))?,
                    legacy_preview_params,
                )
            })
            .await?;
        let legacy_preview_resp = bound_panel
            .browser
            .send(Request::get(legacy_preview_url.as_str()).body(Body::empty())?)
            .await;
        assert_eq!(legacy_preview_resp.status(), StatusCode::FORBIDDEN);

        // Retained TemporaryUpload succeeds while `_oxwire_bind` matches, then fails
        // for bytes/store/delete once `_oxwire_bind` changes (with `_token` unchanged).
        async fn probe_retained(browser: &mut Browser, probe: RetainedProbe) -> Result<Response> {
            let mut req = Request::get("https://test.example/probe-retained").body(Body::empty())?;
            req.extensions_mut().insert(probe);
            Ok(browser.send(req).await)
        }
        let ok_resp = probe_retained(
            &mut bound_panel.browser,
            RetainedProbe {
                upload: retained.clone(),
                rotate_bind: None,
                op: "bytes",
            },
        )
        .await?;
        assert_eq!(ok_resp.status(), StatusCode::OK);
        assert_eq!(ok_resp.body().as_bytes(), bound_svg.as_slice());

        // Authentic expired upload under SessionBinding still returns 404 on bytes()
        // and 403 on store()/delete().
        let expired_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
            .saturating_sub(60);
        let mut expired_seed_map = serde_json::Map::new();
        expired_seed_map.insert("_token".into(), json!("exp-bound-csrf"));
        expired_seed_map.insert("_oxwire_bind".into(), json!("exp-bound-secret"));
        let mut digest = sha2::Sha256::new();
        use sha2::Digest as _;
        digest.update(b"oxwire:upload-session:v1\0");
        digest.update(serde_json::to_vec(&("exp-bound-secret", "exp-bound-csrf"))?);
        let bound_digest = hex::encode(digest.finalize());
        let exp_handle = format!(
            "{retained_blob_id}.{expired_at}.{}",
            bound_keys
                .sign_upload(&bound_scope.mac("file", &bound_digest, retained_blob_id, expired_at)?)
                .map_err(crate::component::protocol)?
        );
        let exp_seal = bound_keys
            .sign_upload(&bound_scope.mac("storage", &bound_digest, retained_blob_id, expired_at)?)
            .map_err(crate::component::protocol)?;
        let expired_bound: crate::TemporaryUpload = crate::upload::decode_verified(|| {
            serde_json::from_value(json!({
                "handle": exp_handle,
                "scope": bound_scope,
                "seal": exp_seal,
                "meta": retained_json["meta"],
            }))
        })?;
        for (op, expect) in [
            ("bytes", StatusCode::NOT_FOUND),
            ("store", StatusCode::FORBIDDEN),
            ("delete", StatusCode::FORBIDDEN),
        ] {
            let mut req = Request::get("https://test.example/probe-retained").body(Body::empty())?;
            req.extensions_mut()
                .insert(laravel_http::session::SessionSeed(expired_seed_map.clone()));
            req.extensions_mut().insert(RetainedProbe {
                upload: expired_bound.clone(),
                rotate_bind: None,
                op,
            });
            let resp = tower::ServiceExt::oneshot(bound_panel.browser.router.clone(), req)
                .await
                .unwrap_or_else(|e| match e {});
            assert_eq!(resp.status(), expect, "expired SessionBinding {op}");
        }

        // Now rotate `_oxwire_bind` on the active session while keeping `_token` and `session.id()` fixed.
        for op in ["bytes", "store", "delete"] {
            let denied = probe_retained(
                &mut bound_panel.browser,
                RetainedProbe {
                    upload: retained.clone(),
                    rotate_bind: Some("rotated-bind-secret".into()),
                    op,
                },
            )
            .await?;
            assert_eq!(denied.status(), StatusCode::FORBIDDEN, "rotated bind {op}");
        }
        Ok(())
    })
}

#[test]
fn resolve_arguments_propagates_strict_binding_operational_errors() -> Result<()> {
    crate::test::run(async {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct FlakyMembers(Arc<AtomicUsize>);
        impl UserProvider for FlakyMembers {
            type User = Member;

            async fn find(&self, id: &i64) -> Result<Option<Member>> {
                // Allow initial mount + update binding/replay checks, then fail with 500
                // when `resolve_arguments` resolves the strict user again.
                if self.0.fetch_add(1, Ordering::SeqCst) >= 3 {
                    return Err(laravel::abort_with(500, "auth backend unavailable"));
                }
                Ok((*id == 7).then(member))
            }
            async fn find_for_login(&self, _: &str) -> Result<Option<Member>> {
                Ok(None)
            }
            async fn update_password(&self, _: &Member, _: &PasswordHash) -> Result<()> {
                Ok(())
            }
            async fn update_remember_token(&self, _: &Member, _: &str) -> Result<()> {
                Ok(())
            }
        }

        #[derive(Clone)]
        struct FailAuth;
        impl laravel::http::Middleware for FailAuth {
            async fn handle(
                &self,
                req: LaravelRequest,
                next: laravel::http::Next,
            ) -> Result<laravel::http::Response> {
                if req.header("x-probe-resolve-args").is_some() {
                    let mut cx = Cx::new(req, "https://test.example/".into(), true);
                    cx.computed_state.component = "upload-panel".into();
                    cx.computed_state.id = "inst-1".into();
                    let dummy_ref = json!({
                        "handle": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.9999999999.0000000000000000000000000000000000000000000000000000000000000000",
                        "scope": {"component": "upload-panel", "instance": "inst-1", "field": "photo"},
                        "seal": "0000000000000000000000000000000000000000000000000000000000000000"
                    });
                    let params = crate::CallParams::Positional(vec![dummy_ref, json!(1024)]);
                    crate::upload::resolve_arguments(&cx, &params).await?;
                    return Ok(laravel::http::Response::new("resolved"));
                }
                Ok(next.run(req).await)
            }
        }

        let path = std::env::temp_dir().join(format!("oxwire-err-{}", laravel::str::random(32)));
        struct Directory(std::path::PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Directory(path);
        let setting = dir.0.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let provider_calls = calls.clone();
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_URL", "https://test.example")
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_env("SESSION_DRIVER", "memory")
            .with_env("SESSION_COOKIE", "laravel_session")
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
                providers.add(OxwireServiceProvider::default().binding_user::<Member>());
            })
            .with_config(move |config, _| {
                config
                    .filesystems
                    .add_disk("local", laravel::config::filesystems::LocalDisk::new(&setting));
                let wire = config.section_mut::<OxwireConfig>();
                wire.bind = crate::BindMode::Strict;
                wire.temporary_file_upload.session_binding = crate::UploadSessionBinding::SessionBinding;
            })
            .with_services(move |services| {
                services.instance(FlakyMembers(provider_calls));
            })
            .with_auth(|auth, _| {
                auth.discover(env!("CARGO_CRATE_NAME")).session::<FlakyMembers>();
            })
            .with_routing(|routing, _| {
                routing.web(|routes| {
                    routes
                        .get("/probe-resolve-args", || async { "ok" })
                        .middleware(FailAuth);
                });
            })
            .create();
        let user = member();
        let mut panel = test::<UploadPanel>(&app).acting_as(&user).mount(()).await;
        panel.assert_ok();
        calls.store(10, Ordering::SeqCst);
        let response = panel
            .browser
            .send(
                Request::get("https://test.example/probe-resolve-args")
                    .header("x-probe-resolve-args", "1")
                    .body(Body::empty())?,
            )
            .await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);

        // Missing `_oxwire_bind` (403) still degrades to an empty resolved map rather than 500.
        calls.store(0, Ordering::SeqCst);
        let router = panel.browser.router.clone();
        let rogue = tower::ServiceExt::oneshot(
            router,
            Request::get("https://test.example/probe-resolve-args")
                .header("x-probe-resolve-args", "1")
                .body(Body::empty())?,
        )
        .await
        .unwrap_or_else(|e| match e {});
        assert_eq!(rogue.status(), StatusCode::OK);
        Ok(())
    })
}

#[crate::component(template = "<div>{{ result }}</div>")]
#[derive(Default, Serialize, Deserialize)]
struct StreamPanel {
    result: String,
}

#[crate::actions]
impl StreamPanel {
    #[renderless]
    pub async fn emit(&mut self, #[cx] cx: &mut Cx) -> Result<Value> {
        cx.stream("target").append("é 🐦 <img>").await?;
        cx.session()
            .ok_or_else(|| laravel::abort(500))?
            .put("stream-fixture", "persisted");
        Ok(json!({"stream": true, "body": "<img>", "endStream": true}))
    }

    pub fn session_value(&mut self, #[cx] cx: &mut Cx) {
        self.result = cx
            .session()
            .and_then(|session| session.get("stream-fixture"))
            .unwrap_or_default();
    }

    pub fn oversized_download(&mut self, #[cx] cx: &mut Cx) -> crate::Download {
        crate::Download::stream(
            "extra.txt",
            laravel::stream::iter([vec![0; cx.max_download_bytes + 1]]),
        )
    }
}

#[test]
fn streaming_persists_session_and_only_trusted_content_reaches_the_frame() -> Result<()> {
    crate::test::run(async {
        let app = app_with_sessions("memory");
        let mut panel = test::<StreamPanel>(&app).mount(()).await;
        panel.call("emit", ()).await.assert_ok();
        let response = panel.response();
        assert_eq!(response.headers()[header::CONTENT_TYPE], "text/event-stream");
        assert_eq!(response.headers()["x-livewire-stream"], "1");
        assert_eq!(response.headers()["x-accel-buffering"], "no");
        assert!(response.body().is_ascii());
        assert_eq!(response.body().lines().count(), 2);
        let frame = response.body().lines().next().unwrap_or_default();
        let frame: Value = serde_json::from_str(frame)?;
        assert_eq!(frame["body"]["content"], "é 🐦 &lt;img&gt;");
        panel
            .call("session_value", ())
            .await
            .assert_ok()
            .assert_set("result", "persisted");
        panel.call("oversized_download", ()).await.assert_status(413);
        assert!(!panel.response().headers().contains_key("x-livewire-stream"));
        let cookie_app = app_with_sessions("cookie");
        let mut cookie_panel = test::<StreamPanel>(&cookie_app).mount(()).await;
        cookie_panel.call("emit", ()).await.assert_ok();
        cookie_panel
            .call("session_value", ())
            .await
            .assert_ok()
            .assert_set("result", "");
        Ok(())
    })
}

#[crate::component(
    name = "test::scoped-style",
    template = "<div>Panel</div><style>div { color: red; }</style>"
)]
#[derive(Default, Serialize, Deserialize)]
struct ScopedStyle {}

#[test]
fn module_routes_only_serve_the_manifest_entry_and_kind() -> Result<()> {
    crate::test::run(async {
        let mut panel = test::<ScopedStyle>(&app()).mount(()).await;
        panel.assert_ok();
        assert!(panel.effects["styleModule"].is_u64());
        assert!(panel.effects["scriptModule"].is_null());
        for (route, expect) in [
            ("css/test---scoped-style.css", StatusCode::OK),
            ("css/test---scoped-style.global.css", StatusCode::NOT_FOUND),
            ("js/test---scoped-style.js", StatusCode::NOT_FOUND),
            ("css/test---unknown.css", StatusCode::NOT_FOUND),
            ("css/test%2Fscoped-style.css", StatusCode::NOT_FOUND),
        ] {
            let request = Request::get(format!("https://test.example/oxwire/{route}")).body(Body::empty())?;
            let response = panel.browser.send(request).await;
            assert_eq!(response.status(), expect, "{route}");
            if expect == StatusCode::OK {
                assert_eq!(
                    response.headers()[header::CONTENT_TYPE],
                    "text/css; charset=utf-8"
                );
                assert!(response.body().contains(r#"[wire\:name="test::scoped-style"]"#));
            }
        }
        Ok(())
    })
}

#[crate::component(template = r#"<div>
@island(name: 'eager')<b>Selected eager</b>@endisland
@island(name: 'lazy', lazy: true)<b>Selected lazy</b>@endisland
</div>"#)]
#[derive(Default, Serialize, Deserialize)]
struct IslandPreflight {}

static ISLAND_WRITES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[crate::actions]
impl IslandPreflight {
    pub fn write(&mut self) {
        ISLAND_WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    #[renderless]
    pub fn background(&mut self) -> &'static str {
        "no selection needed"
    }

    #[renderless]
    pub async fn evict_and_select(&mut self, #[cx] cx: &mut Cx, stream: bool) -> Result<()> {
        self.write();
        self.evict().await?;
        if stream {
            cx.stream_island(crate::Island::new("eager"));
        } else {
            cx.render_island(crate::Island::new("eager"));
        }
        Ok(())
    }

    pub async fn evict(&mut self) -> Result<()> {
        laravel::resolve::<Arc<crate::provider::Runtime>>()
            .await?
            .islands
            .clear_for_test();
        Ok(())
    }
}

#[test]
fn island_preflight_pins_bindings_and_claims_loads_before_actions() -> Result<()> {
    run(async {
        use std::sync::atomic::Ordering::Relaxed;
        let app = app();
        let mut panel = test::<IslandPreflight>(&app).mount(()).await;
        panel.assert_status(200);
        let write = json!({"method": "write", "params": []});
        let lazy = json!({"method": "__lazyLoadIsland", "params": [], "metadata": {"island": {"name": "lazy", "mode": "morph"}}});

        let original = panel.raw_snapshot.clone();
        panel.commit_batch((), [lazy.clone()]).await.assert_status(200);
        panel.raw_snapshot = original;
        // A replay of the original signed snapshot cannot redeem the same grant.
        panel
            .commit_batch((), [write.clone(), lazy.clone()])
            .await
            .assert_status(419);
        assert_eq!(ISLAND_WRITES.load(Relaxed), 0);

        let mut panel = test::<IslandPreflight>(&app).mount(()).await;
        panel.assert_status(200);
        let mut tampered: Value = serde_json::from_str(&panel.raw_snapshot)?;
        tampered["memo"]["oxwireIslandDescriptors"][0] = json!("dGFtcGVyZWQ=");
        // A modified descriptor in a later component rejects the bundle
        // before the first component's write, even without an island target.
        let mut earlier = test::<IslandPreflight>(&app).mount(()).await;
        let payload = json!({
            "_token": earlier.csrf,
            "components": [
                {"snapshot": earlier.raw_snapshot, "updates": {}, "calls": [write]},
                {"snapshot": tampered.to_string(), "updates": {}, "calls": []},
            ],
        });
        let (response, _) = earlier
            .request(
                Method::POST,
                &earlier.update.clone().expect("missing update URL"),
                Some(payload),
                Extensions::new(),
                false,
            )
            .await;
        assert_eq!(response.status.as_u16(), 419);
        assert_eq!(ISLAND_WRITES.load(Relaxed), 0);

        let background = json!({"method": "background", "params": [], "metadata": {"island": {"name": "eager", "mode": "morph"}}});
        panel
            .commit_batch((), [background])
            .await
            .assert_status(200)
            .assert_returned("no selection needed")
            .assert_render_skipped();
        assert!(panel.effects.get("islandFragments").is_none());

        // Eviction by an earlier call does not invalidate this admitted selection.
        panel
            .commit_batch((), [json!({"method": "evict", "params": []}), lazy])
            .await
            .assert_status(200);
        assert!(
            panel.effects["islandFragments"][0]
                .as_str()
                .unwrap_or_else(|| panic!("missing selected fragment"))
                .contains("Selected lazy")
        );
        for stream in [false, true] {
            let mut panel = test::<IslandPreflight>(&app).mount(()).await;
            let select = json!({"method": "evict_and_select", "params": [stream]});
            // This action has no client target and evicts its own binding
            // after writing but before its queued output is rendered.
            panel.commit_batch((), [select.clone()]).await.assert_status(200);
            assert!(panel.response().body().contains("Selected eager"));
            assert_eq!(panel.response().headers.contains_key("x-livewire-stream"), stream);

            let writes = ISLAND_WRITES.load(Relaxed);
            panel.commit_batch((), [select]).await.assert_status(200);
            assert_eq!(ISLAND_WRITES.load(Relaxed), writes + 1);
            assert!(panel.response().body().contains("Selected eager"));
        }
        Ok(())
    })
}

#[test]
fn first_request_on_fresh_worker_remints_and_resumes_a_lazy_island() -> Result<()> {
    run(async {
        let mounting_worker = app();
        let mut panel = test::<IslandPreflight>(&mounting_worker).mount(()).await;
        panel.assert_status(200);
        let original = panel.raw_snapshot.clone();

        // Keep the cookie session and signed snapshot, but do not render any
        // view on the receiving app before sending its first HTTP request.
        let fresh_worker = app();
        panel.browser.router = OxwireServiceProvider::router(fresh_worker.clone()).await?;
        let load = json!({"method": "__lazyLoadIsland", "params": [], "metadata": {"island": {"name": "lazy", "mode": "morph"}}});
        panel.commit_batch((), [load.clone()]).await.assert_status(200);
        assert!(panel.response().body().contains("Selected lazy"));

        fresh_worker
            .resolve::<Arc<crate::provider::Runtime>>()
            .await
            .islands
            .clear_for_test();
        panel.raw_snapshot = original;
        panel.commit_batch((), [load]).await.assert_status(419);
        Ok(())
    })
}

#[crate::component(
    features(SelectIsland),
    template = r#"<div>@island(name: 'summary')<b>Selected summary</b>@endisland</div>"#
)]
#[derive(Default, Serialize, Deserialize)]
struct HookIsland {
    stream: Option<bool>,
}

static ISLAND_CALLBACKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl crate::Hooks for HookIsland {
    fn updated(&mut self, _: &crate::Path<'_>, cx: &mut Cx) -> Result<()> {
        ISLAND_CALLBACKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        cx.skip_render();
        if self.stream == Some(true) {
            cx.stream_island(crate::Island::new("summary"));
        } else {
            cx.render_island(crate::Island::new("summary"));
        }
        Ok(())
    }
}

#[crate::actions]
impl HookIsland {
    pub fn select(&mut self) {}
}

struct SelectIsland;

impl crate::Feature<HookIsland> for SelectIsland {
    fn call(&self, _: &mut HookIsland, method: &str, cx: &mut Cx) -> Result<Option<Value>> {
        if method != "select" {
            return Ok(None);
        }
        ISLAND_CALLBACKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        cx.skip_render();
        cx.render_island(crate::Island::new("summary"));
        Ok(Some(Value::Null))
    }
}

#[test]
fn island_preflight_pins_targets_chosen_by_updated_hooks_and_features() -> Result<()> {
    run(async {
        use std::sync::atomic::Ordering::Relaxed;

        let app = app();
        for (updates, calls, stream) in [
            (json!({"stream": false}), json!([]), false),
            (json!({"stream": true}), json!([]), true),
            (json!({}), json!([{"method": "select", "params": []}]), false),
        ] {
            let mut first = test::<IslandPreflight>(&app).mount(()).await;
            let mut target = test::<HookIsland>(&app).mount(()).await;
            first.assert_status(200);
            target.assert_status(200);
            let update = first.update.clone().expect("missing update URL");
            let payload = json!({
                "_token": first.csrf,
                "components": [
                    {"snapshot": first.raw_snapshot, "updates": {}, "calls": [{"method": "evict", "params": []}]},
                    {"snapshot": target.raw_snapshot, "updates": updates, "calls": calls},
                ],
            });
            let before = ISLAND_CALLBACKS.load(Relaxed);
            // Both snapshots are warm at admission. The first action evicts
            // the entire cache before the second component chooses its target.
            let (response, _) = first
                .request(
                    Method::POST,
                    &update,
                    Some(payload.clone()),
                    Extensions::new(),
                    false,
                )
                .await;
            assert_eq!(response.status.as_u16(), 200, "{}", response.body());
            assert_eq!(response.headers.contains_key("x-livewire-stream"), stream);
            let final_payload = decode(response.body().lines().last().unwrap_or_default());
            assert!(final_payload["components"][1]["snapshot"].is_string());
            let fragment = if stream {
                let frame = decode(response.body().lines().next().unwrap_or_default());
                assert_eq!(frame["body"]["type"], "island");
                frame["body"]["islandFragment"].clone()
            } else {
                final_payload["components"][1]["effects"]["islandFragments"][0].clone()
            };
            assert!(
                fragment
                    .as_str()
                    .is_some_and(|html| html.contains("Selected summary"))
            );
            assert_eq!(ISLAND_CALLBACKS.load(Relaxed), before + 1);

            // The second snapshot now re-mints its selection from the
            // signed descriptor before the hook or feature picks a target.
            let cold = json!({"_token": first.csrf, "components": [payload["components"][1]]});
            let (response, _) = first
                .request(Method::POST, &update, Some(cold), Extensions::new(), false)
                .await;
            assert_eq!(response.status.as_u16(), 200, "{}", response.body());
            assert_eq!(response.headers.contains_key("x-livewire-stream"), stream);
            assert!(response.body().contains("Selected summary"));
            assert_eq!(ISLAND_CALLBACKS.load(Relaxed), before + 2);
        }
        Ok(())
    })
}

#[crate::component(guard = ordered_guard, template = "<div></div>")]
#[derive(Default, Serialize, Deserialize)]
struct OrderedUpdate {
    #[locked]
    label: String,
    first: u32,
    second: u32,
}

static UPDATE_ORDER: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn ordered_event(event: String) {
    UPDATE_ORDER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(event);
}

async fn ordered_guard(_: &mut crate::GuardCx) -> Result<()> {
    ordered_event("guard".into());
    Ok(())
}

#[crate::actions]
impl OrderedUpdate {
    fn mount(&mut self, label: String) {
        self.label = label;
    }

    #[renderless]
    pub fn write(&mut self, amount: u32) {
        ordered_event(format!("{}:write:{amount}", self.label));
    }
}

impl crate::Hooks for OrderedUpdate {
    fn hydrate(&mut self, _: &mut Cx) -> Result<()> {
        ordered_event(format!("{}:hydrate", self.label));
        Ok(())
    }

    fn updating(&mut self, path: &crate::Path<'_>, _: &Value, _: &mut Cx) -> Result<()> {
        ordered_event(format!("{}:updating:{}", self.label, path.segments().join(".")));
        Ok(())
    }

    fn updated(&mut self, path: &crate::Path<'_>, _: &mut Cx) -> Result<()> {
        ordered_event(format!("{}:updated:{}", self.label, path.segments().join(".")));
        Ok(())
    }
}

#[test]
fn typed_writes_and_action_binding_follow_livewire_component_order() -> Result<()> {
    run(async {
        let app = app();
        let mut first = test::<OrderedUpdate>(&app).mount(json!({"label": "first"})).await;
        let second = test::<OrderedUpdate>(&app)
            .mount(json!({"label": "second"}))
            .await;
        let good_call = json!({"method": "write", "params": [3]});
        let bad_call = json!({"method": "write", "params": [{}]});
        let unknown_call = json!({"method": "unknown", "params": []});
        let update = first.update.clone().expect("missing update URL");
        let take_trace = || std::mem::take(&mut *UPDATE_ORDER.lock().unwrap_or_else(PoisonError::into_inner));
        take_trace();
        for (updates, calls, expected) in [
            (
                json!({"first": 1, "second": {"not": "an integer"}}),
                json!([good_call]),
                vec!["second:updating:first", "second:updating:second"],
            ),
            (
                json!({"first": 1}),
                json!([good_call, bad_call]),
                vec!["second:updating:first", "second:updated:first", "second:write:3"],
            ),
            (
                json!({"first": 1}),
                json!([good_call, unknown_call]),
                vec!["second:updating:first", "second:updated:first", "second:write:3"],
            ),
        ] {
            let payload = json!({
                "_token": first.csrf,
                "components": [
                    {"snapshot": first.raw_snapshot, "updates": {}, "calls": [good_call]},
                    {"snapshot": second.raw_snapshot, "updates": updates, "calls": calls},
                ],
            });
            let (response, _) = first
                .request(Method::POST, &update, Some(payload), Extensions::new(), false)
                .await;
            assert_eq!(response.status.as_u16(), 419, "{}", response.body());
            let mut trace = vec![
                "guard",
                "first:hydrate",
                "first:write:3",
                "guard",
                "second:hydrate",
            ];
            trace.extend(expected);
            assert_eq!(take_trace(), trace);
        }
        Ok(())
    })
}

#[crate::component(template = r#"<div>@island(name: 'summary')<b>First frame</b>@endisland</div>"#)]
#[derive(Default, Serialize, Deserialize)]
struct IslandDisconnect {
    pause_view: bool,
}

static ISLAND_ACTION_SUSPENDED: tokio::sync::Notify = tokio::sync::Notify::const_new();
static ISLAND_VIEW_SUSPENDED: tokio::sync::Notify = tokio::sync::Notify::const_new();

#[crate::actions]
impl IslandDisconnect {
    pub async fn evict_and_stream(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        laravel::resolve::<Arc<crate::provider::Runtime>>()
            .await?
            .islands
            .clear_for_test();
        cx.stream_island(crate::Island::new("summary"));
        Ok(())
    }

    pub async fn suspend(&mut self) {
        ISLAND_ACTION_SUSPENDED.notify_one();
        std::future::pending::<()>().await;
    }

    pub async fn stream_before_view(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        laravel::resolve::<Arc<crate::provider::Runtime>>()
            .await?
            .islands
            .clear_for_test();
        cx.stream("status").append("First frame").await?;
        self.pause_view = true;
        Ok(())
    }

    async fn with(&self) -> Value {
        if self.pause_view {
            ISLAND_VIEW_SUSPENDED.notify_one();
            std::future::pending::<()>().await;
        }
        json!({})
    }
}

#[test]
fn island_disconnect_releases_evicted_pins_before_the_deadline() -> Result<()> {
    assert_island_disconnect(
        json!([
            {"method": "evict_and_stream", "params": []},
            {"method": "suspend", "params": []},
        ]),
        &ISLAND_ACTION_SUSPENDED,
    )
}

#[test]
fn island_disconnect_releases_evicted_pins_during_async_view_preparation() -> Result<()> {
    assert_island_disconnect(
        json!([{"method": "stream_before_view", "params": []}]),
        &ISLAND_VIEW_SUSPENDED,
    )
}

fn assert_island_disconnect(calls: Value, suspended: &'static tokio::sync::Notify) -> Result<()> {
    run(async move {
        use std::time::Duration;

        use futures_util::StreamExt as _;

        let app = app();
        let mut panel = test::<IslandDisconnect>(&app).mount(()).await;
        panel.assert_status(200);
        let runtime = app.resolve::<Arc<crate::provider::Runtime>>().await;
        let pins = runtime.islands.pins_for_test();
        assert_eq!(pins.len(), 1);
        let payload = json!({
            "_token": panel.csrf,
            "components": [{
                "snapshot": panel.raw_snapshot,
                "updates": {},
                "calls": calls,
            }],
        });
        let request = Request::post(panel.update.as_deref().expect("missing update URL"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::REFERER, &panel.page)
            .header("x-livewire", "1")
            .body(Body::from(payload.to_string()))?;
        let short = Duration::from_secs(3);
        let response = tokio::time::timeout(short, panel.browser.send_http(request))
            .await
            .expect("update never committed a stream");
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().contains_key("x-livewire-stream"));
        let mut body = response.into_body().into_data_stream();
        let first = tokio::time::timeout(short, body.next())
            .await
            .expect("first frame timed out")
            .expect("stream ended before first frame")?;
        assert!(std::str::from_utf8(&first)?.contains("First frame"));
        tokio::time::timeout(short, suspended.notified())
            .await
            .expect("the update did not reach the pending stage");
        assert!(
            runtime.islands.pins_for_test().is_empty(),
            "the cache still owns the binding"
        );
        assert_eq!(
            pins[0].strong_count(),
            1,
            "the admitted bundle should still hold its pin"
        );

        drop(body);
        tokio::time::timeout(short, async {
            while pins[0].strong_count() != 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the disconnect left an evicted island pinned by the suspended update");
        Ok(())
    })
}

#[crate::component(
    template = r#"<div>@island(name: 'summary', with: {label: 'initial'})<b>{{ label }}</b>@endisland</div>"#
)]
#[derive(Default, Serialize, Deserialize)]
struct IslandRenderHooks {
    early_stream: bool,
}

impl crate::Hooks for IslandRenderHooks {
    fn rendering(&mut self, cx: &mut Cx) {
        if cx.is_update() {
            let island = crate::Island::new("summary").with("label", json!("from rendering"));
            if self.early_stream {
                cx.stream_island(island);
            } else {
                cx.render_island(island);
            }
        }
    }

    fn rendered(&mut self, html: &str, cx: &mut Cx) {
        if cx.is_update() {
            assert!(html.contains("mode=skip"), "the root did not render normally");
            let island = crate::Island::new("summary").with("label", json!("from rendered"));
            if self.early_stream {
                cx.render_island(island);
            } else {
                cx.stream_island(island);
            }
        }
    }
}

#[test]
fn island_render_hooks_deliver_fragments_and_streams_without_skipping_the_root() -> Result<()> {
    run(async {
        let app = app();
        for (early_stream, streamed, fragment) in [
            (true, "from rendering", "from rendered"),
            (false, "from rendered", "from rendering"),
        ] {
            let mut panel = test::<IslandRenderHooks>(&app).mount(()).await;
            panel.assert_status(200);
            panel
                .commit_batch(json!({"early_stream": early_stream}), json!([]))
                .await
                .assert_status(200);
            let response = panel.response();
            assert!(response.headers.contains_key("x-livewire-stream"));
            let mut lines = response.body().lines();
            let frame = decode(lines.next().expect("missing island stream"));
            assert_eq!(frame["body"]["type"], "island");
            assert!(
                frame["body"]["islandFragment"]
                    .as_str()
                    .is_some_and(|html| html.contains(streamed))
            );
            let payload = decode(lines.next().expect("missing final update"));
            assert!(lines.next().is_none());
            let effects = &payload["components"][0]["effects"];
            assert!(
                effects["html"]
                    .as_str()
                    .is_some_and(|html| html.contains("mode=skip"))
            );
            assert!(
                effects["islandFragments"][0]
                    .as_str()
                    .is_some_and(|html| html.contains(fragment))
            );
        }
        Ok(())
    })
}

#[crate::component(
    lazy,
    template = r#"<main><h1>Loaded root</h1>@island(name: 'summary', with: {label: 'initial'})<b>{{ label }}</b>@endisland</main>"#
)]
#[derive(Default, Serialize, Deserialize)]
struct LazyIslandRenderHook {}

impl crate::Hooks for LazyIslandRenderHook {
    fn rendered(&mut self, _: &str, cx: &mut Cx) {
        if cx.is_update() {
            cx.render_island(crate::Island::new("summary").with("label", json!("from rendered")));
        }
    }
}

#[test]
fn island_rendered_hook_can_target_an_island_first_declared_on_lazy_resume() -> Result<()> {
    run(async {
        let app = app();
        let mut panel = test::<LazyIslandRenderHook>(&app).mount(()).await;
        panel.assert_status(200);
        let memo = &decode(&panel.raw_snapshot)["memo"];
        assert_eq!(memo["lazyLoaded"], false);
        assert!(memo["islands"].as_array().is_none_or(Vec::is_empty));
        let argument = lazy_island_resume_argument(panel.html());

        panel
            .commit_batch(json!({}), json!([{"method": "__lazyLoad", "params": [argument]}]))
            .await
            .assert_status(200);
        let payload = decode(panel.response().body());
        let effects = &payload["components"][0]["effects"];
        assert!(effects["html"].as_str().is_some_and(|html| {
            html.contains("<h1>Loaded root</h1>") && html.contains("<b>initial</b>")
        }));
        assert!(
            effects["islandFragments"][0]
                .as_str()
                .is_some_and(|html| html.contains("<b>from rendered</b>"))
        );
        Ok(())
    })
}

fn lazy_island_resume_argument(html: &str) -> String {
    let placeholder = scraper::Html::parse_fragment(html);
    placeholder
        .tree
        .nodes()
        .filter_map(scraper::ElementRef::wrap)
        .find_map(|element| element.attr("x-intersect"))
        .and_then(|value| value.strip_prefix("$wire.__lazyLoad('"))
        .and_then(|value| value.strip_suffix("')"))
        .expect("missing lazy load argument")
        .to_owned()
}

#[crate::component(
    lazy,
    template = r#"<div>@island(name: 'summary')<b>New binding</b>@endisland</div>"#
)]
#[derive(Default, Serialize, Deserialize)]
struct LazyIslandDisconnect {}

static LAZY_ISLAND_VIEW_SUSPENDED: tokio::sync::Notify = tokio::sync::Notify::const_new();
static LAZY_ISLAND_PIN: Mutex<Option<std::sync::Weak<crate::islands::Binding>>> = Mutex::new(None);

#[crate::actions]
impl LazyIslandDisconnect {
    async fn mount(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.stream("status").append("First frame").await
    }

    async fn with(&self) -> Value {
        // Root view data is prepared before the frame exists. Only suspend
        // inside the first island, after the frame has staged its binding.
        if let Ok(Some(pin)) = crate::page::with_islands(|islands| islands.staged_pin_for_test()) {
            *LAZY_ISLAND_PIN.lock().unwrap_or_else(PoisonError::into_inner) = Some(pin);
            LAZY_ISLAND_VIEW_SUSPENDED.notify_one();
            std::future::pending::<()>().await;
        }
        json!({})
    }
}

#[test]
fn island_disconnect_releases_first_lazy_resume_pin_during_its_with() -> Result<()> {
    run(async {
        use std::time::Duration;

        use futures_util::StreamExt as _;

        let app = app();
        let mut panel = test::<LazyIslandDisconnect>(&app).mount(()).await;
        panel.assert_status(200);
        let memo = &decode(&panel.raw_snapshot)["memo"];
        assert_eq!(memo["lazyLoaded"], false);
        assert!(memo["islands"].as_array().is_none_or(Vec::is_empty));
        let argument = lazy_island_resume_argument(panel.html());
        let payload = json!({
            "_token": panel.csrf,
            "components": [{
                "snapshot": panel.raw_snapshot,
                "updates": {},
                "calls": [{"method": "__lazyLoad", "params": [argument]}],
            }],
        });
        let request = Request::post(panel.update.as_deref().expect("missing update URL"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::REFERER, &panel.page)
            .header("x-livewire", "1")
            .body(Body::from(payload.to_string()))?;
        let short = Duration::from_secs(3);
        let response = tokio::time::timeout(short, panel.browser.send_http(request))
            .await
            .expect("lazy resume never committed a stream");
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().contains_key("x-livewire-stream"));
        let mut body = response.into_body().into_data_stream();
        let first = tokio::time::timeout(short, body.next())
            .await
            .expect("first frame timed out")
            .expect("stream ended before first frame")?;
        assert!(std::str::from_utf8(&first)?.contains("First frame"));
        tokio::time::timeout(short, LAZY_ISLAND_VIEW_SUSPENDED.notified())
            .await
            .expect("the first island's with() did not suspend");
        let pin = LAZY_ISLAND_PIN
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .expect("the island did not stage a binding");
        assert_eq!(pin.strong_count(), 1, "only the active frame owns the binding");

        drop(body);
        tokio::time::timeout(short, async {
            while pin.strong_count() != 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the disconnected lazy resume left its first island pinned");
        Ok(())
    })
}

#[crate::component(lazy, template = "<section>Ready: {{ amount }}</section>")]
#[derive(Default, Serialize, Deserialize)]
struct LazyTestPanel {
    amount: u32,
}

#[crate::actions]
impl LazyTestPanel {
    fn placeholder() -> &'static str {
        "<section>Waiting</section>"
    }

    fn mount(&mut self, start: u32) {
        self.amount = start + 1;
    }
}

#[test]
fn lazy_test_mounts_use_the_placeholder_until_the_signed_resume() {
    run(async {
        let app = app();
        let mut pending = test::<LazyTestPanel>(&app).mount(json!({"start": 2})).await;
        let native = decode(include_str!("../../tests/fixtures/native/devtools/wp7.json"));
        assert_eq!(json!(pending.is_lazy_pending()), native["lazy"]["pending"]);
        assert_eq!(
            pending.get("amount").as_ref(),
            Some(&native["lazy"]["pending_amount"])
        );
        pending.assert_see("Waiting").assert_set("amount", 0);
        pending
            .load_lazy()
            .await
            .assert_ok()
            .assert_see("Ready: 3")
            .assert_set("amount", 3);
        assert!(!pending.is_lazy_pending());

        let mut eager = test::<LazyTestPanel>(&app)
            .without_lazy_loading()
            .mount(json!({"start": 5}))
            .await;
        assert!(!eager.is_lazy_pending());
        assert_eq!(json!(eager.html().contains("Ready: 6")), native["lazy"]["eager"]);
        assert_eq!(
            eager.get("amount").as_ref(),
            Some(&native["lazy"]["eager_amount"])
        );
        eager
            .assert_dont_see("Waiting")
            .assert_see("Ready: 6")
            .assert_set("amount", 6);

        let mut deferred = test::<LazyTestPanel>(&app)
            .mount(json!({"defer": true, "start": 7}))
            .await;
        deferred
            .assert_see_html("x-init=")
            .load_lazy()
            .await
            .assert_see("Ready: 8");
    });
}

#[derive(Debug)]
struct TestFailure;

impl std::fmt::Display for TestFailure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("synthetic application failure")
    }
}

impl std::error::Error for TestFailure {}

#[test]
fn http_assertions_observe_the_latest_response_not_component_effects() {
    run(async {
        let user = member();
        let mut panel = test::<Panel>(&app())
            .acting_as(&user)
            .with_cookie("theme", "dark")
            .mount(json!({"initial": 2, "q": "draft"}))
            .await;
        panel
            .assert_header_contains("Content-Type", "text/html")
            .assert_header_present("set-cookie")
            .assert_header_missing("location")
            .assert_cookie_present("laravel_session")
            .assert_cookie_missing("theme")
            .assert_view_is("oxwire-inline::component")
            .assert_view_has("view_only", 42)
            .assert_view_present("count")
            .assert_view_missing("private")
            .assert_view_where("view_only", |n: u32| n > 40)
            .assert_see_in_order(&["4", "2"])
            .assert_session_has("mount_cookie", true)
            .assert_session_present("seen")
            .assert_session_where("seen", |n: u32| n == 1)
            .assert_session_missing("unused")
            .assert_session_missing_input("password")
            .assert_authenticated_as(&user)
            .assert_authenticated()
            .assert_nothing_reported();
        fails!(panel.assert_guest());

        panel
            .call("skip", ())
            .await
            .assert_header_contains("content-type", "application/json")
            .assert_json_count_at("components", 1)
            .assert_json_path_where("components.0.snapshot", |snapshot: String| !snapshot.is_empty())
            .assert_json_missing_path("components.0.effects.html")
            .assert_json_structure(json!({"components": {"*": ["snapshot", "effects"]}}))
            .assert_exact_json_structure(
                json!({"components": {"*": ["snapshot", "effects"]}, "assets": null}),
            )
            .assert_json_matches(|body| body["components"].is_array())
            .assert_valid(&[]);
        fails!(panel.assert_view_present("count"));
        fails!(panel.assert_json_path("components.0", "not a component"));

        panel
            .call("reported_failure", ())
            .await
            .assert_internal_server_error()
            .assert_error::<TestFailure>()
            .assert_error_where(|error: &TestFailure| error.to_string().contains("synthetic"))
            .assert_reported::<TestFailure>()
            .assert_not_reported::<std::io::Error>();
        fails!(panel.assert_nothing_reported());

        let mut guest = test::<Panel>(&app()).mount(()).await;
        guest.assert_guest();
    });
}

#[test]
fn http_assertions_distinguish_validation_cookies_and_body_errors() {
    run(async {
        let app = app();
        let mut invalid = test::<Panel>(&app)
            .with_headers([("x-test-wp7-json", "1")])
            .mount(())
            .await;
        invalid
            .assert_unprocessable()
            .assert_header("x-example", "value")
            .assert_cookie("theme", "dark")
            .assert_cookie_expired("obsolete")
            .assert_invalid(&["name"])
            .assert_invalid_in("checkout", &["name"])
            .assert_invalid_messages(&[("name", "equired")])
            .assert_valid(&["other"])
            .assert_session_has_input("name", "Example")
            .assert_json_count(2)
            .assert_json_count_at("items.*", 2)
            .assert_json_path_where("items.*", |items: Vec<u32>| items == [2, 1])
            .assert_json(json!({"items": [2]}))
            .assert_json_fragment(json!({"name": ["Required"]}))
            .assert_json_missing(json!({"name": ["Different"]}))
            .assert_exact_json(json!({"items": [2, 1], "errors": {"name": ["Required"]}}))
            .assert_similar_json(json!({"items": [1, 2], "errors": {"name": ["Required"]}}));
        fails!(invalid.assert_valid(&[]));
        fails!(invalid.assert_cookie_missing("obsolete"));
        fails!(invalid.assert_json_path("items.0", 1));

        let page = test::<Panel>(&app)
            .with_headers([("x-test-wp7-head", "1")])
            .mount(())
            .await;
        let _ = page.assert_head().title("Example");

        let mut truncated = test::<Panel>(&app)
            .with_headers([("x-test-wp7-stream", "1")])
            .mount(())
            .await;
        truncated
            .assert_ok()
            .assert_body_failed()
            .assert_reported::<TestFailure>();
        assert_eq!(truncated.response().body(), "Partial");
    });
}

fn json_assertion_oracle() -> Value {
    decode(include_str!(
        "../../tests/fixtures/native/devtools/http-assertions.json"
    ))
}

fn failure_message(check: impl FnOnce()) -> String {
    let payload = catch_unwind(AssertUnwindSafe(check)).expect_err("assertion should fail");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|message| (*message).to_owned())
        })
        .expect("expected a textual failure")
}

#[test]
fn http_json_assertions_match_the_pinned_laravel_verdicts() {
    run(async {
        let app = app();
        let cases = json_assertion_oracle();
        for (name, case) in cases.as_object().expect("expected named oracle cases") {
            let mut visit = test::<Panel>(&app)
                .with_headers([("x-test-wp7-json-oracle", name.as_str())])
                .mount(())
                .await;
            visit.assert_unprocessable();
            let expected = case["expected"].clone();
            let result = catch_unwind(AssertUnwindSafe(|| {
                match case["method"].as_str() {
                    Some("assertJsonFragment") => visit.assert_json_fragment(expected),
                    Some("assertJsonMissing") => visit.assert_json_missing(expected),
                    Some("assertJsonMissingPath") => {
                        visit.assert_json_missing_path(expected.as_str().expect("expected a JSON path"))
                    }
                    Some("assertJsonPath") => visit.assert_json_path(
                        expected["path"].as_str().expect("expected a JSON path"),
                        &expected["value"],
                    ),
                    Some("assertExactJsonStructure") => visit.assert_exact_json_structure(expected),
                    _ => panic!("unknown oracle method in {name}"),
                };
            }));
            assert_eq!(
                json!(result.is_ok()),
                case["passed"],
                "Laravel verdict for {name}"
            );
        }
    });
}

#[test]
fn http_json_assertions_reject_malformed_bytes_and_report_mismatches() {
    run(async {
        let app = app();
        for (mode, lossy) in [("utf8", "{\"value\":\"�\"}"), ("syntax", "{\"value\":}")] {
            let mut visit = test::<Panel>(&app)
                .with_headers([("x-test-wp7-invalid-body", mode)])
                .mount(())
                .await;
            visit.assert_unprocessable();
            assert_eq!(visit.response().body(), lossy);
            let message = failure_message(|| {
                visit.assert_exact_json(json!({"value": "�"}));
            });
            assert!(
                message.contains("expected valid response JSON") && message.contains("422"),
                "{message}"
            );
            fails!(visit.assert_json_missing_path("absent"));
        }

        let mut visit = test::<Panel>(&app)
            .with_headers([("x-test-wp7-json", "1")])
            .mount(())
            .await;
        let message = failure_message(|| {
            visit.assert_header("x-example", "expected-value");
        });
        for part in ["x-example", "expected-value", "observed", "value", "422"] {
            assert!(message.contains(part), "{message}");
        }
        let message = failure_message(|| {
            visit.assert_json_path("items.0", "expected-item");
        });
        for part in ["items.0", "expected-item", "observed", "2"] {
            assert!(message.contains(part), "{message}");
        }
        let message = failure_message(|| {
            visit.assert_json_missing_path("items.*");
        });
        for part in ["items.*", "absent", "observed", "items.0"] {
            assert!(message.contains(part), "{message}");
        }
    });
}
