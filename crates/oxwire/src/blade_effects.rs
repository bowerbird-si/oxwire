use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use oxblade::{
    engine::{Environment, Limits, Options},
    error::{Error, ErrorKind, Result},
    loader::MemoryLoader,
    value::{Value as BladeValue, ValueMap},
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::{Effects, Memo};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Script,
    Asset,
    Push,
    Stack,
}

pub(super) struct Capture {
    kind: Kind,
    key: String,
    html: String,
}

impl Capture {
    pub(super) fn new(kind: Kind, key: Option<&str>, html: &str) -> Self {
        // Oxblade 0.3 does not expose a block's source location to its callback.
        // An explicit key keeps an interpolated block stable between renders.
        if matches!(kind, Kind::Push | Kind::Stack) {
            return Self {
                kind,
                key: key.unwrap_or_default().to_owned(),
                html: html.to_owned(),
            };
        }
        let digest = Sha256::digest(key.unwrap_or(html).as_bytes());
        let key = format!("{}-{digest:x}", if key.is_some() { "key" } else { "body" });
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
    document: Mutex<Captures>,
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
            .document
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
                Kind::Push | Kind::Stack => {
                    assets.insert(id, capture);
                    out.push_str(marker);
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
            effects.extra.insert("scripts".into(), Value::Object(scripts));
        }
        Ok(())
    }

    pub(super) fn drain(
        &self,
        nonce: &str,
        html: &mut String,
        output: &mut Map<String, Value>,
    ) -> Result<()> {
        let mut assets = self
            .document
            .lock()
            .map_err(|_| error("Oxwire asset buffer is unavailable"))?;
        *html = rewrite(nonce, html, |id, _, _| {
            if let Some(capture) = assets.remove(&id)
                && matches!(capture.kind, Kind::Asset)
            {
                output.entry(capture.key).or_insert(Value::String(capture.html));
            }
        });
        Ok(())
    }
    pub(super) fn page(
        &self,
        nonce: &str,
        html: &mut String,
        output: &mut Map<String, Value>,
        max_output: usize,
    ) -> Result<()> {
        if !html.contains("<!--oxwire-effect:") {
            return Ok(());
        }
        let mut document = self
            .document
            .lock()
            .map_err(|_| error("Oxwire effect buffer is unavailable"))?;
        let mut pushes = Vec::new();
        let mut yields = Vec::new();
        // Keep only authenticated, registered yields when creating the final
        // template. Repeated yields are valid (for example inside a layout).
        let mut page = rewrite(nonce, html, |id, marker, out| {
            if let Some(capture) = document.get(&id)
                && matches!(capture.kind, Kind::Stack)
            {
                yields.push(capture.key.clone());
                out.push_str(marker);
                return;
            }
            if let Some(capture) = document.remove(&id) {
                match capture.kind {
                    Kind::Asset => {
                        output.entry(capture.key).or_insert(Value::String(capture.html));
                    }
                    Kind::Push => pushes.push((capture.key, capture.html)),
                    Kind::Script | Kind::Stack => {}
                }
            }
        });
        drop(document);
        if !yields.is_empty() {
            let count = yields.len();
            let separator = format!("<!--oxwire-stack:{nonce}-->");
            // Populate the stacks in one final Blade render, after discovering
            // pushes in document order. Only internal constants and bounded
            // indices enter the template. Names and HTML are data.
            let env = Environment::builder(MemoryLoader::new())
                .options(Options {
                    limits: Limits {
                        output: max_output,
                        ..Limits::default()
                    },
                    ..Options::default()
                })
                .directive_fn("oxwireFinalizeStacks", move |_, _, cx| {
                    for (name, html) in &pushes {
                        cx.stacks().push(name, |out| out.raw(html))?;
                    }
                    Ok(())
                })?
                .build();
            let mut source = "@oxwireFinalizeStacks()".to_owned();
            let mut data = ValueMap::new();
            for (index, name) in yields.into_iter().enumerate() {
                let variable = format!("stack_{index}");
                source.push_str(&format!("@stack({variable}){separator}"));
                data.insert(variable, BladeValue::string(name));
            }
            let rendered = env.render_str(&source, data)?;
            let mut parts = rendered.split_terminator(&separator);
            let mut written = 0;
            page = rewrite(nonce, &page, |_, _, out| {
                if let Some(part) = parts.next() {
                    written += 1;
                    out.push_str(part);
                }
            });
            if written != count || parts.next().is_some() {
                return Err(error("Oxwire page stack finalization lost a yield"));
            }
        }
        *html = page;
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
                Capture::new(Kind::Asset, Some("child"), "<style>child</style>"),
            )]),
            None,
        )?;
        buffer.component(
            nonce,
            &mut html,
            Captures::from([
                (
                    after_id,
                    Capture::new(Kind::Asset, Some("after"), "<style>after</style>"),
                ),
                (
                    before_id,
                    Capture::new(Kind::Asset, Some("before"), "<style>before</style>"),
                ),
                (
                    script_id,
                    Capture::new(Kind::Script, Some("first"), "<script>first</script>"),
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
                Capture::new(Kind::Script, Some("first"), "<script>changed</script>"),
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
