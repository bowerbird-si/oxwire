use oxwire::prelude::*;

#[oxwire::component(name = "lifecycle", view = "counter-fixture::lifecycle", features(TracksBoot))]
#[derive(Serialize, Deserialize)]
struct LifecycleFixture {
    trace: String,
    first: String,
    form: std::collections::BTreeMap<String, String>,
}

impl Default for LifecycleFixture {
    fn default() -> Self {
        Self {
            trace: String::new(),
            first: "a".into(),
            form: [("title".into(), "b".into())].into(),
        }
    }
}

impl LifecycleFixture {
    fn mark(&mut self, step: &str) {
        if !self.trace.is_empty() {
            self.trace.push('|');
        }
        self.trace.push_str(step);
    }
}

struct TracksBoot;

impl oxwire::Feature<LifecycleFixture> for TracksBoot {
    fn hook(&self, state: &mut LifecycleFixture, step: oxwire::Lifecycle<'_>, _: &mut Cx) -> Result<()> {
        match step {
            oxwire::Lifecycle::Boot => state.mark("feature"),
            oxwire::Lifecycle::Initialize => state.mark("initialize"),
            _ => {}
        }
        Ok(())
    }

    fn call(&self, state: &mut LifecycleFixture, method: &str, _: &mut Cx) -> Result<Option<Value>> {
        if method == "early_result" {
            state.mark("intercepted");
            return Ok(Some(json!("early")));
        }
        Ok(None)
    }
}

impl oxwire::Hooks for LifecycleFixture {
    fn boot(&mut self, _: &mut Cx) -> Result<()> {
        self.trace = "boot".into();
        Ok(())
    }

    fn booted(&mut self, _: &mut Cx) -> Result<()> {
        self.mark("booted");
        Ok(())
    }

    fn hydrate(&mut self, _: &mut Cx) -> Result<()> {
        self.mark("hydrate");
        Ok(())
    }

    fn updating(&mut self, path: &oxwire::Path<'_>, _: &Value, _: &mut Cx) -> Result<()> {
        self.mark(&format!("before-{}-{}", path.segments().join("."), self.first));
        Ok(())
    }

    fn updated(&mut self, path: &oxwire::Path<'_>, _: &mut Cx) -> Result<()> {
        self.mark(&format!(
            "after-{}-{}",
            path.segments().join("."),
            self.form["title"]
        ));
        Ok(())
    }

    fn rendering(&mut self, _: &mut Cx) {
        self.mark("rendering");
    }

    fn rendered(&mut self, html: &str, _: &mut Cx) {
        self.mark(if html.contains("wire:name=\"lifecycle\"") {
            "rendered"
        } else {
            "missing-root"
        });
    }

    fn dehydrate(&mut self, _: &mut Cx) {
        self.mark("dehydrate");
    }

    fn exception(&mut self, error: &laravel::Error, _: &mut Cx) -> oxwire::Handled {
        if error.to_string().contains("handled fixture error") {
            self.mark("exception");
            oxwire::Handled::Yes
        } else {
            oxwire::Handled::No
        }
    }
}

#[oxwire::actions]
impl LifecycleFixture {
    pub fn mount(&mut self) {
        self.mark("mount");
    }

    #[hydrate(first)]
    fn restored(&mut self) {
        self.mark("hydrate-first");
    }

    #[dehydrate(first)]
    fn storing(&mut self) {
        self.mark("dehydrate-first");
    }

    #[updating(form)]
    fn before_form(&mut self) {
        self.mark("before-form");
    }

    #[updating(form.title)]
    fn before_title(&mut self) {
        self.mark("before-title");
    }

    #[updated(form)]
    fn after_form(&mut self) {
        self.mark("after-form");
    }

    #[updated("form.title")]
    pub(crate) async fn after_title(&mut self, #[cx] _cx: &mut Cx) -> Result<()> {
        self.mark("after-title");
        Ok(())
    }

    pub fn save(&mut self) -> Result<()> {
        self.mark("save");
        Err(laravel::abort_with(500, "handled fixture error"))
    }

    pub fn early_result(&mut self) -> &'static str {
        self.mark("executed");
        "late"
    }

    pub fn replace(&mut self, #[cx] cx: &mut Cx) {
        cx.enable_back_button_cache();
        cx.skip_render_with_html("<article id=\"replacement\">Replaced</article>");
    }

    #[authorize(first_policy, id)]
    #[authorize(second_policy, id)]
    pub fn gated(&mut self, id: u32) {
        self.mark(&format!("gated-{id}"));
    }

    pub async fn with(&self, #[cx] _cx: &mut Cx) -> Result<impl Serialize> {
        Ok(json!({"heading": "Lifecycle"}))
    }
}

async fn first_policy(cx: &mut Cx, id: &u32) -> Result<bool> {
    if let Some(session) = cx.session() {
        session.put("fixture.authorized-id", id);
    }
    Ok(*id == 7)
}

async fn second_policy(cx: &mut Cx, id: &u32) -> Result<bool> {
    Ok(cx
        .session()
        .and_then(|session| session.get::<u32>("fixture.authorized-id"))
        == Some(*id))
}
