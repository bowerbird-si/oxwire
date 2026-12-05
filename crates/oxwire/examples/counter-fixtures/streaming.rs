use oxwire::{StreamTarget, prelude::*};

#[oxwire::component(view = "counter-fixture::streaming")]
#[derive(Serialize, Deserialize, Default)]
struct Streaming {
    result: String,
}

#[oxwire::actions]
impl Streaming {
    #[renderless]
    pub async fn stream_answer(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        cx.stream("answer").append("Olá 🌱 <text>").await?;
        cx.stream(StreamTarget::Element("#secondary"))
            .replace_html(oxblade::Html::new("<em>two</em>"))
            .await?;
        cx.stream(StreamTarget::Ref("summary")).replace("three").await?;
        self.result = "résultat".into();
        cx.session()
            .ok_or_else(|| laravel::abort(500))?
            .put("stream-fixture", "persisted");
        Ok(())
    }

    pub fn session_check(&mut self, #[cx] cx: &mut Cx) {
        self.result = cx
            .session()
            .and_then(|session| session.get("stream-fixture"))
            .unwrap_or_default();
    }

    pub fn stream_download(&mut self) -> oxwire::Download {
        oxwire::Download::stream("stream.txt", laravel::stream::iter(["one", "two"]))
            .content_type("text/plain")
    }
}
