use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::nesting")]
#[derive(Serialize, Deserialize)]
pub struct Nesting {
    count: i32,
    show: bool,
}

impl Default for Nesting {
    fn default() -> Self {
        Self { count: 0, show: true }
    }
}

#[oxwire::actions]
impl Nesting {
    pub fn increment(&mut self) {
        self.count += 1;
    }

    pub fn hide(&mut self) {
        self.show = false;
    }
}

#[oxwire::component(view = "counter-fixture::nesting-child")]
#[derive(Serialize, Deserialize, Default)]
pub struct NestingChild {
    count: i32,
}

#[oxwire::actions]
impl NestingChild {
    pub async fn mount(&mut self, seed: i32) {
        tokio::task::yield_now().await;
        self.count = seed;
    }

    pub fn increment(&mut self) {
        self.count += 1;
    }
}
