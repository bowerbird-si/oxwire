//! Inline island rendering through the Laravel adapter.

#![cfg(feature = "testing")]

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
                BladeEngine::new().extend(|builder| builder.region_view("region-test::repeat"))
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
        assert_eq!(
            entries[2], entries[4],
            "both visits have the same name and site token"
        );
        assert_ne!(
            state["oxwireIslandBindingIds"][2],
            state["oxwireIslandBindingIds"][4]
        );
        assert_eq!(entries[3], entries[5]);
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
