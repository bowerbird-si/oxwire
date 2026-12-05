use oxwire::prelude::*;

#[oxwire::component(
    template = r#"<section><h2>Counter</h2><button wire:click="increment">Count: {{ count }}</button></section>"#
)]
#[derive(Serialize, Deserialize, Default)]
pub struct Counter {
    count: i32,
}

#[oxwire::actions]
impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}
