use std::{collections::HashSet, sync::Mutex};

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
        format!("key-{}", hex::encode(digest))
    }

    pub(super) fn new(kind: Kind, key: String, html: &str) -> Self {
        Self {
            kind,
            key,
            html: html.to_owned(),
        }
    }
}

pub(super) type Captures = Vec<Capture>;

#[derive(Default)]
pub(super) struct EffectsBuffer {
    claimed: Mutex<HashSet<String>>,
    assets: Mutex<Map<String, Value>>,
}

impl EffectsBuffer {
    // Capture bodies always run. Native claims an asset at @endassets,
    // before consulting the owning component's previous memo at dehydrate.
    pub(super) fn claim_asset(&self, key: &str) -> Result<bool> {
        Ok(self.claimed.lock().map_err(|_| error())?.insert(key.to_owned()))
    }

    pub(super) fn component(&self, captures: Captures, memo: &mut Memo, effects: &mut Effects) -> Result<()> {
        self.stage(captures, Some((memo, effects)))
    }

    pub(super) fn stage(
        &self,
        captures: Captures,
        mut component: Option<(&mut Memo, &mut Effects)>,
    ) -> Result<()> {
        if captures.is_empty() {
            return Ok(());
        }
        let mut scripts = Map::new();
        let mut assets = self.assets.lock().map_err(|_| error())?;
        for capture in captures {
            match capture.kind {
                Kind::Script => {
                    if let Some((memo, effects)) = &mut component {
                        let sent_now = effects
                            .extra
                            .get("scripts")
                            .and_then(Value::as_object)
                            .is_some_and(|scripts| scripts.contains_key(&capture.key));
                        // The last capture wins across every render of this
                        // component in the request, including separate island
                        // frames. Only keys from a previous request are skipped.
                        if sent_now || !memo.scripts.contains(&capture.key) {
                            scripts.insert(capture.key, Value::String(capture.html));
                        }
                    }
                }
                Kind::Asset => {
                    if let Some((memo, _)) = &mut component {
                        if memo.assets.contains(&capture.key) {
                            continue;
                        }
                        memo.assets.push(capture.key.clone());
                    }
                    assets.insert(capture.key, Value::String(capture.html));
                }
            }
        }
        if let Some((memo, effects)) = component
            && !scripts.is_empty()
        {
            let accumulated = effects
                .extra
                .entry("scripts")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(accumulated) = accumulated.as_object_mut() {
                memo.scripts.extend(
                    scripts
                        .keys()
                        .filter(|key| !accumulated.contains_key(*key))
                        .cloned(),
                );
                accumulated.extend(scripts);
            }
        }
        Ok(())
    }

    pub(super) fn take_assets(&self) -> Result<Map<String, Value>> {
        let mut assets = self.assets.lock().map_err(|_| error())?;
        Ok(std::mem::take(&mut *assets))
    }
}

fn error() -> Error {
    Error::new(ErrorKind::Render, "Oxwire asset buffer is unavailable", None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_island_captures_keep_last_script_in_its_original_position() -> Result<()> {
        let buffer = EffectsBuffer::default();
        let mut memo = Memo::default();
        memo.scripts.push("old".into());
        let mut effects = Effects::default();
        buffer.component(
            vec![
                Capture::new(Kind::Script, "site".into(), "left"),
                Capture::new(Kind::Script, "other".into(), "only"),
            ],
            &mut memo,
            &mut effects,
        )?;
        buffer.component(
            vec![
                Capture::new(Kind::Script, "old".into(), "skip"),
                Capture::new(Kind::Script, "site".into(), "right"),
            ],
            &mut memo,
            &mut effects,
        )?;
        assert_eq!(memo.scripts, ["old", "site", "other"]);
        let scripts = effects.extra["scripts"].as_object().expect("script effects");
        assert_eq!(scripts.keys().collect::<Vec<_>>(), ["site", "other"]);
        assert_eq!(scripts["site"], "right");
        Ok(())
    }

    #[test]
    fn native_capture_and_dehydrate_order() -> Result<()> {
        let buffer = EffectsBuffer::default();
        for key in ["ordinary", "parent", "child"] {
            assert!(buffer.claim_asset(key)?);
            assert!(!buffer.claim_asset(key)?);
        }
        let mut memo = Memo::default();
        let mut effects = Effects::default();
        buffer.component(
            vec![Capture::new(Kind::Asset, "child".into(), "B")],
            &mut Memo::default(),
            &mut Effects::default(),
        )?;
        buffer.component(
            vec![
                Capture::new(Kind::Script, "script".into(), "first"),
                Capture::new(Kind::Asset, "parent".into(), "A"),
                Capture::new(Kind::Script, "script".into(), "last"),
            ],
            &mut memo,
            &mut effects,
        )?;
        buffer.stage(vec![Capture::new(Kind::Asset, "ordinary".into(), "C")], None)?;
        assert_eq!(
            buffer.take_assets()?.keys().collect::<Vec<_>>(),
            ["child", "parent", "ordinary"]
        );
        assert_eq!(memo.scripts, ["script"]);
        assert_eq!(memo.assets, ["parent"]);
        assert_eq!(effects.extra["scripts"]["script"], "last");
        Ok(())
    }
}
