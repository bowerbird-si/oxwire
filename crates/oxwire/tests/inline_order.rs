//! An in-process differential comparison with Livewire 4.4.11.
#![cfg(feature = "testing")]

use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};

use laravel::{Application, config::Env};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{Hooks, OxwireServiceProvider, prelude::*};

static TRACE: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static LAST: Mutex<String> = Mutex::new(String::new());

fn note(name: &str, event: &str, html: Option<&str>) {
    TRACE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(html.map_or_else(|| json!([name, event]), |html| json!([name, event, html])));
}

fn trace() -> Vec<Value> {
    LAST.lock().unwrap_or_else(PoisonError::into_inner).clear();
    std::mem::take(&mut *TRACE.lock().unwrap_or_else(PoisonError::into_inner))
}

#[oxwire::component(view = "order::parent")]
#[derive(Serialize, Deserialize, Default)]
struct OrderParent {
    swapped: bool,
    mode: String,
}

#[oxwire::actions]
impl OrderParent {
    fn mount(&mut self) {
        note("parent", "mount", None);
    }

    fn with(&self) -> Result<Value> {
        note("parent", "with", None);
        Ok(Value::Null)
    }

    pub fn swap(&mut self) {
        self.swapped = true;
    }
}

impl Hooks for OrderParent {
    fn boot(&mut self, _: &mut Cx) -> Result<()> {
        note("parent", "boot", None);
        Ok(())
    }
    fn booted(&mut self, _: &mut Cx) -> Result<()> {
        note("parent", "booted", None);
        Ok(())
    }
    fn hydrate(&mut self, _: &mut Cx) -> Result<()> {
        note("parent", "hydrate", None);
        Ok(())
    }
    fn rendering(&mut self, _: &mut Cx) {
        note("parent", "rendering", None);
    }
    fn rendered(&mut self, html: &str, _: &mut Cx) {
        note("parent", "rendered", Some(html));
    }
    fn dehydrate(&mut self, _: &mut Cx) {
        note("parent", "dehydrate", None);
    }
}

#[oxwire::component(view = "order::child")]
#[derive(Serialize, Deserialize, Default)]
struct OrderChild {
    label: String,
    mode: String,
    seen: String,
}

#[oxwire::actions]
impl OrderChild {
    async fn mount(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        note(&self.label, "mount", None);
        tokio::task::yield_now().await;
        self.seen = LAST.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if self.label == "discarded" {
            if self.mode == "fail-mount" {
                return Err(laravel::abort_with(422, "fixture mount failed"));
            }
            if self.mode == "skip" {
                cx.skip_render();
            }
        }
        Ok(())
    }

    fn with(&self) -> Result<Value> {
        note(&self.label, "with", None);
        if self.mode == "fail-with" {
            return Err(laravel::abort_with(422, "fixture with failed"));
        }
        Ok(Value::Null)
    }
}

impl Hooks for OrderChild {
    fn boot(&mut self, _: &mut Cx) -> Result<()> {
        note(&self.label, "boot", None);
        Ok(())
    }
    fn booted(&mut self, _: &mut Cx) -> Result<()> {
        note(&self.label, "booted", None);
        Ok(())
    }
    fn hydrate(&mut self, _: &mut Cx) -> Result<()> {
        note(&self.label, "hydrate", None);
        Ok(())
    }
    fn rendering(&mut self, _: &mut Cx) {
        note(&self.label, "rendering", None);
    }
    fn rendered(&mut self, html: &str, _: &mut Cx) {
        note(&self.label, "rendered", Some(html));
    }
    fn dehydrate(&mut self, _: &mut Cx) {
        note(&self.label, "dehydrate", None);
        *LAST.lock().unwrap_or_else(PoisonError::into_inner) = self.label.clone();
    }
}

#[oxwire::component(template = "<small>gate</small>")]
#[derive(Serialize, Deserialize, Default)]
struct OrderLeaf {}

#[oxwire::actions]
impl OrderLeaf {
    fn mount(&mut self) {
        note("gate", "mount", None);
    }
}

fn capture(html: &str, snapshot: Value) -> Value {
    json!({"trace": trace(), "html": html, "snapshot": snapshot})
}

fn attribute(html: &str, name: &str) -> String {
    let pattern = format!(" {name}=\"");
    html.split_once(&pattern)
        .and_then(|(_, tail)| tail.split_once('"'))
        .unwrap_or_else(|| panic!("missing {name}"))
        .0
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&amp;", "&")
}

async fn rust_cases() -> Result<Value> {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_env("APP_URL", "http://app.test")
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        // The native fixture deliberately uses raw PHP conditionals to
        // isolate lifecycle traces from structural marker compilation.
        .with_config(|config, _| {
            config.set(oxwire::OxwireConfig {
                inject_morph_markers: false,
                ..Default::default()
            });
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(OxwireServiceProvider::default());
        })
        .with_views(|views, _| {
            views.namespace("order", laravel::embed!("tests/order-views"));
        })
        .try_create()?;
    let mut cases = serde_json::Map::new();
    for mode in ["page", "capture", "skip", "fail-mount", "fail-with"] {
        let mut parent = oxwire::test::<OrderParent>(&app)
            .mount(json!({"mode": mode}))
            .await;
        if mode.starts_with("fail-") {
            assert_eq!(parent.response().status(), 422, "{}", parent.response().body());
            cases.insert(mode.into(), json!({"trace": trace()}));
            continue;
        }
        assert_eq!(parent.response().status(), 200, "{}", parent.response().body());
        let signed: Value = serde_json::from_str(&attribute(parent.html(), "wire:snapshot"))?;
        cases.insert(mode.into(), capture(parent.html(), signed));
        if mode == "page" {
            parent.call("swap", ()).await.assert_status(200);
            let result: Value = serde_json::from_str(parent.response().body())?;
            let signed: Value =
                serde_json::from_str(result["components"][0]["snapshot"].as_str().unwrap_or_default())?;
            cases.insert("update".into(), capture(parent.html(), signed));
        }
    }
    Ok(Value::Object(cases))
}

