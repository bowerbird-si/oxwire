use oxwire::prelude::*;

#[oxwire::component(
    name = "fixture::module-panel",
    template_file = "examples/counter-views/modular.blade.html"
)]
#[derive(Serialize, Deserialize, Default)]
struct ModulePanel {
    count: i32,
    show: bool,
}

#[oxwire::actions]
impl ModulePanel {
    pub fn increment(&mut self) {
        self.count += 1;
        self.show = true;
    }
}

#[oxwire::component(
    name = "fixture::late-panel",
    template_file = "examples/counter-views/late-module/view.blade.html"
)]
#[derive(Serialize, Deserialize, Default)]
struct LatePanel {
    label: String,
}
