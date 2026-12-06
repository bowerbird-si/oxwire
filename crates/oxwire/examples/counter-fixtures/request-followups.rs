use laravel::http::{Middleware, Next, Request, Response};
use oxwire::{Model, WireModel, prelude::*};

/// Fixture record addressable through the action loader.
pub struct Row(u64);

impl WireModel for Row {
    type Key = u64;

    fn wire_key(&self) -> u64 {
        self.0
    }

    async fn load(key: u64) -> Result<Option<Self>> {
        Ok((key == 1 || key == 2).then_some(Self(key)))
    }
}

#[oxwire::component(view = "counter-fixture::request-followups")]
#[derive(Serialize, Deserialize)]
pub struct RequestFollowups {
    caption: String,
}

impl Default for RequestFollowups {
    fn default() -> Self {
        Self {
            caption: "None".into(),
        }
    }
}

#[oxwire::actions]
impl RequestFollowups {
    #[renderless]
    pub async fn emit_frame(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.stream("answer").append("kept").await
    }

    pub fn select(&mut self, row: Model<Row>) -> Result<()> {
        self.caption = if row.get()?.0 == 1 { "First" } else { "Second" }.into();
        Ok(())
    }
}

pub async fn page(request: Request) -> Response {
    laravel::view::use_csp_nonce("fixture-runtime");
    let eval = if laravel::config().section::<oxwire::OxwireConfig>().csp {
        ""
    } else {
        " 'unsafe-eval'"
    };
    let fallback = request.uri().query().is_some_and(|query| {
        form_urlencoded::parse(query.as_bytes()).any(|(key, value)| key == "script" && value == "config")
    });
    Response::new(oxwire::view(
        "counter-fixture::request-followups-page",
        json!({"fallback": fallback}),
    ))
    .with_header(
        "content-security-policy",
        format!("script-src 'nonce-fixture-runtime'{eval}; object-src 'none'; base-uri 'none'"),
    )
}

pub struct UpdateRoute;

impl Middleware for UpdateRoute {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        if request.route("tenant") != Some("orchard") {
            return Err(laravel::abort(403));
        }
        Ok(next
            .run(request)
            .await
            .with_header("x-fixture-update-route", "custom"))
    }
}

pub struct ScriptRoute;

impl Middleware for ScriptRoute {
    async fn handle(&self, request: Request, next: Next) -> Result<Response> {
        Ok(next
            .run(request)
            .await
            .with_header("x-fixture-script-route", "custom"))
    }
}
