use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::layout-stack")]
#[derive(Serialize, Deserialize, Default)]
pub struct LayoutStack {
    label: String,
    count: i64,
}

#[oxwire::actions]
impl LayoutStack {
    pub fn mount(&mut self, label: String) {
        self.label = label;
    }

    pub fn increment(&mut self) {
        self.count += 1;
    }
}
