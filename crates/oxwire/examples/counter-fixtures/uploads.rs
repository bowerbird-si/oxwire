use oxwire::{TemporaryUpload, prelude::*};

#[oxwire::component(view = "counter-fixture::uploads")]
#[derive(Serialize, Deserialize, Default)]
struct Uploads {
    #[upload(image, max_kilobytes(1))]
    photo: Option<TemporaryUpload>,
    #[upload(image, max_kilobytes(1))]
    photos: Vec<TemporaryUpload>,
    uploaded: String,
}

#[oxwire::actions]
impl Uploads {
    #[updated(photo)]
    fn photo_updated(&mut self) {
        self.uploaded = self
            .photo
            .as_ref()
            .map(TemporaryUpload::client_name)
            .unwrap_or_default()
            .into();
    }

    pub fn preview(&mut self) -> Result<String> {
        self.photo
            .as_ref()
            .map(oxwire::temporary_url)
            .transpose()
            .map(Option::unwrap_or_default)
    }
}

pub struct UploadMiddleware;

impl laravel::http::Middleware for UploadMiddleware {
    async fn handle(
        &self,
        request: laravel::http::Request,
        next: laravel::http::Next,
    ) -> Result<laravel::http::Response> {
        let mut response = next.run(request).await;
        response.headers_mut().insert(
            "x-fixture-upload",
            laravel::http::HeaderValue::from_static("custom"),
        );
        Ok(response)
    }
}
