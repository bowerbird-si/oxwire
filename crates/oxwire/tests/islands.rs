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
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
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
