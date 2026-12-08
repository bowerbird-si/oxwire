//! Inline island rendering through the Laravel adapter.

#![cfg(feature = "testing")]

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use laravel::{Application, config::Env};
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireServiceProvider, prelude::*};

#[oxwire::component(template = r#"<div>
@let(outer = 'caller')
@island(name: 'eager', with: {label: 'overlay'})
<p>{{ label }}:{{ count }}:{{ this.count }}:{{ outer ?? 'isolated' }}</p>
@island(name: 'nested')<em>{{ count }}</em>@endisland
@endisland
@island(name: 'always', always: true)<b>{{ count }}</b>@endisland
@island(name: 'lazy', lazy: true, defer: true)
plain
@placeholder<b>loading</b>@endplaceholder
<p>loaded</p>
@endisland
@island(name: 'defer', defer: true)<p>deferred body</p>@endisland
@island(name: 'skip', skip: true, lazy: true)
@placeholder<i>skipped</i>@endplaceholder
<p>skipped body</p>
@endisland
@island
<b>unnamed</b>
@endisland
@island(name: 'escape', skip: true, with: {__placeholder: text})
<p>not visible</p>
@endisland
@verbatim
@island()literal@endisland
@endverbatim
</div>"#)]
#[derive(Serialize, Deserialize, Default)]
struct IslandPanel {
    count: u32,
    text: String,
}

fn app() -> oxwire::Result<Application> {
    Application::configure()
        .replace_env(Env::default())
        .with_env("APP_DEBUG", "true")
        .with_env("APP_URL", "http://app.test")
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_views(|views, _| {
            views.namespace("region-test", laravel::embed!("tests/island-views"));
            views.share("auth_user", json!({"id": 7}));
            views.share("abilities", json!({"edit": {"": true}}));
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().extend(|builder| {
                    builder
                        .region_view("region-test::repeat")
                        .region_view("region-test::trusted")
                })
            }));
            providers.add(OxwireServiceProvider::default());
        })
        .try_create()
        .map_err(|error| laravel::Error::new(500, error))
}

#[test]
fn mount_renders_inline_and_root_updates_skip_existing_islands() -> oxwire::Result<()> {
    oxwire::test::run(async {
        let app = app()?;
        let mut panel = oxwire::test::<IslandPanel>(&app)
            .mount(json!({"count": 1, "text": "<script>unsafe</script>"}))
            .await;
        assert_eq!(
            panel.response().status().as_u16(),
            200,
            "{}",
            panel
                .response()
                .body()
                .split("<title>")
                .nth(1)
                .and_then(|title| title.split("</title>").next())
                .unwrap_or("no error title")
        );
        let html = panel.html();
        let markers = html.matches("<!--[if FRAGMENT:type=island|").count();
        assert_eq!(markers, 8, "{html}");
        for expected in [
            "<p>overlay:1:1:isolated</p>",
            "<em>1</em>",
            "<b>1</b>",
            "<b wire:intersect.once=\"__lazyLoadIsland\">loading</b>",
            "<span wire:init=\"__lazyLoadIsland\"></span>",
            "<i>skipped</i>",
            "&lt;script&gt;unsafe&lt;/script&gt;",
            "@island()literal@endisland",
        ] {
            assert!(html.contains(expected), "missing {expected:?} in {html}");
        }
        for absent in [
            "<p>loaded</p>",
            "deferred body",
            "skipped body",
            "<script>unsafe</script>",
        ] {
            assert!(!html.contains(absent), "{html}");
        }
        panel.set("count", 2).await.assert_status(200);
        let html = panel.html();
        assert!(html.contains("<b>2</b>"), "{html}");
        assert!(
            html.contains("|mode=skip]><![endif]--><!--[if ENDFRAGMENT"),
            "{html}"
        );
        assert!(!html.contains("overlay:"), "{html}");
        assert!(!html.contains("__lazyLoadIsland"), "{html}");
        panel.call("__lazyLoadIsland", ()).await.assert_status(419);
        Ok(())
    })
}

#[oxwire::component(template = "<article>default</article>")]
#[derive(Serialize, Deserialize)]
struct TrustedIsland {
    label: String,
}

impl Default for TrustedIsland {
    fn default() -> Self {
        Self {
            label: "mount".into(),
        }
    }
}

