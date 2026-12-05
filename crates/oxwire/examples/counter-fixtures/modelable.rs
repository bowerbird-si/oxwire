use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::modelable")]
#[derive(Serialize, Deserialize)]
pub struct Modelable {
    draft: String,
}

impl Default for Modelable {
    fn default() -> Self {
        Self {
            draft: "start".into(),
        }
    }
}

#[oxwire::actions]
impl Modelable {
    pub fn reset_draft(&mut self) {
        self.draft = "reset".into();
    }
}

#[oxwire::component(view = "counter-fixture::modelable-input")]
#[derive(Serialize, Deserialize, Default)]
pub struct ModelableInput {
    #[modelable]
    value: String,
}
