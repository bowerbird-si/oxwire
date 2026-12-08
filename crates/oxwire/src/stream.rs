use std::{
    fmt::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use axum::body::{Body, to_bytes};
use futures_util::{StreamExt, stream};
use laravel::http::{HeaderValue, Response, Sender, Streamed};
use serde_json::json;
use tokio::sync::{oneshot, watch};

use crate::{Cx, Error, Result, component::protocol};

type Choice = oneshot::Sender<Option<Result<Response>>>;

#[derive(Clone)]
pub(crate) struct Writer {
    sender: Sender,
    choice: Arc<Mutex<Option<Choice>>>,
    remaining: Arc<AtomicUsize>,
    poison: crate::runtime::RequestPoison,
}

impl Writer {
    fn choice(&self) -> Option<Choice> {
        self.choice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    pub(crate) async fn island(&self, id: &str, html: &str) -> Result<()> {
        self.poison.check()?;
        let frame = json!({
            "stream": true,
            "body": {"id": id, "type": "island", "islandFragment": html},
            "endStream": true
        });
        self.chunk(ascii(&frame.to_string()) + "\n").await
    }

    async fn chunk(&self, chunk: String) -> Result<()> {
        self.poison.check()?;
        self.remaining
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |remaining| {
                remaining.checked_sub(chunk.len())
            })
            .map_err(|_| {
                self.poison.trip();
                protocol(Error::Limit)
            })?;
        {
            let mut choice = self
                .choice
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.poison.check()?;
            if let Some(choice) = choice.take() {
                choice
                    .send(None)
                    .map_err(|_| laravel::Error::new(499, laravel::http::ClientGone))?;
            }
        }
        self.poison.check()?;
        self.sender.send(chunk).await
    }
}

tokio::task_local! {
    static UPDATE_BODY: watch::Sender<bool>;
}

struct BodyAlive(watch::Sender<bool>);

impl Drop for BodyAlive {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}

async fn disconnected() {
    if let Ok(mut body) = UPDATE_BODY.try_with(watch::Sender::subscribe) {
        let _ = body.wait_for(|disconnected| *disconnected).await;
    } else {
        std::future::pending::<()>().await;
    }
}

// The producer cannot be polled while an inline stage uses block_on.
// Watch the same signal there so a suspended lifecycle future unwinds.
// Synchronous Blade itself is never raced against a disconnect.
pub(crate) async fn connected_stage<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::select! {
        biased;
        () = disconnected() => Err(laravel::Error::new(499, laravel::http::ClientGone)),
        result = future => result,
    }
}

// Before the first frame, the update can still return an HTTP error. After
// commitment, close cleanly without a final envelope on application errors.
// Resetting the body can discard frames that Hyper hasn't flushed yet, and
// the pinned Livewire reader does not catch errors from reader.read().
pub(crate) async fn run<F>(
    limit: usize,
    produce: impl FnOnce(Writer) -> F + Send + 'static,
) -> Result<Response>
where
    F: Future<Output = Result<Response>> + Send + 'static,
{
    let (choice, chosen) = oneshot::channel();
    let (body, _) = watch::channel(false);
    let body_alive = BodyAlive(body.clone());
    let poison = crate::runtime::RequestPoison::current();
    let streamed = Streamed::channel(move |sender| {
        let writer = Writer {
            sender,
            choice: Arc::new(Mutex::new(Some(choice))),
            remaining: Arc::new(AtomicUsize::new(limit)),
            poison: poison.clone(),
        };
        crate::runtime::REQUEST_POISON.scope(poison, UPDATE_BODY.scope(body, async move {
            let result = produce(writer.clone());
            // The waiting handler or committed body owns the update's lifetime.
            // Dropping this future happens between polls, never inside Blade.
            let response = tokio::select! {
                biased;
                () = disconnected() => return Ok(()),
                response = result => response,
            };
            let response = match response {
                // Ingress has already rendered the normal HTTP error.
                Ok(response) if response.status() == 413 => Ok(response),
                _ => writer.poison.check().and(response),
            };
            if let Some(choice) = writer.choice() {
                let _ = choice.send(Some(response));
                return Ok(());
            }
            // The final body can be supplied by middleware and need not be
            // finite. Its collection belongs to the same client lifetime.
            let final_body = tokio::select! {
                biased;
                () = disconnected() => return Ok(()),
                body = finish(response, limit) => body,
            };
            match final_body {
                Ok(body) if !writer.poison.is_tripped() => writer.sender.send(body).await,
                Ok(_) => Ok(()),
                Err(error) => {
                    tracing::warn!(status = %error.status(), "Oxwire stream ended without a final update");
                    Ok(())
                }
            }
        }))
    })
    .content_type("text/event-stream");

    let mut response = Response::new(streamed);
    response
        .headers_mut()
        .insert("x-livewire-stream", HeaderValue::from_static("1"));
    crate::page::cache_headers(&mut response);
    if let Some(response) = chosen.await.map_err(|_| laravel::abort(500))? {
        return response;
    }
    let (parts, body) = response.into_http().into_parts();
    // Keep the signal in the committed body, including while its next chunk
    // is pending. Dropping it also drops the framework's channel receiver.
    let chunks = stream::unfold(
        (body.into_data_stream(), body_alive),
        |(mut body, alive)| async move { body.next().await.map(|chunk| (chunk, (body, alive))) },
    );
    Ok(Response::from_http(axum::http::Response::from_parts(
        parts,
        Body::from_stream(chunks),
    )))
}

