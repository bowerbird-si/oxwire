use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::action-effects")]
#[isolate]
#[derive(Serialize, Deserialize, Default)]
pub struct ActionEffects {
    count: i32,
}

async fn permitted(_: &mut Cx) -> Result<bool> {
    Ok(true)
}

async fn denied(_: &mut Cx) -> bool {
    false
}

#[derive(Serialize, oxwire::Rules)]
struct Input {
    #[rules(message(required, "Enter a title."))]
    title: String,
}

#[oxwire::actions]
impl ActionEffects {
    #[async_action]
    #[authorize(permitted)]
    #[transition("forward")]
    pub fn bump(&mut self) -> i32 {
        self.count += 1;
        self.count
    }

    #[js]
    pub fn client_bump(&self) -> &'static str {
        "$wire.bump()"
    }

    #[renderless]
    pub fn quiet(&mut self, #[cx] cx: &mut Cx) {
        self.count += 2;
        cx.transition("backward");
    }

    pub fn execute(&mut self, #[cx] cx: &mut Cx) {
        cx.skip_render();
        cx.js("$wire.bump()");
    }

    #[json]
    pub fn read(&mut self) -> i32 {
        self.count
    }

    #[json]
    pub async fn invalid(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.validate(&Input { title: String::new() }).await.map(|_| ())
    }

    #[json]
    pub fn fail(&mut self) -> Result<()> {
        Err(laravel::Error::msg("fixture only"))
    }

    #[json]
    pub fn not_found(&mut self) -> Result<()> {
        Err(laravel::abort(404))
    }

    #[json]
    #[authorize(denied)]
    pub fn restricted(&mut self) {
        self.count = -99;
    }

    #[json]
    pub fn json_argument(&mut self, amount: i32) -> i32 {
        amount
    }

    #[authorize(denied)]
    pub fn denied_action(&mut self) {
        self.count = -99;
    }

    pub fn download(&mut self) -> oxwire::Download {
        oxwire::Download::new("notice.txt", b"hello".to_vec()).content_type("text/plain")
    }

    pub fn leave(&mut self, #[cx] cx: &mut Cx) {
        cx.redirect("/action-effects?landing=1").navigate();
    }
}
