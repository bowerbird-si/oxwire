use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use oxblade::error::{Error, ErrorKind, Result};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::{Effects, Memo};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Script,
    Asset,
}

pub(super) struct Capture {
    kind: Kind,
    key: String,
    html: String,
}

impl Capture {
    pub(super) fn explicit_key(key: &str) -> String {
        let digest = Sha256::digest(key.as_bytes());
        format!("key-{digest:x}")
    }

    pub(super) fn new(kind: Kind, key: String, html: &str) -> Self {
        Self {
            kind,
            key,
            html: html.to_owned(),
        }
    }
}

pub(super) type Captures = BTreeMap<usize, Capture>;

#[derive(Default)]
pub(super) struct EffectsBuffer {
    next: AtomicUsize,
    assets: Mutex<Captures>,
}

impl EffectsBuffer {
    pub(super) fn marker(&self, nonce: &str) -> (usize, String) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        (id, format!("<!--oxwire-effect:{nonce}:{id}-->"))
    }

    pub(super) fn component(
        &self,
        nonce: &str,
        html: &mut String,
        captures: Captures,
        memo: &mut Memo,
        effects: &mut Effects,
    ) -> Result<()> {
        self.stage(nonce, html, captures, Some((memo, effects)))
    }

    pub(super) fn stage(
        &self,
        nonce: &str,
        html: &mut String,
        mut captures: Captures,
        mut component: Option<(&mut Memo, &mut Effects)>,
    ) -> Result<()> {
        if captures.is_empty() {
            return Ok(());
        }
        let mut scripts = Map::new();
        let mut assets = self
            .assets
            .lock()
            .map_err(|_| error("Oxwire asset buffer is unavailable"))?;
        let mut consumed = HashSet::new();
        *html = rewrite(nonce, html, |id, marker, out| {
            let Some(capture) = captures.remove(&id) else {
                // Leave child anchors in place for response finalization, but
                // ignore a second copy of this render's own marker.
                if !consumed.contains(&id) {
                    out.push_str(marker);
                }
                return;
            };
            consumed.insert(id);
            match capture.kind {
                Kind::Script => {
                    if let Some((memo, _)) = &mut component
                        && !memo.scripts.contains(&capture.key)
                    {
                        memo.scripts.push(capture.key.clone());
                        scripts.insert(capture.key, Value::String(capture.html));
                    }
                }
                Kind::Asset => {
                    if let Some((memo, _)) = &mut component {
                        if memo.assets.contains(&capture.key) {
                            return;
                        }
                        memo.assets.push(capture.key.clone());
                    }
                    assets.insert(id, capture);
                    out.push_str(marker);
                }
            }
        });
        if let Some((_, effects)) = component
            && !scripts.is_empty()
        {
            let accumulated = effects
                .extra
                .entry("scripts")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(accumulated) = accumulated.as_object_mut() {
                accumulated.extend(scripts);
            }
        }
        Ok(())
    }

    pub(super) fn drain(
        &self,
        nonce: &str,
        html: &mut String,
        output: &mut Map<String, Value>,
    ) -> Result<()> {
        if !html.contains("<!--oxwire-effect:") {
            return Ok(());
        }
        let mut assets = self
            .assets
            .lock()
            .map_err(|_| error("Oxwire asset buffer is unavailable"))?;
        *html = rewrite(nonce, html, |id, _, _| {
            if let Some(capture) = assets.remove(&id) {
                output.entry(capture.key).or_insert(Value::String(capture.html));
            }
        });
        Ok(())
    }
}

// Slot HTML crosses a signed snapshot boundary. Move transient anchors to
// the call site so they are not stored in a snapshot or replayed by a stub.
pub(super) fn lift(nonce: &str, html: &mut String, anchors: &mut String) {
    if html.contains("<!--oxwire-effect:") {
        *html = rewrite(nonce, html, |_, marker, _| anchors.push_str(marker));
    }
}

pub(super) fn clean<'a>(nonce: &str, html: &'a str) -> Cow<'a, str> {
    if html.contains("<!--oxwire-effect:") {
        Cow::Owned(rewrite(nonce, html, |_, _, _| {}))
    } else {
        Cow::Borrowed(html)
    }
}

fn rewrite(nonce: &str, html: &str, mut visit: impl FnMut(usize, &str, &mut String)) -> String {
    let prefix = format!("<!--oxwire-effect:{nonce}:");
    let mut out = String::with_capacity(html.len());
    let mut remaining = html;
    while let Some((before, rest)) = remaining.split_once(&prefix) {
        out.push_str(before);
        if let Some((id, after)) = rest.split_once("-->")
            && let Ok(id) = id.parse::<usize>()
        {
            let marker_start = remaining.len() - rest.len() - prefix.len();
            let marker_end = remaining.len() - after.len();
            visit(id, &remaining[marker_start..marker_end], &mut out);
            remaining = after;
        } else {
            out.push_str(&prefix);
            remaining = rest;
        }
    }
    out.push_str(remaining);
    out
}

fn error(message: &'static str) -> Error {
    Error::new(ErrorKind::Render, message, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_assets_follow_markup_order_and_script_keys_survive_renders() -> Result<()> {
        let buffer = EffectsBuffer::default();
        let nonce = "test";
        let (after_id, after) = buffer.marker(nonce);
        let (before_id, before) = buffer.marker(nonce);
        let (script_id, script) = buffer.marker(nonce);
        let (child_id, child) = buffer.marker(nonce);
        let mut memo = Memo::default();
        let mut effects = Effects::default();
        let mut html = format!("<main>{before}<aside>{child}</aside>{script}{after}</main>");
        let mut child_html = child;
        buffer.stage(
            nonce,
            &mut child_html,
            Captures::from([(
                child_id,
                Capture::new(
                    Kind::Asset,
                    Capture::explicit_key("child"),
                    "<style>child</style>",
                ),
            )]),
            None,
        )?;
        buffer.component(
            nonce,
            &mut html,
            Captures::from([
                (
                    after_id,
                    Capture::new(
                        Kind::Asset,
                        Capture::explicit_key("after"),
                        "<style>after</style>",
                    ),
                ),
                (
                    before_id,
                    Capture::new(
                        Kind::Asset,
                        Capture::explicit_key("before"),
                        "<style>before</style>",
                    ),
                ),
                (
                    script_id,
                    Capture::new(
                        Kind::Script,
                        Capture::explicit_key("first"),
                        "<script>first</script>",
                    ),
                ),
            ]),
            &mut memo,
            &mut effects,
        )?;

        let mut assets = Map::new();
        buffer.drain(nonce, &mut html, &mut assets)?;
        assert_eq!(html, "<main><aside></aside></main>");
        assert_eq!(
            assets.values().filter_map(Value::as_str).collect::<Vec<_>>(),
            [
                "<style>before</style>",
                "<style>child</style>",
                "<style>after</style>"
            ],
        );
        assert_eq!(memo.scripts.len(), 1);
        assert!(effects.extra.contains_key("scripts"));

        let (id, mut marker) = buffer.marker(nonce);
        let mut effects = Effects::default();
        buffer.component(
            nonce,
            &mut marker,
            Captures::from([(
                id,
                Capture::new(
                    Kind::Script,
                    Capture::explicit_key("first"),
                    "<script>changed</script>",
                ),
            )]),
            &mut memo,
            &mut effects,
        )?;
        assert!(marker.is_empty());
        assert!(!effects.extra.contains_key("scripts"));
        assert_eq!(memo.scripts.len(), 1);
        Ok(())
    }
}
