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
    #[upload]
    attachment: Option<TemporaryUpload>,
}

#[oxwire::actions]
impl Editor {
    pub fn save(&mut self, _message: String) {}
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
    let root = std::env::temp_dir().join(format!("oxwire-blade-check-{:016x}", rand::random::<u64>()));
    fs::create_dir(&root).unwrap();
    let dir = TestDir(root);
    let views = dir.0.join("resources/views");
    fs::create_dir_all(views.join("oxwire")).unwrap();
    fs::write(views.join("oxwire/template-editor.blade.html"), template).unwrap();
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
