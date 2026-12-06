use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::modelable")]
#[derive(Serialize, Deserialize)]
pub struct Modelable {
    draft: Draft,
}

#[derive(Serialize, Deserialize, Wire)]
struct Draft {
    text: String,
}

impl Default for Modelable {
    fn default() -> Self {
        Self {
            draft: Draft { text: "start".into() },
        }
    }
}

#[oxwire::actions]
impl Modelable {
    pub fn reset_draft(&mut self) {
        self.draft.text = "reset".into();
    }
}

#[oxwire::component(view = "counter-fixture::modelable-input")]
#[derive(Serialize, Deserialize, Default)]
pub struct ModelableInput {
    #[modelable]
    value: String,
}
