use std::pin::Pin;

use axum::body::Bytes;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{Stream, StreamExt as _};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{Component, Cx, Effects, Error, Result, component::protocol};

/// An event being built for the browser. The event is queued when this builder is dropped.
///
/// ```
/// # fn save(cx: &mut oxwire::Cx) {
/// cx.dispatch("saved").with(serde_json::json!({"id": 7})).to_self();
/// # }
/// ```
pub struct Dispatch<'a> {
    pub(crate) effects: &'a mut Effects,
    pub(crate) event: serde_json::Map<String, Value>,
}

impl Dispatch<'_> {
    /// Set positional (array) or named (object) event payload.
    ///
    /// ```
    /// # fn action(cx: &mut oxwire::Cx) {
    /// cx.dispatch("saved").with(serde_json::json!({"id": 42}));
    /// # }
    /// ```
    pub fn with(mut self, params: impl Into<Value>) -> Self {
        self.event.insert("params".into(), params.into());
        self
    }

    /// Target all instances of a registered component.
    ///
    /// ```
    /// # fn action<PostList: oxwire::Component>(cx: &mut oxwire::Cx) {
    /// cx.dispatch("saved").to::<PostList>();
    /// # }
    /// ```
    pub fn to<T: Component>(mut self) {
        self.event.insert("component".into(), json!(T::NAME));
    }

    /// Target only this component's root.
    ///
    /// ```
    /// # fn action(cx: &mut oxwire::Cx) {
    /// cx.dispatch("saved").to_self();
    /// # }
    /// ```
    pub fn to_self(mut self) {
        self.event.insert("self".into(), json!(true));
    }

    /// Target an element marked with a Livewire reference, e.g. `wire:ref="editor"`.
    ///
    /// ```
    /// # fn action(cx: &mut oxwire::Cx) {
    /// cx.dispatch("saved").to_ref("post-list");
    /// # }
    /// ```
    pub fn to_ref(mut self, name: impl Into<String>) {
        self.event.insert("ref".into(), json!(name.into()));
    }

    /// Target an element by CSS selector.
    ///
    /// ```
    /// # fn action(cx: &mut oxwire::Cx) {
    /// cx.dispatch("saved").to_el("#post-list");
    /// # }
    /// ```
    pub fn to_el(mut self, selector: impl Into<String>) {
        self.event.insert("el".into(), json!(selector.into()));
    }
}

impl Drop for Dispatch<'_> {
    fn drop(&mut self) {
        self.effects
            .dispatches
            .push(Value::Object(std::mem::take(&mut self.event)));
    }
}

/// A component redirect. Call [`Redirect::navigate`] to use Livewire navigation on updates.
///
/// ```
/// # fn save(cx: &mut oxwire::Cx) {
/// cx.redirect("/dashboard").navigate();
/// # }
/// ```
pub struct Redirect<'a>(pub(crate) &'a mut Effects);

impl Redirect<'_> {
    /// Follow the redirect through the client's navigation system.
    ///
    /// ```
    /// # fn action(cx: &mut oxwire::Cx) {
    /// cx.redirect("/posts").navigate();
    /// # }
    /// ```
    pub fn navigate(self) {
        self.0.redirect_using_navigate = true;
    }
}

/// File bytes returned from an action. Oxwire checks the configured byte cap before encoding them.
///
/// ```
/// fn report() -> oxwire::Download {
///     oxwire::Download::new("report.txt", b"ready".to_vec()).content_type("text/plain")
/// }
/// ```
pub struct Download {
    name: String,
    content_type: String,
    contents: DownloadContents,
}

enum DownloadContents {
    Bytes(Vec<u8>),
    Stream(Pin<Box<dyn Stream<Item = Result<Bytes>> + Send>>),
}

