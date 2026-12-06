use oxwire::{Hooks, Path, prelude::*};
use serde_json::Value;

#[oxwire::component(view = "counter-fixture::reactivity")]
#[derive(Serialize, Deserialize, Default)]
pub struct Reactivity {
    number: i32,
}

#[oxwire::actions]
impl Reactivity {
    pub fn increment(&mut self) {
        self.number += 1;
    }
}

#[oxwire::component(view = "counter-fixture::reactivity-child")]
#[derive(Serialize, Deserialize)]
pub struct ReactivityChild {
    #[reactive]
    number: i32,
    before: i32,
    after: i32,
    own: i32,
    items: Vec<ReactiveItem>,
    trace: Vec<String>,
}

#[derive(Serialize, Deserialize, Wire)]
struct ReactiveItem {
    name: String,
}

impl Default for ReactivityChild {
    fn default() -> Self {
        Self {
            number: 0,
            before: 0,
            after: 0,
            own: 0,
            items: vec![
                ReactiveItem { name: "first".into() },
                ReactiveItem {
                    name: "second".into(),
                },
            ],
            trace: Vec::new(),
        }
    }
}

impl Hooks for ReactivityChild {
    fn hydrate(&mut self, _: &mut Cx) -> Result<()> {
        self.trace = vec![format!("hydrate:{}", self.number)];
        Ok(())
    }

    fn updating(&mut self, path: &Path<'_>, _: &serde_json::Value, _: &mut Cx) -> Result<()> {
        self.record("updating", path);
        Ok(())
    }

    fn updated(&mut self, path: &Path<'_>, _: &mut Cx) -> Result<()> {
        self.record("updated", path);
        Ok(())
    }
}

impl ReactivityChild {
    fn record(&mut self, phase: &str, path: &Path<'_>) {
        self.trace.push(format!(
            "{phase}:{}:{}:{}:{}",
            path.segments().join("."),
            self.number,
            self.items.first().map_or("", |row| row.name.as_str()),
            self.items.as_slice().get(1).map_or("", |row| row.name.as_str())
        ));
    }
}

#[oxwire::actions]
impl ReactivityChild {
    #[updating(number)]
    fn capture_old(&mut self) {
        self.before = self.number;
    }

    #[updated(number)]
    fn capture_new(&mut self) {
        self.after = self.number;
    }

    #[updating(items)]
    fn before_items(&mut self, #[value] value: &Value, #[key] key: Option<&str>) {
        self.trace
            .push(format!("updating-items:{}:{value}", key.unwrap_or_default()));
    }

    #[updating("items.0.name")]
    fn before_first(&mut self, #[value] value: &Value, #[key] key: Option<&str>) {
        self.trace
            .push(format!("updating-first:{}:{value}", key.unwrap_or_default()));
    }

    #[updated(items)]
    fn after_items(&mut self, #[value] value: &Value, #[key] key: Option<&str>) {
        self.trace
            .push(format!("updated-items:{}:{value}", key.unwrap_or_default()));
    }

    #[updated("items.0.name")]
    fn after_first(&mut self, #[value] value: &Value, #[key] key: Option<&str>) {
        self.trace
            .push(format!("updated-first:{}:{value}", key.unwrap_or_default()));
    }

    pub fn own_call(&mut self) {
        self.own += 1;
    }

    pub fn mutate(&mut self) {
        self.number += 100;
    }
}
