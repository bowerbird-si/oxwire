use oxwire::prelude::*;

#[derive(Serialize, Deserialize, Wire, oxwire::Rules)]
struct CheckoutForm {
    email: String,
    #[rules(
        live,
        message(required, "Confirm your email."),
        message(same("email"), "The emails must match.")
    )]
    repeat: String,
}

impl Default for CheckoutForm {
    fn default() -> Self {
        Self {
            email: "shop@example.test".into(),
            repeat: String::new(),
        }
    }
}

#[oxwire::component(view = "counter-fixture::checkout")]
#[derive(Serialize, Deserialize, Default)]
struct Checkout {
    form: CheckoutForm,
    saved: u32,
}

#[oxwire::actions]
impl Checkout {
    pub fn clear(&mut self, #[cx] cx: &mut Cx) {
        cx.reset_validation();
    }

    pub async fn save(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.validate(&self.form).prefix("form").await?;
        self.saved += 1;
        Ok(())
    }
}
