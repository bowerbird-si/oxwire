use oxwire::{RenderView, prelude::*};

#[oxwire::component(view = "counter-fixture::page-effects")]
#[derive(Serialize, Deserialize)]
pub struct PageEffects {
    message: String,
    #[locked]
    protected: String,
}

impl Default for PageEffects {
    fn default() -> Self {
        Self {
            message: "First".into(),
            protected: "Protected".into(),
        }
    }
}

#[oxwire::actions]
impl PageEffects {
    fn with(&self, #[cx] cx: &mut Cx) -> Result<Value> {
        let csp = laravel::config().section::<oxwire::OxwireConfig>().csp;
        cx.select_view(
            RenderView::named("counter-fixture::page-effects")
                .extends("counter-fixture::page-effects-layout")
                .section("demo")
                .layout_data(json!({"heading": "Page effects", "title": "Page effects title"}))
                .layout_data(json!({"heading": "Not selected"}))
                .response(move |response| {
                    response.headers_mut().insert(
                        "x-fixture-page",
                        laravel::http::HeaderValue::from_static("mutated"),
                    );
                    if csp {
                        response.headers_mut().insert(
                            "content-security-policy",
                            laravel::http::HeaderValue::from_static(
                                "script-src 'self'; object-src 'none'; base-uri 'none'",
                            ),
                        );
                    }
                }),
        );
        Ok(Value::Null)
    }

    pub fn change(&mut self) {
        self.message = "Second".into();
    }
}
