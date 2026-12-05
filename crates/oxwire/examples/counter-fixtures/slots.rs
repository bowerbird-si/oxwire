use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::slots")]
#[derive(Serialize, Deserialize)]
pub struct Slots {
    caption: String,
}

impl Default for Slots {
    fn default() -> Self {
        Self {
            caption: "Original".into(),
        }
    }
}

#[oxwire::actions]
impl Slots {
    pub fn rename(&mut self) {
        self.caption = "Updated".into();
    }
}

#[oxwire::component(view = "counter-fixture::slot-panel")]
#[derive(Serialize, Deserialize, Default)]
pub struct SlotPanel {
    own: i32,
}

#[oxwire::actions]
impl SlotPanel {
    pub fn add_one(&mut self) {
        self.own += 1;
    }
}
