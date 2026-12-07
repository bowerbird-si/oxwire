use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::island-effects")]
#[derive(Serialize, Deserialize, Default)]
pub struct IslandEffects {
    count: i32,
}

#[oxwire::actions]
impl IslandEffects {
    pub fn advance(&mut self, #[cx] cx: &mut Cx) {
        self.count += 1;
        cx.skip_render();
        cx.render_island(oxwire::Island::new("left"));
        cx.render_island(oxwire::Island::new("right"));
    }
}
