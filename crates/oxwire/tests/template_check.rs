//! Static Oxwire bindings checked through the application provider and Blade checker.

#![allow(clippy::unwrap_used)]

use std::{fs, path::PathBuf};

use laravel::Application;
use oxblade::check::DiagnosticKind;
use oxblade_laravel::{BladeEngine, BladeServiceProvider};
use oxwire::{OxwireServiceProvider, TemporaryUpload};

#[oxwire::form]
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct EditorForm {
    title: String,
    #[locked]
    record: u64,
}

#[oxwire::component(name = "template-editor")]
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Editor {
    form: EditorForm,
    #[locked]
    id: u64,
    #[wire(skip)]
    #[allow(dead_code)]
    secret: String,
    #[reactive]
    count: u64,
    totals: u64,
    #[upload]
    attachment: Option<TemporaryUpload>,
    #[upload]
    attachments: Vec<TemporaryUpload>,
}

#[oxwire::actions]
impl Editor {
    pub fn save(&mut self, _message: String) {}
    #[on("saved")]
    fn saved(&mut self) {}
    #[computed]
    fn total(&self) -> u64 {
        self.totals
    }
    #[allow(dead_code)]
    fn private_action(&mut self) {}
    #[js]
    fn client_action(&self) -> &'static str {
        "true"
    }
}

struct TestDir(PathBuf);

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn check(template: &str) -> oxblade_laravel::CheckResult {
    check_with_views(template, &[]).await
}

async fn check_with_views(template: &str, extra_views: &[(&str, &str)]) -> oxblade_laravel::CheckResult {
    let root = std::env::temp_dir().join(format!("oxwire-blade-check-{:016x}", rand::random::<u64>()));
    fs::create_dir(&root).unwrap();
    let dir = TestDir(root);
    let views = dir.0.join("resources/views");
    fs::create_dir_all(views.join("oxwire")).unwrap();
    fs::write(views.join("oxwire/template-editor.blade.html"), template).unwrap();
    for (name, source) in extra_views {
        let path = views.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    fs::write(
        views.join("page.blade.html"),
        r#"<button wire:click="notOwned">Page</button>"#,
    )
    .unwrap();

    let app = Application::configure()
        .for_testing(&dir.0)
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(OxwireServiceProvider::default());
        })
        .create();
    app.boot().await.unwrap();
    let engine = app.resolve::<BladeEngine>().await;
    oxblade_laravel::check(&app).engine(&engine).run().unwrap()
}

#[tokio::test]
async fn registered_component_accepts_actions_models_and_magic() {
    let report = check(
        r#"<form wire:submit="save(')')">
        <input wire:model.live="form.title">
        <input type="file" wire:model="attachment">
        <button wire:click.prevent="save" wire:confirm="Proceed?">Save</button>
        <button wire:click="$refresh">Refresh</button>
        <button wire:click="$set('form.title', 'New')">Reset</button>
        <button wire:click="$toggle('open')">Toggle</button>
        <div wire:poll.10s wire:key="row" wire:show="visible"></div>
        </form>"#,
    )
    .await;
    assert!(report.is_clean(), "{report}");
    assert!(report.report.diagnostics.is_empty(), "{report}");
}

#[tokio::test]
async fn diagnoses_unknown_and_non_writable_bindings_with_spans_and_fixes() {
    let report = check(
        r#"<form wire:submit="  saev('message') ">
        <button wire:click="private_action">Private</button>
        <input wire:model.live="form.titel">
        <input wire:model="absent">
        <input wire:model="form.record">
        <input wire:model="id">
        <input wire:model="secret">
        <input wire:model="count">
        </form>"#,
    )
    .await;
    assert!(!report.is_clean());
    let expected = [
        ("oxwire-unknown-action", "saev", Some("save")),
        ("oxwire-unknown-action", "private_action", None),
        ("oxwire-unknown-model", "form.titel", Some("form.title")),
        ("oxwire-unknown-model", "absent", None),
        ("oxwire-protected-model", "form.record", None),
        ("oxwire-protected-model", "id", None),
        ("oxwire-protected-model", "secret", None),
        ("oxwire-protected-model", "count", None),
    ];
    assert_eq!(report.report.diagnostics.len(), expected.len(), "{report}");
    for (diagnostic, (code, value, replacement)) in report.report.diagnostics.iter().zip(expected) {
        assert_eq!(diagnostic.kind, DiagnosticKind::Error);
        assert_eq!(diagnostic.code, code);
        let source = report.sources.source(diagnostic.span.file).unwrap();
        assert_eq!(
            &source[diagnostic.span.start as usize..diagnostic.span.end as usize],
            value
        );
        assert!(!diagnostic.notes.is_empty());
        assert_eq!(
            diagnostic.fix.as_ref().map(|fix| fix.replacement.as_str()),
            replacement
        );
        if let Some(fix) = &diagnostic.fix {
            assert_eq!(fix.span, diagnostic.span);
        }
    }
}