#[oxwire::actions]
impl TrustedIsland {
    fn with(&self, #[cx] cx: &mut Cx) -> oxwire::Result<oxwire::ComponentViewData> {
        use laravel::view::Html;

        // Only fixed strings are passed to Html::raw.
        let markup = if self.label == "updated" {
            "<b>refreshed</b>"
        } else {
            "<b>{{ not_a_template }}</b>"
        };
        cx.select_view(
            oxwire::RenderView::named("region-test::trusted")
                .with_html("caption", Html::raw(markup))
                .with_html("label", Html::raw("<b>field loses</b>"))
                .with_html("heading", Html::raw("<b>hook loses</b>")),
        );
        Ok(oxwire::ComponentViewData::default().with("heading", "<i>ordinary</i>"))
    }

    pub fn refresh(&mut self) {
        self.label = "updated".into();
    }
}

#[test]
fn mount_island_uses_trusted_selected_view_data_with_normal_precedence() -> oxwire::Result<()> {
    oxwire::test::run(async {
        let app = app()?;
        let mut panel = oxwire::test::<TrustedIsland>(&app).mount(()).await;
        panel.assert_status(200);
        let html = panel.html();
        assert!(
            html.contains("<section><b>{{ not_a_template }}</b> mount &lt;i&gt;ordinary&lt;/i&gt;</section>"),
            "{html}"
        );
        assert_eq!(panel.get("caption"), None);
        Ok(())
    })
}

#[test]
fn targeted_island_update_recomputes_trusted_selected_view_data() -> oxwire::Result<()> {
    oxwire::test::run(async {
        let app = app()?;
        let mut panel = oxwire::test::<TrustedIsland>(&app).mount(()).await;
        panel.assert_status(200);
        panel
            .set("caption", "<b>client input</b>")
            .await
            .assert_status(500);
        panel
            .commit_batch(json!({}), [target("refresh", "trusted")])
            .await
            .assert_status(200);
        let response = response_component(panel.response().body());
        let snapshot = response["snapshot"].as_str().expect("signed snapshot");
        assert!(!snapshot.contains("refreshed"));
        assert!(!snapshot.contains("caption"));
        assert!(response["effects"]["html"].is_null());
        let fragment = response["effects"]["islandFragments"][0]
            .as_str()
            .expect("island fragment");
        assert!(
            fragment.contains("<section><b>refreshed</b> updated &lt;i&gt;ordinary&lt;/i&gt;</section>"),
            "{fragment}"
        );
        Ok(())
    })
}

#[test]
fn explicit_laravel_region_render_rejects_an_unbound_selection() -> oxwire::Result<()> {
    use oxblade::{
        engine::RequestContext,
        region::{RegionSelection, RegionState, Registration},
    };
    use oxblade_laravel::{render_region_with_request, render_view_with_request};
    use std::sync::{Arc, Mutex};

    oxwire::test::run(async {
        let captured = Arc::new(Mutex::new(None::<(RegionSelection, RegionSelection)>));
        let new_app = || {
            Application::configure()
                .replace_env(Env::default())
                .with_views(move |views, _| {
                    views.namespace("region-test", laravel::embed!("tests/island-views"));
                })
                .with_providers({
                    let captured = captured.clone();
                    move |providers| {
                        providers.add(BladeServiceProvider::new(move |_| {
                            let captured = captured.clone();
                            BladeEngine::new()
                                .extend(|builder| builder.region_view("region-test::entry"))
                                .region_fn(
                                    "piece",
                                    "endpiece",
                                    Registration::new("test.island", "1"),
                                    move |region| {
                                        // Only this test asks for the compatibility selection.
                                        if region.mode() == oxblade::region::RegionMode::Inline
                                            && let Some(bound) = region.bound_selection()
                                            && let Some(unbound) = region.selection()
                                        {
                                            *captured
                                                .lock()
                                                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                                Some((bound.clone(), unbound.clone()));
                                        }
                                        let body = region.render_body_plain(Default::default())?;
                                        region.out().write_body(body)
                                    },
                                )
                        }));
                    }
                })
                .try_create()
        };
        let app = new_app().map_err(|error| laravel::Error::new(500, error))?;
        fn assert_stale(result: oxwire::Result<oxblade_laravel::RenderedView>) -> oxwire::Result<()> {
            let error = result
                .err()
                .ok_or_else(|| laravel::abort_with(500, "expected a stale selection"))?;
            assert!(error.chain().any(|cause| {
                cause
                    .downcast_ref::<oxblade::error::Error>()
                    .is_some_and(|error| {
                        error.kind == oxblade::error::ErrorKind::Load
                            && error.message == "missing or stale region selection"
                    })
            }));
            Ok(())
        }

        let bound = app
            .scope(async || -> oxwire::Result<RegionSelection> {
                let request = RequestContext::default();
                let _ = render_view_with_request(&laravel::view::view("region-test::entry", ()), &request)?;
                let (bound, unbound) = captured
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                    .ok_or_else(|| {
                        laravel::abort_with(500, "registered direct render did not mint both selections")
                    })?;
                let state = RegionState::default();
                assert!(render_region_with_request(&bound, &state, &request).is_ok());
                assert_stale(render_region_with_request(&unbound, &state, &request))?;
                Ok(bound)
            })
            .await?;

        // Register byte-identical Blade source and the same extensions in a new
        // application. Its origin is distinct even while the old app is alive.
        let rebuilt = new_app().map_err(|error| laravel::Error::new(500, error))?;
        rebuilt
            .scope(async || -> oxwire::Result<()> {
                let request = RequestContext::default();
                let _ = render_view_with_request(&laravel::view::view("region-test::entry", ()), &request)?;
                assert_stale(render_region_with_request(
                    &bound,
                    &RegionState::default(),
                    &request,
                ))?;
                Ok(())
            })
            .await
    })
}