async fn finish(response: Result<Response>, limit: usize) -> Result<String> {
    let response = response?;
    if !response.status().is_success() {
        return Err(laravel::abort(response.status()));
    }
    let (_, body) = response.into_http().into_parts();
    let body = to_bytes(body, limit.saturating_mul(8))
        .await
        .map_err(|_| protocol(Error::Limit))?;
    let body = std::str::from_utf8(&body).map_err(|_| protocol(Error::Dehydrate))?;
    Ok(final_payload(body))
}

// Livewire v4.4.11, js/request/index.js (MIT), does not use a streaming text
// decoder. Using only ASCII makes every network boundary a safe split.
fn ascii(json: &str) -> String {
    let mut output = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_ascii() {
            output.push(c);
        } else {
            for code_unit in c.encode_utf16(&mut [0; 2]) {
                let _ = write!(output, "\\u{code_unit:04x}");
            }
        }
    }
    output
}

// The client applies the stream-frame regex to the final payload too. Escape
// the marker's key without changing the parsed JSON so an action's returned
// data cannot masquerade as an HTML-bearing stream frame.
pub(crate) fn final_payload(body: &str) -> String {
    ascii(body).replace(r#"{"stream":true"#, r#"{"\u0073tream":true"#)
}

/// A destination for Livewire streaming.
/// ```
/// use oxwire::StreamTarget;
/// let target = StreamTarget::Ref("summary");
/// ```
#[non_exhaustive]
pub enum StreamTarget<'a> {
    /// Target a wire:stream or wire:stream.replace directive by name.
    Name(&'a str),
    /// Target a CSS selector within the component's root.
    Element(&'a str),
    /// Target a wire:ref directive by name.
    Ref(&'a str),
}

impl<'a> From<&'a str> for StreamTarget<'a> {
    fn from(name: &'a str) -> Self {
        Self::Name(name)
    }
}

/// A component stream targeting a named directive, element, or ref.
/// ```
/// # async fn action(cx: &oxwire::Cx) -> oxwire::Result<()> {
/// cx.stream("status").append("Ready!").await
/// # }
/// ```
pub struct Stream<'a> {
    id: String,
    writer: Option<Writer>,
    target: StreamTarget<'a>,
}

impl Cx {
    /// Stream to a directive by name, or pass a [`StreamTarget`] for a CSS selector or ref.
    ///
    /// ```
    /// # async fn action(cx: &oxwire::Cx) -> oxwire::Result<()> {
    /// let progress = cx.stream(oxwire::StreamTarget::Ref("progress"));
    /// progress.replace("Ready").await
    /// # }
    /// ```
    pub fn stream<'a>(&self, target: impl Into<StreamTarget<'a>>) -> Stream<'a> {
        Stream {
            id: self.computed_state.id.clone(),
            writer: self.stream_writer.clone(),
            target: target.into(),
        }
    }
}

