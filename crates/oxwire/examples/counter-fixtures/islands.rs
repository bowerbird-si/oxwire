use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::islands-inline")]
#[derive(Serialize, Deserialize, Default)]
pub struct IslandsInline {
    count: i64,
    polling: bool,
}

#[oxwire::actions]
impl IslandsInline {
    fn with(&self) -> Result<Value> {
        Ok(json!({"pollDisplay": if self.polling { "block" } else { "none" }}))
    }

    pub fn increment(&mut self) {
        self.count += 1;
    }

    pub fn explicit(&mut self, #[cx] cx: &mut Cx) {
        cx.render_island(oxwire::Island::new("eager").with("label", json!("Runtime")));
    }

    pub fn stream_items(&mut self, #[cx] cx: &mut Cx) {
        use oxwire::{Island, IslandMode};
        cx.skip_render();
        cx.stream_island(Island::new("items").mode(IslandMode::Append));
        cx.stream_island(
            Island::new("items")
                .mode(IslandMode::Prepend)
                .content(oxblade::Html::new("<li>Stream</li>")),
        );
    }

    pub fn start_poll(&mut self) {
        self.polling = true;
    }

    pub fn tick(&mut self) {
        self.polling = false;
        self.count += 1;
    }
}

#[oxwire::component(view = "counter-fixture::islands-repeated")]
#[derive(Default, Serialize, Deserialize)]
pub struct IslandsRepeated {
    count: i64,
}

#[oxwire::actions]
impl IslandsRepeated {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}

#[oxwire::component(view = "counter-fixture::islands-nested-parent")]
#[derive(Default, Serialize, Deserialize)]
pub struct IslandsNestedParent {
    count: i64,
}

#[oxwire::actions]
impl IslandsNestedParent {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}

#[oxwire::component(view = "counter-fixture::islands-nested-child")]
#[derive(Serialize, Deserialize)]
pub struct IslandsNestedChild {
    count: i64,
}

impl Default for IslandsNestedChild {
    fn default() -> Self {
        Self { count: 10 }
    }
}

#[oxwire::actions]
impl IslandsNestedChild {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}