#[oxwire::component(template = r#"<div>
@island(name: 'first', lazy: true)
@include('region-test::repeat')
@endisland
@island(name: 'second', lazy: true)
@include('region-test::repeat')
@endisland
</div>"#)]
#[derive(Serialize, Deserialize, Default)]
struct RepeatedIsland {}

fn target(method: &str, name: &str) -> serde_json::Value {
    json!({"method": method, "params": [], "metadata": {"island": {"name": name, "mode": "morph"}}})
}

fn response_component(body: &str) -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(body)
        .unwrap_or_else(|error| panic!("invalid update JSON: {error}"))["components"][0]
        .clone()
}

fn memo(response: &serde_json::Value) -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(
        response["snapshot"]
            .as_str()
            .unwrap_or_else(|| panic!("missing signed snapshot")),
    )
    .unwrap_or_else(|error| panic!("invalid snapshot JSON: {error}"))["memo"]
        .clone()
}

#[test]
fn same_site_load_grants_mount_only_the_pending_occurrence() -> oxwire::Result<()> {
    oxwire::test::run(async {
        let app = app()?;
        let mut panel = oxwire::test::<RepeatedIsland>(&app).mount(()).await;
        panel.assert_status(200);
        let mut last = serde_json::Value::Null;
        for name in ["first", "shared", "descendant", "second", "shared"] {
            panel
                .commit_batch((), [target("__lazyLoadIsland", name)])
                .await
                .assert_status(200);
            last = response_component(panel.response().body());
        }
        let state = memo(&last);
        let entries = state["islands"]
            .as_array()
            .unwrap_or_else(|| panic!("missing mounted island inventory"));
        assert_eq!(entries.len(), 6, "{state}");
        assert_eq!(entries[2]["name"], entries[4]["name"]);
        assert_ne!(entries[2]["token"], entries[4]["token"]);
        assert_ne!(
            state["oxwireIslandBindingIds"][2],
            state["oxwireIslandBindingIds"][4]
        );
        assert_eq!(entries[3]["name"], entries[5]["name"]);
        assert_ne!(entries[3]["token"], entries[5]["token"]);
        assert_eq!(
            state["oxwireIslandLoads"]
                .as_array()
                .unwrap_or_else(|| panic!("missing pending grants"))
                .len(),
            1
        );
        let fragments = last["effects"]["islandFragments"]
            .as_array()
            .unwrap_or_else(|| panic!("missing selected fragments"));
        assert_eq!(fragments.len(), 2);
        assert!(
            !fragments[0]
                .as_str()
                .unwrap_or_else(|| panic!("missing fragment"))
                .contains("__lazyLoadIsland")
        );
        assert!(
            fragments[1]
                .as_str()
                .unwrap_or_else(|| panic!("missing fragment"))
                .contains("__lazyLoadIsland")
        );
        panel
            .commit_batch((), [target("__lazyLoadIsland", "shared")])
            .await
            .assert_status(419);
        panel
            .commit_batch((), [target("__lazyLoadIsland", "descendant")])
            .await
            .assert_status(200);
        assert!(memo(&response_component(panel.response().body()))["oxwireIslandLoads"].is_null());
        Ok(())
    })
}