#[tokio::test]
async fn leaves_dynamic_and_client_expressions_unchecked() {
    let report = check(
        r#"<div>
        <button wire:click="{{ action }}">Dynamic</button>
        <button wire:click="$wire.$js.open()">Client expression</button>
        <button wire:click="client_action">Declared client action</button>
        <button wire:click="$parent.save()">Parent</button>
        <button wire:click="ready ? save() : cancel()">Conditional</button>
        <input wire:model="{{ path }}">
        <input wire:model="$parent.title">
        </div>"#,
    )
    .await;
    assert!(report.is_clean(), "{report}");
    let bindings: Vec<_> = report
        .report
        .diagnostics
        .iter()
        .filter(|d| d.code == "oxwire-dynamic-binding")
        .collect();
    assert_eq!(bindings.len(), 7, "{report}");
    assert!(bindings.iter().all(|d| d.kind == DiagnosticKind::Unchecked));
}

#[tokio::test]
async fn island_targets_preserve_action_lookup_and_custom_directives_are_unchecked() {
    let report = check(
        r#"<div>
        <button wire:click="save" wire:island.append="summary">Save</button>
        <button wire:click="save" wire:island="summary">Replace</button>
        <button wire:click="saev" wire:island.prepend="summary">Typo</button>
        <div wire:application-directive="arbitrary-label"></div>
        </div>"#,
    )
    .await;
    let [typo, custom] = report.report.diagnostics.as_slice() else {
        panic!("{report}");
    };
    assert_eq!(typo.code, "oxwire-unknown-action");
    assert_eq!(typo.kind, DiagnosticKind::Error);
    assert_eq!(typo.fix.as_ref().unwrap().replacement, "save");
    assert_eq!(custom.kind, DiagnosticKind::Unchecked);
}

#[tokio::test]
async fn accepts_protocol_calls_and_client_aliases() {
    let report = check(
        r#"<div>
        <button wire:click="__dispatch('saved', {})">Dispatch</button>
        <button wire:click="id">Component ID</button>
        <button wire:click="$commit">Commit</button>
        <button wire:click="$dispatch('saved')">Event</button>
        <button wire:click="$dispatchSelf('saved')">Self event</button>
        <button wire:click="$dispatchTo('template-editor', 'saved')">Targeted event</button>
        <div wire:init="__lazyLoad('snapshot')"></div>
        <div wire:intersect.once="__lazyLoadIsland"></div>
        </div>"#,
    )
    .await;
    assert!(report.is_clean(), "{report}");
    assert_eq!(report.report.diagnostics.len(), 4, "{report}");
    assert!(
        report
            .report
            .diagnostics
            .iter()
            .all(|d| d.kind == DiagnosticKind::Unchecked)
    );
}

#[tokio::test]
async fn computed_model_roots_are_read_only_without_rename_fixes() {
    let report = check(
        r#"<div>
        <input wire:model="total">
        <input wire:model="total.amount">
        <input wire:model="totals">
        </div>"#,
    )
    .await;
    assert_eq!(report.report.diagnostics.len(), 2, "{report}");
    for diagnostic in &report.report.diagnostics {
        assert_eq!(diagnostic.code, "oxwire-protected-model");
        assert_eq!(diagnostic.kind, DiagnosticKind::Error);
        assert!(diagnostic.message.contains("computed properties are read-only"));
        assert!(diagnostic.fix.is_none());
    }
}

