//! Regression probes for Oxwire’s required Oxblade behavior, independent of Oxwire's dispatcher.

use oxblade::{
    engine::{Environment, Limits, RenderBudget, RequestContext},
    extend::{
        MarkedResponse, PrefixComponentOptions, PrefixComponentRender, StructuralInstrumentation,
        StructuralRender,
    },
    loader::MemoryLoader,
    region::Registration,
    value::ValueMap,
};

const OPEN: &str = "<!--[if BLOCK]><![endif]-->";
const CLOSE: &str = "<!--[if ENDBLOCK]><![endif]-->";

fn markers() -> StructuralInstrumentation {
    StructuralInstrumentation::new(Registration::new("probe.morph-markers", "1")).markers(OPEN, CLOSE)
}

fn prefix_options() -> PrefixComponentOptions {
    PrefixComponentOptions::new()
        .preserve_slots(true)
        .preserve_closing_newline(true)
}

fn response(env: &Environment<MemoryLoader>, view: &str) -> oxblade::error::Result<String> {
    let budget = RenderBudget::new(Limits::default()).with_extension(StructuralRender::new().markers(true));
    let request = RequestContext {
        budget: Some(budget.clone()),
        ..Default::default()
    };
    let body = env.render_marked_layers(view, [], &request, None)?;
    finalize(body, &budget)
}

fn finalize(body: oxblade::MarkedHtml, budget: &RenderBudget) -> oxblade::error::Result<String> {
    let mut output = MarkedResponse::new(budget);
    output.write_marked(body)?;
    Ok(String::from_utf8(output.into_response().into_response_bytes())
        .unwrap_or_else(|error| panic!("the renderer returned invalid UTF-8: {error}")))
}

#[test]
fn closing_named_slot_adjacent_to_if_preserves_default_slot_opener() -> oxblade::error::Result<()> {
    let loader = MemoryLoader::new()
        .view(
            "adjacent",
            "<main><x-probe-panel><x-slot:heading>H</x-slot:heading>@if(true)<b>S</b>@endif</x-probe-panel></main>",
        )
        .view(
            "spaced",
            "<main><x-probe-panel><x-slot:heading>H</x-slot:heading> @if(true)<b>S</b>@endif</x-probe-panel></main>",
        );
    let env = Environment::builder(loader)
        .structural_instrumentation(markers())?
        .component_prefix_with_options("probe", prefix_options(), |_, _, cx, out| {
            out.write_marked(cx.slots().marked("slot")?.unwrap())?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    assert_eq!(
        response(&env, "adjacent")?,
        format!("<main>{OPEN}<b>S</b>{CLOSE}</main>")
    );
    assert_eq!(
        response(&env, "spaced")?,
        format!("<main> {OPEN}<b>S</b>{CLOSE}</main>")
    );
    Ok(())
}

#[test]
fn prefix_slot_capture_preserves_authored_name_and_body_bytes() -> oxblade::error::Result<()> {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "<main><x-probe-panel><x-slot name=\"pageTitle\"> H </x-slot><b>S</b> </x-probe-panel></main>",
    ))
    .structural_instrumentation(markers())?
    .component_prefix_with_options("probe", prefix_options(), |_, _, cx, out| {
        let slots = cx.slots();
        assert_eq!(slots.names().collect::<Vec<_>>(), ["pageTitle", "slot"]);
        assert_eq!(slots.marked("page_title")?.unwrap().html().as_str(), " H ");
        out.write_marked(slots.marked("pageTitle")?.unwrap())?;
        out.write_marked(slots.marked("slot")?.unwrap())?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();
    assert_eq!(response(&env, "page")?, "<main> H <b>S</b> </main>");
    Ok(())
}

#[test]
fn portable_region_body_preserves_section_parent_positions() -> oxblade::error::Result<()> {
    let loader = MemoryLoader::new()
        .view("layout", "<main>@section('body')BASE{{ '' }}@show</main>")
        .view("page", "@extends('layout')\n@section('body')\n@probe()\n@parent{{ '' }}@if(true)<b>S</b>@endif\n@endprobe\n@endsection");
    let plain = Environment::builder(loader.clone())
        .region_fn(
            "probe",
            "endprobe",
            Registration::new("probe.region", "1"),
            |region| {
                let body = region.render_body(ValueMap::new(), |_| Ok(()))?;
                region.out().write_body(body)
            },
        )?
        .build();
    let marked = Environment::builder(loader)
        .structural_instrumentation(markers())?
        .region_fn(
            "probe",
            "endprobe",
            Registration::new("probe.region", "1"),
            |region| {
                let body = region.render_body_marked(ValueMap::new(), |_| Ok(()))?;
                region.out().write_marked(body)
            },
        )?
        .build();
    assert_eq!(
        plain.render_layers("page", [], &RequestContext::default(), None)?,
        "<main>BASE<b>S</b></main>"
    );
    assert_eq!(
        response(&marked, "page")?,
        format!("<main>BASE{OPEN}<b>S</b>{CLOSE}</main>")
    );
    Ok(())
}

#[test]
fn lazy_block_replays_sites_after_detaching_from_its_output() -> oxblade::error::Result<()> {
    use std::sync::{Arc, Mutex};
    let captured = Arc::new(Mutex::new(String::new()));
    let record = captured.clone();
    let env =
        Environment::builder(MemoryLoader::new().view("page", "@probe()@if(true)<b>S</b>@endif @endprobe"))
            .structural_instrumentation(markers())?
            .block_directive_fn_lazy("probe", "endprobe", move |_, body, _, context| {
                let html = finalize(body.render_marked()?, context.request().budget.as_ref().unwrap())?;
                *record.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = html;
                Ok(())
            })?
            .build();

    assert_eq!(response(&env, "page")?, "");
    assert_eq!(*captured.lock().unwrap(), format!("{OPEN}<b>S</b>{CLOSE} "));
    Ok(())
}

#[test]
fn line_ending_after_prefix_close_is_in_the_response() -> oxblade::error::Result<()> {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "<main><x-probe-panel>child</x-probe-panel>\n<b>next</b></main>",
    ))
    .structural_instrumentation(markers())?
    .component_prefix_with_options("probe", prefix_options(), |_, _, cx, out| {
        out.write_marked(cx.slots().marked("slot")?.unwrap())?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();

    assert_eq!(response(&env, "page")?, "<main>child\n<b>next</b></main>");
    Ok(())
}

#[test]
fn comment_does_not_separate_implicit_directive_names() -> oxblade::error::Result<()> {
    let adjacent = concat!(
        "<main>@script<script>A</script>@endscript",
        "{{-- separator --}}@assets<style>B</style></main>",
    );
    let separated = concat!(
        "<main>@script<script>A</script>@endscript",
        "{{-- separator --}} @assets<style>B</style>@endassets</main>",
    );
    let builder = |source: &str| {
        Environment::builder(MemoryLoader::new().view("page", source))
            .block_directive_fn_lazy("script", "endscript", |_, _, _, _| Ok(()))?
            .block_directive_fn_lazy("assets", "endassets", |_, _, _, _| Ok(()))
    };
    let env = builder(adjacent)?.structural_instrumentation(markers())?.build();
    assert_eq!(response(&env, "page")?, "<main>@assets<style>B</style></main>");
    let env = builder(separated)?.structural_instrumentation(markers())?.build();
    assert_eq!(response(&env, "page")?, "<main> </main>");
    Ok(())
}