#[oxwire::component(template = "<div>@include('region-test::unregistered')</div>")]
#[derive(Serialize, Deserialize, Default)]
struct UnregisteredIsland {}

#[test]
fn unregistered_defining_view_cannot_advertise_an_island() -> oxwire::Result<()> {
    oxwire::test::run(async {
        let app = app()?;
        let mut panel = oxwire::test::<UnregisteredIsland>(&app).mount(()).await;
        panel.assert_status(500);
        assert!(
            panel
                .response()
                .body()
                .contains("mounting @island requires a registered defining Blade view")
        );
        assert!(!panel.response().body().contains("wire:intersect.once"));
        Ok(())
    })
}

#[oxwire::component(template = "<aside>{{ label }}{{ slot }}</aside>")]
#[derive(Serialize, Deserialize, Default)]
struct IslandChild {
    #[reactive]
    label: String,
}

#[oxwire::component(template = r#"<div>
<x-oxwire-island-child label="outside"><b>Outside slot</b></x-oxwire-island-child>
<x-oxwire-island-child key="same" label="outside-key"><b>Outside keyed slot</b></x-oxwire-island-child>
@island(name: 'siblings', with: {__runtimeWith: 'visible scalar'})
 <form>@csrf
<span>{{ __runtimeWith }}</span>
@session('island_note')<small>{{ value }}</small>@endsession
@auth<strong>Authenticated</strong>@endauth
@guest<strong>Guest</strong>@endguest
@can('edit')<strong>May edit</strong>@endcan
<x-oxwire-island-child :label="text"><b>{{ text }} slot</b></x-oxwire-island-child>
<x-oxwire-island-child key="same" :label="text"><b>{{ text }} keyed slot</b></x-oxwire-island-child>
</form>
@endisland
</div>"#)]
#[derive(Serialize, Deserialize, Default)]
struct IslandSiblings {
    text: String,
}

#[oxwire::actions]
impl IslandSiblings {
    fn mount(&mut self, #[cx] cx: &mut oxwire::Cx) -> oxwire::Result<()> {
        cx.session()
            .ok_or_else(|| laravel::abort(500))?
            .put("island_note", "session fact");
        Ok(())
    }

    pub fn rename(&mut self) {
        self.text = "updated".into();
        laravel::view::share("auth_user", serde_json::Value::Null);
        laravel::view::share("abilities", json!({"edit": {"": false}}));
    }
}

fn child_attributes(markup: &str) -> Vec<(String, String)> {
    use scraper::{ElementRef, Html};
    Html::parse_fragment(markup)
        .tree
        .nodes()
        .filter_map(ElementRef::wrap)
        .filter(|child| child.attr("wire:name") == Some("island-child"))
        .map(|child| {
            (
                child
                    .attr("wire:id")
                    .unwrap_or_else(|| panic!("missing child ID"))
                    .to_owned(),
                child
                    .attr("wire:key")
                    .unwrap_or_else(|| panic!("missing child key"))
                    .to_owned(),
            )
        })
        .collect()
}

fn csrf_field(markup: &str) -> String {
    use scraper::{ElementRef, Html};
    Html::parse_fragment(markup)
        .tree
        .nodes()
        .filter_map(ElementRef::wrap)
        .find(|el| el.attr("name") == Some("_token"))
        .and_then(|el| el.attr("value"))
        .unwrap_or_else(|| panic!("missing CSRF input"))
        .to_owned()
}