impl Download {
    /// Create a download with its suggested name and raw bytes.
    ///
    /// ```
    /// let download = oxwire::Download::new("receipt.txt", b"Paid".to_vec());
    /// ```
    pub fn new(name: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            name: name.into(),
            content_type: "application/octet-stream".into(),
            contents: DownloadContents::Bytes(bytes.into()),
        }
    }

    /// Collect bytes from a producer without allocating the whole file up front.
    /// The unchanged client still receives one capped base64 effect, as with Livewire's
    /// streamed downloads. For example, wrap a file reader or a database cursor stream.
    /// ```
    /// let report = oxwire::Download::stream("report.txt", laravel::stream::iter([b"line\n".as_slice()]));
    /// ```
    pub fn stream<S, B>(name: impl Into<String>, chunks: S) -> Self
    where
        S: Stream<Item = B> + Send + 'static,
        B: Into<Bytes>,
    {
        Self::try_stream(name, chunks.map(|chunk| Ok(chunk.into())))
    }

    /// Like the streaming constructor, but stop the download if its producer fails.
    ///
    /// ```
    /// let rows = laravel::stream::iter([Ok(b"id,name\n".as_slice()), Ok(b"1,Orchard\n".as_slice())]);
    /// let download = oxwire::Download::try_stream("rows.csv", rows);
    /// ```
    pub fn try_stream<S, B>(name: impl Into<String>, chunks: S) -> Self
    where
        S: Stream<Item = Result<B>> + Send + 'static,
        B: Into<Bytes>,
    {
        Self {
            name: name.into(),
            content_type: "application/octet-stream".into(),
            contents: DownloadContents::Stream(Box::pin(chunks.map(|chunk| chunk.map(Into::into)))),
        }
    }

    /// Adapt an explicit framework file or streamed response to a Livewire download.
    /// The chosen name is used instead of the response's Content-Disposition header.
    /// A failed response or body read does not produce a partial download effect.
    ///
    /// ```
    /// # fn report() -> oxwire::Result<oxwire::Download> {
    /// let response = laravel::http::Streamed::new(laravel::stream::iter(["one", "two"]));
    /// oxwire::Download::from_response("report.txt", response)
    /// # }
    /// ```
    pub fn from_response(
        name: impl Into<String>,
        response: impl laravel::http::IntoResponse,
    ) -> Result<Self> {
        use laravel::http::header;
        let response = response.into_response();
        if !response.status().is_success() {
            return Err(laravel::abort(response.status()));
        }
        let (parts, body) = response.into_http().into_parts();
        let mut download = Self::try_stream(
            name,
            body.into_data_stream()
                .map(|chunk| chunk.map_err(|error| laravel::Error::new(500, error))),
        );
        if let Some(content_type) = parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
        {
            download = download.content_type(content_type);
        }
        Ok(download)
    }

    /// Set the MIME type, e.g. `text/plain`.
    ///
    /// ```
    /// let csv = oxwire::Download::new("rows.csv", b"id,name\n".to_vec()).content_type("text/csv");
    /// ```
    #[must_use]
    pub fn content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = content_type.into();
        self
    }
}

// Select the concrete download return type without imposing a new bound on
// existing actions returning ordinary values or an opaque `impl Serialize`.
#[doc(hidden)]
pub struct Return<T>(pub T);
impl Return<Download> {
    pub fn prepare(self) -> Result<ActionReturn> {
        Ok(ActionReturn::File(self.0))
    }
}

#[doc(hidden)]
pub trait SerializeReturn {
    fn prepare(self) -> Result<ActionReturn>;
}

impl<T: Serialize> SerializeReturn for Return<T> {
    fn prepare(self) -> Result<ActionReturn> {
        crate::component::action_value(self.0).map(ActionReturn::Json)
    }
}

#[doc(hidden)]
pub enum ActionReturn {
    Json(Value),
    File(Download),
}

impl ActionReturn {
    pub async fn effect(self, cx: &mut Cx) -> Result<Value> {
        let download = match self {
            Self::Json(value) => return Ok(value),
            Self::File(download) => download,
        };
        // Livewire v4.4.11, SupportFileDownloads (MIT).
        let bytes = match download.contents {
            DownloadContents::Bytes(bytes) if bytes.len() <= cx.max_download_bytes => bytes,
            DownloadContents::Bytes(_) => return Err(protocol(Error::Limit)),
            DownloadContents::Stream(mut chunks) => {
                let mut bytes = Vec::new();
                while let Some(chunk) = chunks.next().await {
                    let chunk = chunk?;
                    if chunk.len() > cx.max_download_bytes - bytes.len() {
                        return Err(protocol(Error::Limit));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                bytes
            }
        };
        cx.effects.extra.insert(
            "download".into(),
            json!({
                "name": download.name,
                "contentType": download.content_type,
                "content": STANDARD.encode(bytes),
            }),
        );
        Ok(Value::Null)
    }
}
