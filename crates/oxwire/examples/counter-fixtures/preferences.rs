use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::preferences")]
#[derive(Serialize, Deserialize)]
struct Preferences {
    #[url(as = "q", history, keep, except = "all")]
    filter: String,
    #[url(nullable)]
    optional: Option<String>,
    #[url(as = "g")]
    group: String,
    #[session]
    sort: String,
    #[session(key = "direction.{group}")]
    direction: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            filter: "all".into(),
            optional: None,
            group: "first".into(),
            sort: "name".into(),
            direction: "up".into(),
        }
    }
}

#[oxwire::actions]
impl Preferences {
    pub fn save(&mut self) {}
}