#[test]
fn selected_render_preserves_child_identity_request_facts_and_region_bytes() -> oxwire::Result<()> {
    oxwire::test::run(async {
        let app = app()?;
        let mut panel = oxwire::test::<IslandSiblings>(&app)
            .mount(json!({"text": "first"}))
            .await;
        panel.assert_status(200);
        let children = child_attributes(panel.html());
        assert_eq!(children.len(), 4);
        for (outer, inner) in children[..2].iter().zip(&children[2..]) {
            assert_ne!(outer.0, inner.0);
            assert_ne!(outer.1, inner.1);
        }
        let token = csrf_field(panel.html());
        assert!(!token.is_empty());
        for expected in [
            "]><![endif]--> <form>",
            "<span>visible scalar</span>",
            "<small>session fact</small>",
        ] {
            assert!(panel.html().contains(expected), "missing {expected}");
        }
        assert!(panel.html().contains("<strong>Authenticated</strong>"));
        assert!(panel.html().contains("<strong>May edit</strong>"));
        // A root render skips the island but must keep its live children.
        panel.refresh().await.assert_status(200);
        panel
            .commit_batch((), [target("rename", "siblings")])
            .await
            .assert_status(200);
        let response = response_component(panel.response().body());
        let fragment = response["effects"]["islandFragments"][0]
            .as_str()
            .unwrap_or_else(|| panic!("missing rendered island"));
        assert_eq!(csrf_field(fragment), token);
        for expected in [
            "]><![endif]--> <form>",
            "<span>visible scalar</span>",
            "<small>session fact</small>",
        ] {
            assert!(fragment.contains(expected), "missing {expected}: {fragment}");
        }
        assert!(fragment.contains("<strong>Guest</strong>"));
        assert!(!fragment.contains("<strong>Authenticated</strong>"));
        assert!(!fragment.contains("<strong>May edit</strong>"));
        assert_eq!(child_attributes(fragment), children[2..]);
        let slots = response["effects"]["slotFragments"]
            .as_array()
            .unwrap_or_else(|| panic!("missing slot updates"));
        assert_eq!(slots.len(), 2);
        for (slot, (id, _)) in slots.iter().zip(&children[2..]) {
            let slot = slot.as_str().unwrap_or_else(|| panic!("missing slot markup"));
            assert!(slot.contains(id) && slot.contains("updated"), "{slot}");
            assert!(children[..2].iter().all(|(sibling, _)| !slot.contains(sibling)));
        }
        Ok(())
    })
}

#[oxwire::component(template = r#"<div>
@island(name: 'parent', lazy: true)
<section>
@island(name: child_name, lazy: true, always: true)<b>Loaded child</b>@endisland
@placeholder<p>Loading parent</p></section>@endplaceholder
<p>Loaded parent</p></section>
@endisland
</div>"#)]
#[derive(Serialize, Deserialize)]
struct LazyPrefix {
    child_name: String,
}

impl Default for LazyPrefix {
    fn default() -> Self {
        Self {
            child_name: "prefix".into(),
        }
    }
}

#[test]
fn parent_resume_preserves_pending_and_consumed_prefix_occurrences() -> oxwire::Result<()> {
    oxwire::test::run(async {
        let app = app()?;
        for consume_first in [false, true] {
            let mut panel = oxwire::test::<LazyPrefix>(&app).mount(()).await;
            panel.assert_status(200);
            // Capture a signed memo while both grants are pending.
            panel.refresh().await.assert_status(200);
            let before = memo(&response_component(panel.response().body()));
            assert_eq!(before["oxwireIslandLoads"].as_array().map(Vec::len), Some(2));
            if consume_first {
                panel
                    .commit_batch((), [target("__lazyLoadIsland", "prefix")])
                    .await
                    .assert_status(200);
            }

            // Even changing the evaluated name does not make the same
            // declaration visit a new occurrence or mint a fresh grant.
            panel
                .commit_batch(
                    json!({"child_name": "alternate"}),
                    [target("__lazyLoadIsland", "parent")],
                )
                .await
                .assert_status(200);
            let response = response_component(panel.response().body());
            let saved = memo(&response);
            assert_eq!(saved["islands"], before["islands"]);
            assert_eq!(saved["oxwireIslandBindingIds"], before["oxwireIslandBindingIds"]);
            if consume_first {
                assert!(saved["oxwireIslandLoads"].is_null());
            } else {
                assert_eq!(
                    saved["oxwireIslandLoads"],
                    json!([before["oxwireIslandLoads"][1]])
                );
            }
            let fragment = response["effects"]["islandFragments"][0]
                .as_str()
                .unwrap_or_default();
            assert!(fragment.contains("|name=prefix|"));
            assert!(fragment.contains("|mode=skip"));
            assert!(!fragment.contains("__lazyLoadIsland"));
            if !consume_first {
                panel
                    .commit_batch((), [target("__lazyLoadIsland", "prefix")])
                    .await
                    .assert_status(200);
            }
            for name in ["prefix", "alternate"] {
                panel
                    .commit_batch((), [target("__lazyLoadIsland", name)])
                    .await
                    .assert_status(419);
            }
        }
        Ok(())
    })
}