impl Stream<'_> {
    /// Append HTML-escaped text to the target.
    ///
    /// ```
    /// # async fn action(cx: &oxwire::Cx) -> oxwire::Result<()> {
    /// cx.stream("log").append("Import finished").await
    /// # }
    /// ```
    pub async fn append(self, text: impl AsRef<str>) -> Result<()> {
        crate::runtime::check_request_poison()?;
        self.send(&oxblade::encode::e(text.as_ref()), "default").await
    }

    /// Replace the target's contents with HTML-escaped text.
    ///
    /// ```
    /// # async fn action(cx: &oxwire::Cx) -> oxwire::Result<()> {
    /// cx.stream("progress").replace("100%").await
    /// # }
    /// ```
    pub async fn replace(self, text: impl AsRef<str>) -> Result<()> {
        crate::runtime::check_request_poison()?;
        self.send(&oxblade::encode::e(text.as_ref()), "replace").await
    }

    /// Append markup explicitly trusted by application code.
    ///
    /// ```
    /// # async fn action(cx: &oxwire::Cx) -> oxwire::Result<()> {
    /// cx.stream("log").append_html(oxblade::Html::new("<br>")).await
    /// # }
    /// ```
    pub async fn append_html(self, markup: oxblade::Html) -> Result<()> {
        self.send(markup.as_str(), "default").await
    }

    /// Replace the target's contents with markup explicitly trusted by application code.
    ///
    /// ```
    /// # async fn action(cx: &oxwire::Cx) -> oxwire::Result<()> {
    /// cx.stream("progress").replace_html(oxblade::Html::new("<strong>Done</strong>")).await
    /// # }
    /// ```
    pub async fn replace_html(self, markup: oxblade::Html) -> Result<()> {
        self.send(markup.as_str(), "replace").await
    }

    /// Append a Blade carrier, preserving structural sites in the stream frame.
    ///
    /// ```no_run
    /// # async fn action(cx: &oxwire::Cx) -> oxwire::Result<()> {
    /// let markup = oxwire::render_hook_view_marked(&laravel::view::view("receipt", ()))?;
    /// cx.stream("status").append_marked(markup).await
    /// # }
    /// ```
    pub async fn append_marked(self, markup: oxblade::MarkedHtml) -> Result<()> {
        crate::runtime::check_request_poison()?;
        self.send(&crate::page::finalize_hook_view(markup)?, "default")
            .await
    }

    /// Replace the target with a Blade carrier, preserving structural sites.
    ///
    /// ```no_run
    /// # async fn action(cx: &oxwire::Cx) -> oxwire::Result<()> {
    /// let markup = oxwire::render_hook_view_marked(&laravel::view::view("receipt", ()))?;
    /// cx.stream("status").replace_marked(markup).await
    /// # }
    /// ```
    pub async fn replace_marked(self, markup: oxblade::MarkedHtml) -> Result<()> {
        crate::runtime::check_request_poison()?;
        self.send(&crate::page::finalize_hook_view(markup)?, "replace")
            .await
    }

    async fn send(self, content: &str, mode: &str) -> Result<()> {
        let writer = self
            .writer
            .ok_or_else(|| laravel::abort_with(500, "Oxwire streaming requires an update request"))?;
        writer.poison.check()?;
        writer.chunk(frame(&self.id, &self.target, content, mode)).await
    }
}

// One newline-terminated, ASCII-only stream chunk.
pub(crate) fn frame(id: &str, target: &StreamTarget<'_>, content: &str, mode: &str) -> String {
    let (kind, name, el, refer) = match *target {
        StreamTarget::Name(name) => ("directive", Some(name), None, None),
        StreamTarget::Element(el) => ("element", None, Some(el), None),
        StreamTarget::Ref(refer) => ("ref", None, None, Some(refer)),
    };
    // Livewire v4.4.11, SupportStreaming::stream (MIT).
    let frame = json!({
        "stream": true,
        "body": {"id": id, "type": kind, "content": content,
                 "mode": mode, "name": name, "el": el, "ref": refer},
        "endStream": true
    });
    ascii(&frame.to_string()) + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn poisoned_request_cannot_commit_its_first_frame() -> Result<()> {
        let result = run(1024, |writer| async move {
            crate::runtime::poison_request();
            assert_eq!(
                writer.island("id", "must not send").await.unwrap_err().status(),
                413
            );
            Ok(Response::new("must not send either"))
        })
        .await;
        assert_eq!(result.err().unwrap().status(), 413);
        Ok(())
    }

    #[tokio::test]
    async fn exhausted_committed_stream_keeps_first_frame_and_closes_cleanly() -> Result<()> {
        let response = run(256, |writer| async move {
            writer.island("id", "first").await?;
            assert_eq!(writer.chunk("x".repeat(256)).await.unwrap_err().status(), 413);
            assert_eq!(writer.island("id", "late chunk").await.unwrap_err().status(), 413);
            Ok(Response::new("must not send final envelope"))
        })
        .await?;
        assert_eq!(response.status(), 200);
        let body = to_bytes(response.into_http().into_body(), 1024).await?;
        let frame: serde_json::Value = serde_json::from_slice(&body)?;
        assert_eq!(frame["body"]["islandFragment"], "first");
        Ok(())
    }

    #[test]
    fn ascii_json_preserves_unicode_and_escapes_control_characters() -> crate::Result<()> {
        let value = serde_json::json!({"é": "\"\n𝄞", "literal": "\\u1234"});
        let output = super::ascii(&value.to_string());
        assert!(output.is_ascii());
        assert!(!output.contains('\n'));
        assert!(output.contains("\\ud834\\udd1e"));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&output)?, value);
        Ok(())
    }
    #[test]
    fn returned_data_cannot_be_interpreted_as_a_stream_frame() -> crate::Result<()> {
        let data = serde_json::json!({"returns": [{"stream": true, "body": "<script>", "endStream": true}]});
        let body = super::final_payload(&data.to_string());
        assert!(!body.contains(r#"{"stream":true"#));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&body)?, data);
        Ok(())
    }
}
