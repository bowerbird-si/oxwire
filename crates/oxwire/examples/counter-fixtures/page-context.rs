use laravel::{
    http::{Middleware, Next, Request, Response},
    routing::RouteModel,
};
use oxwire::prelude::*;

#[derive(Clone)]
pub struct Entry(&'static str);

impl RouteModel for Entry {
    const PARAMETER: &'static str = "entry";
    type Key = String;

    async fn find(key: String) -> Result<Option<Self>> {
        Ok((key == "welcome").then_some(Self("Hello")))
    }
}

#[oxwire::component(view = "counter-fixture::page-context")]
#[layout("counter-fixture::page-context-layout")]
#[title("Page context")]
#[derive(Serialize, Deserialize, Default)]
pub struct PageContext {
    message: String,
    count: i32,
    locale: String,
}

#[oxwire::actions]
impl PageContext {
    pub fn mount(&mut self, #[route_model] entry: Entry, amount: i32, #[cx] cx: &mut Cx) {
        if amount == 0 {
            cx.redirect("/page-context/welcome/4");
        }
        self.message = entry.0.into();
        self.count = amount;
        self.locale = laravel::context::get_hidden("oxblade.locale").unwrap_or_default();
    }

    pub fn check(&mut self, #[cx] cx: &mut Cx) {
        self.count += 1;
        if let Some(trace) = cx
            .session()
            .and_then(|session| session.get::<String>("fixture.route-trace"))
        {
            self.message = trace;
        }
        self.locale = laravel::context::get_hidden("oxblade.locale").unwrap_or_default();
    }
}

#[derive(Clone, Copy)]
pub struct PageLocale(pub bool);

impl Middleware for PageLocale {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        oxblade_laravel::translation::set_locale("nl")?;
        let mut response = next.run(request).await;
        if self.0 {
            response.headers_mut().insert(
                "content-security-policy",
                laravel::http::HeaderValue::from_static(
                    "script-src 'self'; object-src 'none'; base-uri 'none'",
                ),
            );
        }
        Ok(response)
    }
}

pub struct UpdateRoute;

impl Middleware for UpdateRoute {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        request.session()?.put("fixture.route-trace", "update");
        Ok(next
            .run(request)
            .await
            .with_header("x-fixture-update-route", "custom"))
    }
}

pub struct OriginalRoute<const STAGE: u8>;

impl<const STAGE: u8> Middleware for OriginalRoute<STAGE> {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if oxwire::has_livewire_header(&request) {
            let session = request.session()?;
            let trace = session.get::<String>("fixture.route-trace").unwrap_or_default();
            if STAGE == 1 {
                session.put(
                    "fixture.route-trace",
                    format!("{trace}:{}:{}", request.method(), request.path()),
                );
            } else {
                session.put(
                    "fixture.route-trace",
                    format!("{trace}:{}", request.route("entry").unwrap_or("")),
                );
            }
        }
        Ok(next.run(request).await)
    }
}