#[oxwire::component(template = r#"<div>
@if(show)
@island(name: 'conditional')
<x-oxwire-island-child key="conditional" label="conditional"><b>Slot</b></x-oxwire-island-child>
@endisland
@endif
@island(name: 'always', always: true)
@if(show)
<x-oxwire-island-child key="always" label="always"><b>Slot</b></x-oxwire-island-child>
@endif
@endisland
@island(name: 'skip-parent')
@island(name: 'nested')
<x-oxwire-island-child key="nested" label="nested"><b>Slot</b></x-oxwire-island-child>
@endisland
@endisland
</div>"#)]
#[derive(Serialize, Deserialize)]
struct RetireIslandChildren {
    show: bool,
}

impl Default for RetireIslandChildren {
    fn default() -> Self {
        Self { show: true }
    }
}

#[test]
fn a_root_render_retires_omitted_children_but_keeps_skipped_subtrees() -> oxwire::Result<()> {
    oxwire::test::run(async {
        let app = app()?;
        let mut panel = oxwire::test::<RetireIslandChildren>(&app).mount(()).await;
        panel.assert_status(200);
        let children = child_attributes(panel.html());
        assert_eq!(children.len(), 3);
        panel.set("show", false).await.assert_status(200);
        let state = memo(&response_component(panel.response().body()));
        for (id, key) in &children[..2] {
            assert!(state["children"].get(key).is_none());
            assert!(state["kids"].get(key).is_none(), "{id} survived removal");
        }
        let (nested_id, nested_key) = &children[2];
        assert_eq!(state["children"][nested_key][1], *nested_id);
        assert_eq!(state["kids"][nested_key]["id"], *nested_id);

        panel.set("show", true).await.assert_status(200);
        let rendered = child_attributes(panel.html());
        assert_eq!(rendered.len(), 1);
        assert_eq!(rendered[0].1, children[1].1);
        assert_ne!(rendered[0].0, children[1].0);
        Ok(())
    })
}

#[oxwire::component(guard = edit_guard, template = r#"<div>
@island(name: 'parent', lazy: true)
<section>
@include('mutable-island::entry')
@placeholder<p>Loading parent</p></section>@endplaceholder
<p>Loaded parent</p></section>
@endisland
</div>"#)]
#[derive(Serialize, Deserialize, Default)]
struct MutableIsland {
    #[wire(leaf)]
    probe: DecodeProbe,
}

#[derive(Default, Serialize)]
struct DecodeProbe(u32);

impl<'de> Deserialize<'de> for DecodeProbe {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> std::result::Result<Self, D::Error> {
        EDIT_DECODES.fetch_add(1, Relaxed);
        u32::deserialize(decoder).map(Self)
    }
}

static EDIT_DECODES: AtomicUsize = AtomicUsize::new(0);
static EDIT_GUARDS: AtomicUsize = AtomicUsize::new(0);
static EDIT_HYDRATES: AtomicUsize = AtomicUsize::new(0);
static EDIT_REQUESTS: AtomicUsize = AtomicUsize::new(0);
static EDIT_WRITES: AtomicUsize = AtomicUsize::new(0);

async fn edit_guard(_: &mut oxwire::GuardCx) -> oxwire::Result<()> {
    EDIT_GUARDS.fetch_add(1, Relaxed);
    Ok(())
}

impl oxwire::Hooks for MutableIsland {
    fn hydrate(&mut self, _: &mut Cx) -> oxwire::Result<()> {
        EDIT_HYDRATES.fetch_add(1, Relaxed);
        Ok(())
    }

    fn updated(&mut self, _: &oxwire::Path<'_>, _: &mut Cx) -> oxwire::Result<()> {
        if self.probe.0 == 2 {
            return Err(laravel::abort(422));
        }
        Ok(())
    }
}

#[oxwire::actions]
impl MutableIsland {
    pub fn reject(&mut self) -> oxwire::Result<()> {
        Err(laravel::abort(422))
    }

    pub fn write(&mut self) {
        EDIT_WRITES.fetch_add(1, Relaxed);
    }
}

fn edit_trace() -> [usize; 5] {
    [
        &EDIT_DECODES,
        &EDIT_GUARDS,
        &EDIT_HYDRATES,
        &EDIT_REQUESTS,
        &EDIT_WRITES,
    ]
    .map(|count| count.load(Relaxed))
}

