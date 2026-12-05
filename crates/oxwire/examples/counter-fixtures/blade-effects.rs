use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::blade-effects")]
#[derive(Serialize, Deserialize, Default)]
pub struct BladeEffects {
    count: i32,
}

#[oxwire::actions]
impl BladeEffects {
    pub fn advance(&mut self) {
        self.count += 1;
    }
}
