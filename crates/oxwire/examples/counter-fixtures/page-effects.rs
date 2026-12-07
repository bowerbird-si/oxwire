use oxwire::{PhpValue, RenderView, StdObject, prelude::*};

#[oxwire::component(view = "counter-fixture::page-effects")]
#[derive(Serialize, Deserialize)]
pub struct PageEffects {
    profile: PhpValue,
    #[locked]
    protected: String,
}

impl Default for PageEffects {
    fn default() -> Self {
        let mut profile = StdObject::default();
        profile
            .fields_mut()
            .insert("name", PhpValue::String("First".into()));
        Self {
            profile: PhpValue::Object(profile),
            protected: "Protected".into(),
        }
    }
}

#[oxwire::actions]
impl PageEffects {
    fn with(&self, #[cx] cx: &mut Cx) -> Result<Value> {
        let csp = laravel::config().section::<oxwire::OxwireConfig>().csp;
        let message = match &self.profile {
            PhpValue::Object(profile) => match profile.fields().get("name") {
                Some(PhpValue::String(name)) => name.as_str(),
                _ => "",
            },
            _ => "",
        };
        cx.select_view(
            RenderView::named("counter-fixture::page-effects")
                .with("message", message)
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
        let PhpValue::Object(profile) = &mut self.profile else {
            panic!("fixture profile must be an object");
        };
        profile
            .fields_mut()
            .insert("name", PhpValue::String("Second".into()));
    }
}
