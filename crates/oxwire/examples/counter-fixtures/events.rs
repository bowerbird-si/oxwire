use oxwire::prelude::*;

#[derive(Deserialize)]
struct Notice {
    amount: i32,
}

#[oxwire::component(view = "counter-fixture::events")]
#[derive(Serialize, Deserialize, Default)]
pub struct Events {
    count: i32,
    topic: i32,
    suffixes: Vec<Option<bool>>,
}

#[oxwire::actions]
impl Events {
    pub fn mount(&mut self) {
        self.topic = 7;
        self.suffixes = vec![None];
    }

    fn get_listeners(&self) -> Vec<(String, &'static str)> {
        vec![
            (format!("runtime.{}", self.topic), "ping"),
            ("notice.{topic}.{count}".into(), "ping"),
        ]
    }

    pub fn publish(&mut self, #[cx] cx: &mut Cx) {
        cx.dispatch(format!("notice.{}.{}", self.topic, self.count))
            .with(json!({"amount": 2}))
            .to_self();
    }

    pub fn targeted(&mut self, #[cx] cx: &mut Cx) {
        cx.dispatch("delivery").with(json!([3])).to::<EventReceiver>();
    }

    pub fn reference(&mut self, #[cx] cx: &mut Cx) {
        cx.dispatch("ping").to_ref("sink");
    }

    pub fn element(&mut self, #[cx] cx: &mut Cx) {
        cx.dispatch("ping").to_el("#sink");
    }

    #[on("notice.{topic}.{count}")]
    pub fn receive(&mut self, amount: i32) {
        self.count += amount;
    }

    #[on("echo:public,Notice")]
    #[on("echo-private:private,Notice")]
    #[on("echo-presence:presence,Notice")]
    fn receive_broadcast(&mut self, notice: Notice) {
        self.count += notice.amount;
    }

    #[on("nullable.{suffixes.0}")]
    pub fn receive_nullable(&mut self) {
        self.count += 1;
    }

    pub fn ping(&mut self) {
        self.count += 1;
    }
}

#[oxwire::component(view = "counter-fixture::event-receiver")]
#[derive(Serialize, Deserialize, Default)]
pub struct EventReceiver {
    received: i32,
}

#[oxwire::actions]
impl EventReceiver {
    #[on("delivery")]
    fn receive(&mut self, amount: i32) {
        self.received += amount;
    }

    pub fn save(&mut self, #[cx] cx: &mut Cx) {
        cx.dispatch("saved");
    }
}