#[tokio::test]
async fn accepts_upload_bindings_when_the_effective_type_is_file_or_indeterminate() {
    let report = check_with_views(
        r#"<div>
        <input type="FILE" {{-- a comment --}} wire:model="attachment">
        <input type="file" multiple wire:model="attachments">
        <input type="f&#105;le" wire:model="attachment">
        <input type="{{ input_type }}" wire:model="attachment">
        <x-file-input wire:model="attachment" />
        </div>"#,
        &[(
            "components/file-input.blade.html",
            r#"<input type="file" {{ attributes }}>"#,
        )],
    )
    .await;
    assert!(report.is_clean(), "{report}");
    let bindings: Vec<_> = report
        .report
        .diagnostics
        .iter()
        .filter(|d| d.code == "oxwire-dynamic-binding")
        .collect();
    assert_eq!(bindings.len(), 3, "{report}");
    assert!(bindings.iter().all(|d| d.kind == DiagnosticKind::Unchecked));

    let report = check(r#"<input type="text" wire:model="attachment">"#).await;
    let [binding] = report.report.diagnostics.as_slice() else {
        panic!("{report}");
    };
    assert_eq!(binding.code, "oxwire-protected-model");
    assert_eq!(binding.kind, DiagnosticKind::Error);
}

#[tokio::test]
async fn leaves_indeterminate_upload_types_unchecked() {
    for template in [
        r#"<input @if(false) type="text" @else type="file" @endif wire:model="attachment">"#,
        r#"<input @if(true) type="file" @else type="text" @endif wire:model="attachment">"#,
        r#"<input @if(true) type="file" @endif wire:model="attachment">"#,
        r#"<input type="file" TYPE="text" wire:model="attachment">"#,
        r#"<input {{ attributes }} wire:model="attachment">"#,
        r#"<input wire:model="attachment" {!! attributes !!}>"#,
        r#"<input x-bind:type="inputType" wire:model="attachment">"#,
        r#"<input :type="inputType" wire:model="attachment">"#,
        r#"<input x-bind="inputAttrs" wire:model="attachment">"#,
        r#"<input type="file" x-bind:multiple="allowMany" wire:model="attachment">"#,
        r#"<input type="file" :multiple="allowMany" wire:model="attachment">"#,
    ] {
        let report = check(template).await;
        assert!(report.is_clean(), "{template}: {report}");
        let bindings: Vec<_> = report
            .report
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "oxwire-dynamic-binding")
            .collect();
        assert_eq!(bindings.len(), 1, "{template}: {report}");
        assert_eq!(bindings[0].kind, DiagnosticKind::Unchecked);
    }
}

#[tokio::test]
async fn rejects_invalid_file_input_bindings_and_unquoted_slash_type() {
    let report = check(r#"<input type="file" wire:model="form.title">"#).await;
    let [binding] = report.report.diagnostics.as_slice() else {
        panic!("{report}");
    };
    assert_eq!(binding.code, "oxwire-invalid-model");
    assert_eq!(binding.kind, DiagnosticKind::Error);

    let report = check(r#"<input type="file" multiple wire:model="attachment">"#).await;
    let [binding] = report.report.diagnostics.as_slice() else {
        panic!("{report}");
    };
    assert_eq!(binding.code, "oxwire-invalid-model");
    assert_eq!(binding.kind, DiagnosticKind::Error);

    let report = check(r#"<input wire:model="attachment" type=file/>"#).await;
    let [binding] = report.report.diagnostics.as_slice() else {
        panic!("{report}");
    };
    assert_eq!(binding.code, "oxwire-protected-model");
    assert_eq!(binding.kind, DiagnosticKind::Error);

    let report = check(
        r#"<div>
        <input type="file" wire:model="attachments">
        <input type="file" multiple wire:model="attachments">
        <input wire:model="attachment" type="file"/>
        <input wire:model="attachment" type=file />
        </div>"#,
    )
    .await;
    assert!(report.is_clean(), "{report}");
    assert!(report.report.diagnostics.is_empty(), "{report}");
}

#[tokio::test]
async fn skips_text_only_html_element_contents_while_checking_opening_tags() {
    let report = check(
        r#"<div>
        <textarea><button wire:click="example">Example</button></textarea>
        <textarea wire:model="form.title"><button wire:click="example">Example</button></textarea>
        <title><button wire:click="example">Example</button></title>
        <iframe src="about:blank"><button wire:click="example">Example</button></iframe>
        </div>"#,
    )
    .await;
    assert!(report.is_clean(), "{report}");
    assert!(report.report.diagnostics.is_empty(), "{report}");

    let report = check(
        r#"<textarea wire:model="form.titel"><button wire:click="example">Example</button></textarea>"#,
    )
    .await;
    let [binding] = report.report.diagnostics.as_slice() else {
        panic!("{report}");
    };
    assert_eq!(binding.code, "oxwire-unknown-model");
    assert_eq!(binding.kind, DiagnosticKind::Error);

    for template in [
        r#"<textarea data-example=x/><button wire:click="example">Example</button></textarea><button wire:click="missing">After</button>"#,
        r#"<textarea>{{ "</textarea>" }}<button wire:click="example">Example</button></textarea><button wire:click="missing">After</button>"#,
        r#"<textarea>{{ "}} </textarea>" }}<button wire:click="example">Example</button></textarea><button wire:click="missing">After</button>"#,
    ] {
        let report = check(template).await;
        let [binding] = report.report.diagnostics.as_slice() else {
            panic!("{template}: {report}");
        };
        assert_eq!(binding.code, "oxwire-unknown-action");
        assert_eq!(binding.kind, DiagnosticKind::Error);
        assert!(binding.message.contains("missing"), "{template}: {report}");
    }

    let report = check(r#"<input :type="inputType" wire:model="form.title">"#).await;
    assert!(report.is_clean(), "{report}");
    let [binding] = report.report.diagnostics.as_slice() else {
        panic!("{report}");
    };
    assert_eq!(binding.code, "oxwire-dynamic-binding");
    assert_eq!(binding.kind, DiagnosticKind::Unchecked);
}
