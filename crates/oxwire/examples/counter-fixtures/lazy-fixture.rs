use oxwire::prelude::*;

#[oxwire::component(lazy, view = "counter-fixture::lazy-value")]
#[derive(Serialize, Deserialize, Default)]
pub struct LazyValue {
    value: String,
}

#[oxwire::actions]
impl LazyValue {
    pub fn placeholder() -> &'static str {
        "<section>Loading</section>"
    }

    pub async fn mount(&mut self, seed: String) {
        tokio::task::yield_now().await;
        self.value = seed;
    }

    fn get_listeners(&self) -> Vec<(String, &'static str)> {
        vec![(format!("loaded.{}", self.value), "change")]
    }

    pub fn change(&mut self, text: String) {
        self.value = text;
    }
}