#[derive(Default)]
struct Normalizer {
    ids: BTreeMap<String, usize>,
}

impl Normalizer {
    fn id(&mut self, raw: &Value) -> Value {
        let count = self.ids.len();
        let raw = raw.as_str().unwrap_or_else(|| panic!("not an ID: {raw}"));
        json!(format!("id{}", self.ids.entry(raw.into()).or_insert(count)))
    }

    fn snapshot(&mut self, snapshot: &Value) -> Value {
        let memo = &snapshot["memo"];
        let id = self.id(&memo["id"]);
        let children: BTreeMap<_, _> = memo["children"].as_object().into_iter().flatten().collect();
        let children: Vec<_> = children
            .into_iter()
            .map(|(key, child)| json!([key, child[0], self.id(&child[1])]))
            .collect();
        let parent = &memo["parent"];
        let parent = if parent.is_null() {
            Value::Null
        } else {
            json!([self.id(&parent[0]), parent[1]])
        };
        let data = if snapshot["data"] == json!([]) {
            json!({})
        } else {
            snapshot["data"].clone()
        };
        json!({
            "data": data, "id": id, "name": memo["name"],
            "children": children, "parent": parent,
            "ref": memo["ref"], "scripts": memo["scripts"], "assets": memo["assets"],
        })
    }

    fn html(&mut self, input: &str) -> Value {
        let mut snapshots = Vec::new();
        let mut markup = String::new();
        let mut remaining = input;
        const ATTRS: [&str; 3] = [r#" wire:id=""#, r#" wire:snapshot=""#, r#" wire:effects=""#];
        while let Some((at, prefix)) = ATTRS
            .iter()
            .filter_map(|prefix| remaining.find(prefix).map(|pos| (pos, *prefix)))
            .min_by_key(|(pos, _)| *pos)
        {
            markup.push_str(&remaining[..at]);
            let (value, rest) = remaining[at + prefix.len()..]
                .split_once('"')
                .unwrap_or_else(|| panic!("bad attribute in {input}"));
            if prefix == ATTRS[0] {
                markup.push_str(prefix);
                let id = self.id(&json!(value));
                markup.push_str(id.as_str().unwrap_or_default());
                markup.push('"');
            } else if prefix == ATTRS[1] {
                let snapshot: Value = serde_json::from_str(
                    &value
                        .replace("&quot;", "\"")
                        .replace("&#039;", "'")
                        .replace("&amp;", "&"),
                )
                .unwrap_or_else(|error| panic!("{error}"));
                snapshots.push(self.snapshot(&snapshot));
                markup.push_str(" [snapshot]");
            } else {
                assert_eq!(value, "[]");
                markup.push_str(" [effects]");
            }
            remaining = rest;
        }
        markup.push_str(remaining);
        json!({"markup": markup, "snapshots": snapshots})
    }

    fn case(&mut self, case: &Value) -> Value {
        let trace: Vec<_> = case["trace"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| match entry[2].as_str() {
                Some(html) => json!([entry[0], entry[1], self.html(html)]),
                None => entry.clone(),
            })
            .collect();
        match case["html"].as_str() {
            Some(html) => json!({
                "trace": trace,
                "html": self.html(html),
                "snapshot": self.snapshot(&case["snapshot"]),
            }),
            None => json!({"trace": trace}),
        }
    }
}

fn compare(native: &Value, rust: &Value) {
    let (mut native_ids, mut rust_ids) = (Normalizer::default(), Normalizer::default());
    for name in ["page", "update", "skip", "fail-mount", "fail-with"] {
        assert_eq!(
            rust_ids.case(&rust[name]),
            native_ids.case(&native[name]),
            "case {name}"
        );
    }
}

#[test]
fn explicit_keys_hook_order_reuse_and_rendered_argument_match_native() -> Result<()> {
    oxwire::test::run(async {
        let native: Value = serde_json::from_str(include_str!(
            "../../../conformance/native/inline-order/explicit-keys.json"
        ))?;
        let rust = rust_cases().await?;
        compare(&native, &rust);
        let page = &rust["page"];
        let kept = page["trace"]
            .as_array()
            .and_then(|trace| trace.iter().find(|row| row[0] == "keep" && row[1] == "rendered"))
            .and_then(|row| row[2].as_str())
            .ok_or_else(|| laravel::abort(500))?;
        assert!(!kept.contains("wire:ref"), "{kept}");
        assert!(
            page["html"]
                .as_str()
                .unwrap_or_default()
                .contains(r#"wire:ref="kept""#)
        );
        assert!(
            rust["skip"]["trace"]
                .as_array()
                .is_some_and(|trace| !trace.contains(&json!(["discarded", "with"])))
        );
        assert!(
            rust["fail-with"]["trace"]
                .as_array()
                .is_some_and(|trace| !trace.contains(&json!(["discarded", "rendering"])))
        );
        Ok(())
    })
}