#[test]
fn edited_defining_partial_expires_direct_and_parent_loads_before_callbacks() -> oxwire::Result<()> {
    use std::fs;
    oxwire::test::run(async {
        let path = std::env::temp_dir().join(format!("oxwire-island-revision-{}", std::process::id()));
        fs::create_dir(&path)?;
        struct Remove(std::path::PathBuf);
        impl Drop for Remove {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Remove(path.clone());
        let file = path.join("entry.blade.html");
        let original = "@island(name: 'editable', lazy: true)<b>Original</b>@endisland";
        let edited = "@island(name: 'editable', lazy: true)<b>Edited</b>@endisland";
        fs::write(&file, original)?;
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_DEBUG", "false")
            .with_env("APP_URL", "http://app.test")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_views(move |views, _| {
                views.namespace("mutable-island", path);
            })
            .with_providers(|providers| {
                providers.add(BladeServiceProvider::new(|_| {
                    BladeEngine::new().extend(|builder| builder.region_view("mutable-island::entry"))
                }));
                providers.add(OxwireServiceProvider::default().on_request(|_, _| {
                    EDIT_REQUESTS.fetch_add(1, Relaxed);
                    Ok(())
                }));
            })
            .try_create()
            .map_err(|error| laravel::Error::new(500, error))?;

        for consume_first in [false, true] {
            let mut panel = oxwire::test::<MutableIsland>(&app).mount(()).await;
            panel.assert_status(200);
            let write = json!({"method": "write", "params": []});
            let targeted = target("write", "editable");
            let before = edit_trace();
            panel
                .commit_batch(json!({"probe": 1}), [targeted.clone()])
                .await
                .assert_status(200);
            assert!(
                edit_trace()
                    .into_iter()
                    .zip(before)
                    .all(|(after, before)| after > before)
            );
            if consume_first {
                panel
                    .commit_batch((), [target("__lazyLoadIsland", "editable")])
                    .await
                    .assert_status(200);
            }
            let saved = memo(&response_component(panel.response().body()));
            let before = edit_trace();
            let mut invalid_load = target("__lazyLoadIsland", "parent");
            invalid_load["params"] = json!(["unexpected"]);
            panel.commit_batch((), [invalid_load]).await.assert_status(419);
            assert_eq!(edit_trace(), before);
            fs::write(&file, edited)?;

            // Expiry after an earlier call or a property decoder would be too late.
            for call in [targeted, target("__lazyLoadIsland", "parent")] {
                panel
                    .commit_batch(json!({"probe": 2}), [write.clone(), call])
                    .await
                    .assert_status(419);
                assert_eq!(edit_trace(), before);
            }
            if !consume_first {
                let mut renderless = target("__lazyLoadIsland", "editable");
                renderless["metadata"]["renderless"] = json!(true);
                for call in [target("__lazyLoadIsland", "editable"), renderless] {
                    panel.commit_batch((), [call]).await.assert_status(419);
                    assert_eq!(edit_trace(), before);
                }
            }

            // Rejecting the edit didn't mint a replacement or spend the old
            // parent grant. On the original source the prefix is reused.
            fs::write(&file, original)?;
            // A valid request reserves the grant before hooks, but rejecting a
            // write before call dispatch must release it for another attempt.
            panel
                .commit_batch(json!({"probe": 2}), [target("__lazyLoadIsland", "parent")])
                .await
                .assert_status(422);
            panel
                .commit_batch((), [target("__lazyLoadIsland", "parent")])
                .await
                .assert_status(200);
            let after = memo(&response_component(panel.response().body()));
            assert_eq!(saved["islands"], after["islands"]);
            assert_eq!(saved["oxwireIslandBindingIds"], after["oxwireIslandBindingIds"]);
            if consume_first {
                assert!(after["oxwireIslandLoads"].is_null());
            } else {
                assert_eq!(after["oxwireIslandLoads"], json!([saved["oxwireIslandLoads"][1]]));

                // At call dispatch the component commits all its reservations.
                // A failed first action spends the grant for the later load.
                let load = target("__lazyLoadIsland", "editable");
                panel
                    .commit_batch((), [json!({"method": "reject", "params": []}), load.clone()])
                    .await
                    .assert_status(422);
                panel.commit_batch((), [load]).await.assert_status(419);
            }
        }
        Ok(())
    })
}

#[oxwire::component(template = r#"<div><span>{{ view_count }}:{{ count }}</span>
@island(name: 'step')<b>{{ view_count }}</b>@endisland
</div>"#)]
#[derive(Serialize, Deserialize, Default)]
struct IslandActionOrder {
    count: u32,
    #[wire(skip)]
    last_view_count: std::sync::atomic::AtomicU32,
}

impl oxwire::Hooks for IslandActionOrder {
    fn rendering(&mut self, _: &mut Cx) {
        assert_eq!(
            self.last_view_count.load(Relaxed),
            self.count,
            "with() must run before rendering"
        );
    }
}

#[oxwire::actions]
impl IslandActionOrder {
    fn with(&self) -> oxwire::Result<Value> {
        self.last_view_count.store(self.count, Relaxed);
        Ok(json!({"view_count": self.count}))
    }

    pub fn first(&mut self, explicit: bool, #[cx] cx: &mut oxwire::Cx) {
        assert_eq!(self.count, 1, "the browser edit must precede the action");
        self.count += 1;
        if explicit {
            cx.render_island(oxwire::Island::new("step"));
        }
        // Oxwire queues explicit renders until the action returns.
        self.count += 1;
    }

    pub fn second(&mut self, expected_view_count: u32) {
        assert_eq!(self.count, 3);
        assert_eq!(self.last_view_count.load(Relaxed), expected_view_count);
        self.count += 1;
    }
}

#[test]
fn island_fragments_use_state_at_their_action_boundary_or_after_the_batch() -> oxwire::Result<()> {
    oxwire::test::run(async {
        let app = app()?;
        for (explicit, mode, fragment_count) in [
            (true, None, 3),
            (false, Some("append"), 3),
            (false, Some("prepend"), 3),
            (false, Some("morph"), 4),
        ] {
            let mut panel = oxwire::test::<IslandActionOrder>(&app).mount(()).await;
            panel.assert_status(200);
            let mut first = json!({"method": "first", "params": [explicit]});
            if let Some(mode) = mode {
                first["metadata"] = json!({"island": {"name": "step", "mode": mode}});
            }
            panel
                .commit_batch(
                    json!({"count": 1}),
                    [
                        first,
                        json!({"method": "second", "params": [if mode == Some("morph") { 0 } else { 3 }]}),
                    ],
                )
                .await
                .assert_status(200);
            assert_eq!(panel.get("count"), Some(json!(4)));

            let response = response_component(panel.response().body());
            let effects = &response["effects"];
            let fragments = effects["islandFragments"].as_array().expect("island fragments");
            assert_eq!(fragments.len(), 1);
            let fragment = fragments[0].as_str().expect("island HTML");
            assert!(
                fragment.contains(&format!("<b>{fragment_count}</b>")),
                "{fragment}"
            );
            if explicit {
                assert!(
                    effects["html"]
                        .as_str()
                        .is_some_and(|html| html.contains("<span>4:4</span>"))
                );
            } else {
                assert!(
                    effects["html"].is_null(),
                    "implicit island target suppresses the root"
                );
            }
        }
        Ok(())
    })
}

#[oxwire::component(template = r#"<div>
@island(name: 'define')
@section('summary', 'defined')
<b>@yield('summary', 'fallback')</b>
@endisland
@island(name: 'read')
<i>@yield('summary', 'fallback')</i>
@endisland
</div>"#)]
#[derive(Serialize, Deserialize, Default)]
struct IslandSections {}

#[oxwire::actions]
impl IslandSections {
    pub fn refresh_sections(&mut self, #[cx] cx: &mut Cx) {
        cx.render_island(oxwire::Island::new("define"));
        cx.render_island(oxwire::Island::new("read"));
    }
}

#[test]
fn selected_islands_isolate_sections_but_inline_mount_shares_them() -> oxwire::Result<()> {
    // Matches the IslandSections case in the Livewire island render-hooks oracle.
    oxwire::test::run(async {
        let app = app()?;
        let mut panel = oxwire::test::<IslandSections>(&app).mount(()).await;
        panel.assert_status(200);
        assert!(panel.html().contains("<i>defined</i>"), "{}", panel.html());

        panel.call("refresh_sections", ()).await.assert_status(200);
        let response = response_component(panel.response().body());
        let fragments = response["effects"]["islandFragments"]
            .as_array()
            .expect("island fragments");
        assert_eq!(fragments.len(), 2);
        let first = fragments[0].as_str().expect("first island HTML");
        let second = fragments[1].as_str().expect("second island HTML");
        assert!(first.contains("<b>defined</b>"), "{first}");
        assert!(second.contains("<i>fallback</i>"), "{second}");
        Ok(())
    })
}
