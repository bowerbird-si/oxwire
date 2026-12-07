use std::path::PathBuf;

use laravel::console::{Commands, Console, clap};

use crate::Result;

mod project_fs;
mod scaffold;

use project_fs::Project;

const VIEW: &str = "<div>\n    {{ title }}\n</div>\n";
const LAYOUT: &str = "<!doctype html>\n<html lang=\"en\">\n<head>\n    <meta charset=\"utf-8\">\n    <title>Application</title>\n    @oxwireStyles\n</head>\n<body>\n    {!! slot !!}\n    @oxwireScripts\n</body>\n</html>\n";

pub(crate) fn register(commands: &mut Commands) {
    scaffold::register(commands);
    commands.add::<PublishPagination>();
    commands.add::<PublishAssets>();
}

struct Name {
    slug: String,
    module: String,
    type_name: String,
}

impl Name {
    fn parse(name: &str) -> Result<Self> {
        if name.len() > 80
            || !name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            || name.split('-').any(|word| {
                word.is_empty() || !word.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
        {
            return Err(laravel::Error::msg(
                "use a kebab-case name starting with a letter",
            ));
        }
        let module = name.replace('-', "_");
        let mut type_name = String::new();
        for word in name.split('-') {
            type_name.push_str(&word[..1].to_ascii_uppercase());
            type_name.push_str(&word[1..]);
        }
        if matches!(type_name.as_str(), "Self" | "Super" | "Crate") {
            return Err(laravel::Error::msg("choose an unreserved Rust type name"));
        }
        Ok(Self {
            slug: name.into(),
            module,
            type_name,
        })
    }
}

fn base() -> PathBuf {
    laravel::config().app.base_path.clone()
}

fn stub(project: &Project, name: &str, fallback: &str) -> Result<String> {
    Ok(project
        .read(&base().join("stubs/oxwire").join(name))?
        .unwrap_or_else(|| fallback.to_owned()))
}

/// Publish the exact client bundles for an optional static server or CDN.
#[derive(clap::Parser)]
#[command(name = "oxwire:publish-assets")]
struct PublishAssets {
    /// Replace different copies from an earlier Oxwire release.
    #[arg(long)]
    force: bool,
}

#[laravel::console::command]
impl PublishAssets {
    async fn handle(self, console: &mut Console) -> Result<()> {
        #[cfg(unix)]
        {
            let root = laravel::config().app.public_path("");
            let base = base();
            let paths = tokio::task::spawn_blocking(move || {
                let files = crate::assets::published_files();
                publish_assets::publish(&base, &root.join("vendor/oxwire"), files, self.force)
            })
            .await
            .map_err(|error| laravel::Error::new(500, error))??;
            for path in paths {
                console.info(format!("Published {}", path.display()));
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = (self, console);
            Err(laravel::Error::msg(
                "safe asset publication is unavailable on this platform",
            ))
        }
    }
}

mod publish_assets {
    use std::path::{Component, Path, PathBuf};

    use super::{Project, Result};

    pub(super) fn publish<'a>(
        base: &Path,
        directory: &Path,
        files: impl IntoIterator<Item = (&'a str, &'a [u8])>,
        force: bool,
    ) -> Result<Vec<PathBuf>> {
        let project = Project::open(base)?;
        let mut changes = Vec::new();
        for (name, bytes) in files {
            let mut parts = Path::new(name).components();
            if !matches!(parts.next(), Some(Component::Normal(part)) if part == name)
                || parts.next().is_some()
            {
                return Err(laravel::Error::msg("invalid relative asset destination"));
            }
            let entry = project.entry(&directory.join(name), true)?;
            let replace = match entry.read(bytes.len())? {
                Some(current) if current == bytes => continue,
                Some(_) if !force => {
                    return Err(laravel::Error::msg(format!(
                        "{} differs; republish with --force",
                        entry.path.display()
                    )));
                }
                Some(_) => true,
                None => false,
            };
            changes.push((entry, bytes, replace));
        }
        let mut published = Vec::new();
        for (entry, bytes, replace) in changes {
            entry.write(bytes, replace)?;
            published.push(entry.path);
        }
        Ok(published)
    }
}

/// Copy the four pagination views into the application's vendor view directory.
#[derive(clap::Parser)]
#[command(name = "oxwire:publish-pagination")]
struct PublishPagination;

#[laravel::console::command]
impl PublishPagination {
    async fn handle(self, console: &mut Console) -> Result<()> {
        scaffold::write_files(pagination_files(), false, console)
    }
}

fn pagination_files() -> Vec<(PathBuf, String)> {
    let directory = laravel::config()
        .app
        .resource_path("views/vendor/oxwire-pagination");
    let files = [
        (
            "tailwind.blade.html",
            include_str!("../assets/pagination/tailwind.blade.html"),
        ),
        (
            "simple-tailwind.blade.html",
            include_str!("../assets/pagination/simple-tailwind.blade.html"),
        ),
        (
            "bootstrap.blade.html",
            include_str!("../assets/pagination/bootstrap.blade.html"),
        ),
        (
            "simple-bootstrap.blade.html",
            include_str!("../assets/pagination/simple-bootstrap.blade.html"),
        ),
    ];
    files
        .into_iter()
        .map(|(name, content)| (directory.join(name), content.into()))
        .collect()
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Format {
    Inline,
    Separate,
}

/// Convert the view layout of a component generated by oxwire:make.
#[derive(clap::Parser)]
#[command(name = "oxwire:convert")]
struct Convert {
    name: String,
    #[arg(long)]
    to: Option<Format>,
    #[arg(long, conflicts_with_all = ["sfc", "to"])]
    mfc: bool,
    #[arg(long, conflicts_with = "to")]
    sfc: bool,
    #[arg(long)]
    emoji: Option<bool>,
    #[arg(long)]
    test: bool,
}

#[laravel::console::command]
impl Convert {
    async fn handle(self, console: &mut Console) -> Result<()> {
        let Some(to) = self.to else {
            return scaffold::convert(self, console);
        };
        let name = scaffold::ComponentName::parse(&self.name)?;
        let base = base();
        let app_config = laravel::config();
        let config = app_config.section::<crate::OxwireConfig>();
        let source_file = name.class_source(&base, config);
        let view_file = name.class_view(&base, config);
        let view = scaffold::relative_string(&base, &view_file)?;
        let project = Project::open(&base)?;
        let source_file = project.entry(&source_file, false)?;
        let (mut source, snapshot) = source_file.require_text_snapshot()?;
        let argument = template_argument(&source, &name.leaf)?;
        let (replacement, create_view, cleanup) = match (to, argument.inline) {
            (Format::Inline, false) if argument.value == view => {
                let view_entry = project.entry(&view_file, false)?;
                let (template, snapshot) = view_entry.require_text_snapshot()?;
                (format!("template = {template:?}"), None, Some(snapshot))
            }
            (Format::Separate, true) => {
                let view_entry = project.entry(&view_file, true)?;
                (
                    format!("template_file = {view:?}"),
                    Some((view_entry, argument.value)),
                    None,
                )
            }
            _ => {
                return Err(laravel::Error::msg(
                    "the component already uses this layout or has a custom file path",
                ));
            }
        };
        source.replace_range(argument.range, &replacement);
        #[cfg(test)]
        project_fs::test_hook::before_install();

        let created = create_view
            .map(|(entry, template)| entry.write(template.as_bytes(), false))
            .transpose()?;
        if let Err(error) = snapshot.replace(source.as_bytes()) {
            if let Some(created) = created {
                created.rollback(console);
            }
            return Err(error);
        }
        if let Some(cleanup) = cleanup {
            cleanup.cleanup(console)?;
        }
        console.info(format!("Converted {}", name.public));
        Ok(())
    }
}

struct TemplateArgument {
    inline: bool,
    value: String,
    range: std::ops::Range<usize>,
}

fn template_argument(source: &str, name: &Name) -> Result<TemplateArgument> {
    use syn::{Expr, Item, Lit, Meta, Token, punctuated::Punctuated, spanned::Spanned as _};
    let read = |error| laravel::Error::new(400, error);
    let code = syn::parse_file(source).map_err(read)?;
    let invalid = || laravel::Error::msg("component must declare template or template_file as a string");
    for item in code.items {
        let Item::Struct(item) = item else { continue };
        if item.ident != name.type_name {
            continue;
        }
        for attr in item.attrs {
            if attr
                .path()
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .ne(["oxwire", "component"].iter().copied())
            {
                continue;
            }
            let arguments = attr
                .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
                .map_err(read)?;
            for meta in arguments {
                let Meta::NameValue(arg) = meta else { continue };
                let inline = arg.path.is_ident("template");
                if !inline && !arg.path.is_ident("template_file") {
                    continue;
                }
                let range = source_range(arg.path.span(), arg.value.span());
                let Expr::Lit(expr) = arg.value else {
                    return Err(invalid());
                };
                let Lit::Str(value) = expr.lit else {
                    return Err(invalid());
                };
                return Ok(TemplateArgument {
                    inline,
                    value: value.value(),
                    range,
                });
            }
        }
    }
    Err(invalid())
}

// The console parses source outside a procedural macro, where byte ranges
// require proc-macro2's span-locations feature.
fn source_range(start: proc_macro2::Span, end: proc_macro2::Span) -> std::ops::Range<usize> {
    start.byte_range().start..end.byte_range().end
}

#[cfg(test)]
#[path = "commands/oxwire_config.rs"]
mod published_config;

#[cfg(test)]
mod tests {
    use laravel::{Application, config::Env, testing::MakesConsoleRequests as _};

    use super::*;

    #[tokio::test]
    async fn published_config_compiles_and_configures_an_application() -> Result<()> {
        let directory = tempfile_path();
        let base = directory.0.clone();
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_config(published_config::configure)
            .with_config(move |config, _| {
                config.app.base_path.clone_from(&base);
                let mut published = config.section::<crate::OxwireConfig>().clone();
                published.make_command.kind = crate::MakeFormat::Mfc;
                config.set(published);
            })
            .with_providers(|providers| {
                providers.add(crate::OxwireServiceProvider::default());
            })
            .create();

        app.command("oxwire:config").await.assert_successful();
        assert_eq!(
            std::fs::read_to_string(directory.0.join("config/oxwire.rs"))?,
            scaffold::CONFIG,
        );
        app.command("oxwire:make configured-card")
            .await
            .assert_successful();
        assert!(
            directory
                .0
                .join("resources/views/components/⚡configured-card/configured-card.blade.html")
                .is_file()
        );
        Ok(())
    }

    #[tokio::test]
    async fn configured_roots_can_be_read_but_commands_cannot_mutate_outside_the_app() -> Result<()> {
        use std::{fs, os::unix::fs::symlink};

        let directory = tempfile_path();
        let base = directory.0.clone();
        let outside = tempfile_path();
        let root = outside.0.clone();
        fs::create_dir_all(&base)?;
        fs::create_dir_all(&root)?;
        fs::write(
            root.join("outside-view-review-card.blade.html"),
            "<div>External</div>",
        )?;
        let class = r#"#[oxwire::component(name = "external-card", template = "<div>External</div>")]
struct ExternalCard {}
"#;
        fs::write(root.join("external_card.rs"), class)?;
        symlink(&root, base.join("linked"))?;
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_config(move |config, _| {
                config.app.base_path.clone_from(&base);
                let settings = config.section_mut::<crate::OxwireConfig>();
                settings.component_locations = vec![root.clone()];
                settings.class_path.clone_from(&root);
                settings
                    .component_namespaces
                    .insert("layouts".into(), root.clone());
                settings
                    .component_namespaces
                    .insert("local".into(), base.join("local"));
                settings
                    .component_namespaces
                    .insert("linked".into(), base.join("linked"));
            })
            .with_providers(|providers| {
                providers.add(crate::OxwireServiceProvider::default());
            })
            .create();

        let config = app.config();
        let settings = config.section::<crate::OxwireConfig>();
        let sources = crate::finder::Catalogue::source_paths(
            &directory.0,
            &settings.component_locations,
            None,
            "outside-view-review-card",
        )
        .map_err(laravel::Error::msg)?;
        assert_eq!(
            sources[0].0,
            outside.0.join("outside-view-review-card.blade.html")
        );
        for command in [
            "oxwire:make new-card",
            "oxwire:make new-class --class",
            "oxwire:convert outside-view-review-card --mfc",
            "oxwire:convert external-card --to separate",
            "oxwire:convert linked::outside-view-review-card --mfc",
            "oxwire:make linked::new-card",
            "oxwire:layout --force",
        ] {
            app.command(command).await.assert_failed();
        }
        app.command("oxwire:make local::new-card")
            .await
            .assert_successful();
        assert!(directory.0.join("local/⚡new-card.blade.html").is_file());
        assert_eq!(
            fs::read_to_string(outside.0.join("outside-view-review-card.blade.html"))?,
            "<div>External</div>"
        );
        assert_eq!(fs::read_to_string(outside.0.join("external_card.rs"))?, class);
        assert!(
            !directory
                .0
                .join("resources/views/livewire/external-card.blade.html")
                .exists()
        );
        assert_eq!(fs::read_dir(&outside.0)?.count(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn existing_index_views_and_mfc_sidecars_do_not_get_shadowed() -> Result<()> {
        use std::fs;

        let directory = tempfile_path();
        let base = directory.0.clone();
        let root = base.join("resources/views/components");
        fs::create_dir_all(root.join("index-only-review-card"))?;
        fs::write(
            root.join("index-only-review-card/⚡index.blade.html"),
            "<div>Panel</div>",
        )?;
        fs::create_dir_all(root.join("custom-card"))?;
        fs::write(root.join("custom-card/custom-card.js"), "// existing module")?;
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_config(move |config, _| config.app.base_path.clone_from(&base))
            .with_providers(|providers| {
                providers.add(crate::OxwireServiceProvider::default());
            })
            .create();

        app.command("oxwire:make index-only-review-card")
            .await
            .assert_failed();
        app.command("oxwire:make index-only-review-card --test")
            .await
            .assert_successful();
        assert!(!root.join("⚡index-only-review-card.blade.html").exists());
        assert!(
            fs::read_to_string(directory.0.join("tests/index_only_review_card.rs"))?
                .contains("index-only-review-card/⚡index.blade.html")
        );
        app.command("oxwire:convert index-only-review-card --mfc --emoji=false")
            .await
            .assert_successful();
        assert_eq!(
            fs::read_to_string(root.join("index-only-review-card/index-only-review-card.blade.html"))?,
            "<div>Panel</div>"
        );
        assert!(!root.join("index-only-review-card/⚡index.blade.html").exists());
        app.command("oxwire:make custom-card --mfc --emoji=false")
            .await
            .assert_failed();
        app.command("oxwire:make custom-card --emoji=false")
            .await
            .assert_successful();
        app.command("oxwire:convert custom-card --mfc")
            .await
            .assert_failed();
        assert!(root.join("custom-card.blade.html").is_file());
        assert!(!root.join("custom-card/custom-card.blade.html").exists());
        assert_eq!(
            fs::read_to_string(root.join("custom-card/custom-card.js"))?,
            "// existing module"
        );
        Ok(())
    }

    fn race_test_app(base: PathBuf) -> Application {
        Application::configure()
            .replace_env(Env::default())
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_config(move |config, _| config.app.base_path.clone_from(&base))
            .with_providers(|providers| {
                providers.add(crate::OxwireServiceProvider::default());
            })
            .create()
    }

    #[tokio::test]
    async fn mfc_commands_install_into_the_checked_directory() -> Result<()> {
        use project_fs::test_hook::BEFORE_INSTALL;
        use std::fs;

        let base = tempfile_path();
        let root = base.0.join("resources/views/components");
        fs::create_dir_all(&root)?;
        let app = race_test_app(base.0.clone());
        for (name, command) in [
            ("make-card", "oxwire:make make-card --mfc --js --emoji=false"),
            ("convert-card", "oxwire:convert convert-card --mfc"),
        ] {
            if name == "convert-card" {
                fs::write(root.join("convert-card.blade.html"), "<div>Original</div>")?;
            }
            let target = root.join(name);
            let held = root.join(format!("{name}-held"));
            let (target_in_hook, held_in_hook) = (target.clone(), held.clone());
            BEFORE_INSTALL.set(Some(Box::new(move || {
                fs::rename(&target_in_hook, &held_in_hook).unwrap();
                fs::create_dir(&target_in_hook).unwrap();
                fs::write(target_in_hook.join(format!("{name}.css")), "unchecked").unwrap();
            })));
            app.command(command).await.assert_successful();
            assert!(held.join(format!("{name}.blade.html")).is_file());
            assert!(!target.join(format!("{name}.blade.html")).exists());
            assert_eq!(
                fs::read_to_string(target.join(format!("{name}.css")))?,
                "unchecked"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn view_conversion_preserves_replaced_sources_and_sidecars() -> Result<()> {
        use project_fs::test_hook::BEFORE_INSTALL;
        use std::fs;

        let base = tempfile_path();
        let root = base.0.join("resources/views/components");
        let dir = root.join("card");
        fs::create_dir_all(&dir)?;
        let files = [
            ("card.blade.html", "<div>Original</div>"),
            ("card.js", "// original script"),
            ("card.test.rs", "// original test"),
        ];
        for (name, contents) in files {
            fs::write(dir.join(name), contents)?;
        }
        let hook_dir = dir.clone();
        BEFORE_INSTALL.set(Some(Box::new(move || {
            for (name, _) in files {
                fs::remove_file(hook_dir.join(name)).unwrap();
                fs::write(hook_dir.join(name), "replacement").unwrap();
            }
        })));
        race_test_app(base.0.clone())
            .command("oxwire:convert card --sfc")
            .await
            .assert_successful()
            .assert_error_output_contains("Skipped cleanup because the source changed");
        for (name, _) in files {
            assert_eq!(fs::read_to_string(dir.join(name))?, "replacement");
        }
        let converted = fs::read_to_string(root.join("card.blade.html"))?;
        assert!(converted.contains("<div>Original</div>"));
        assert!(converted.contains("// original script"));
        assert_eq!(fs::read_to_string(root.join("card.test.rs"))?, "// original test");
        Ok(())
    }

    #[tokio::test]
    async fn view_conversion_retains_a_replacement_swapped_in_during_cleanup() -> Result<()> {
        use project_fs::test_hook::BEFORE_CLEANUP_RENAME;
        use std::fs;

        let base = tempfile_path();
        let root = base.0.join("resources/views/components");
        let source = root.join("card.blade.html");
        let original = root.join("saved-original");
        fs::create_dir_all(&root)?;
        fs::write(&source, "<div>Original</div>")?;
        let hook_source = source.clone();
        let hook_original = original.clone();
        BEFORE_CLEANUP_RENAME.set(Some(Box::new(move || {
            fs::rename(&hook_source, hook_original).unwrap();
            fs::write(hook_source, "<div>Replacement</div>").unwrap();
        })));

        let command = race_test_app(base.0.clone())
            .command("oxwire:convert card --mfc")
            .await;
        command
            .assert_failed()
            .assert_error_output_contains("the source changed during cleanup");
        let recovery = fs::read_dir(&root)?
            .collect::<std::io::Result<Vec<_>>>()?
            .into_iter()
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".oxwire-cleanup-")
            })
            .expect("replacement retained for recovery")
            .path()
            .join("card.blade.html");
        command.assert_error_output_contains(&recovery.to_string_lossy());
        assert_eq!(fs::read_to_string(recovery)?, "<div>Replacement</div>");
        assert_eq!(fs::read_to_string(original)?, "<div>Original</div>");
        assert_eq!(
            fs::read_to_string(root.join("card/card.blade.html"))?,
            "<div>Original</div>"
        );
        Ok(())
    }

    #[tokio::test]
    async fn class_conversion_preserves_a_replaced_view_and_refuses_a_replaced_class() -> Result<()> {
        use project_fs::test_hook::BEFORE_INSTALL;
        use std::fs;

        let base = tempfile_path();
        let app = race_test_app(base.0.clone());
        app.command("oxwire:make card --class").await.assert_successful();
        let view = base.0.join("resources/views/livewire/card.blade.html");
        let source = base.0.join("src/components/card.rs");
        fs::write(&view, "<div>Original</div>")?;
        let hook_view = view.clone();
        BEFORE_INSTALL.set(Some(Box::new(move || {
            fs::remove_file(&hook_view).unwrap();
            fs::write(hook_view, "<div>Replacement</div>").unwrap();
        })));
        app.command("oxwire:convert card --to inline")
            .await
            .assert_successful()
            .assert_error_output_contains("Skipped cleanup because the source changed");
        assert_eq!(fs::read_to_string(&view)?, "<div>Replacement</div>");
        assert!(fs::read_to_string(&source)?.contains("<div>Original</div>"));

        fs::remove_file(&view)?;
        let hook_source = source.clone();
        BEFORE_INSTALL.set(Some(Box::new(move || {
            fs::remove_file(&hook_source).unwrap();
            fs::write(hook_source, "// replacement").unwrap();
        })));
        app.command("oxwire:convert card --to separate")
            .await
            .assert_failed()
            .assert_error_output_contains("source changed");
        assert_eq!(fs::read_to_string(&source)?, "// replacement");
        assert!(!view.exists());
        Ok(())
    }

    #[tokio::test]
    async fn class_conversion_rollback_reports_the_retained_replacement() -> Result<()> {
        use project_fs::test_hook::{BEFORE_CLEANUP_RENAME, BEFORE_INSTALL};
        use std::fs;

        let base = tempfile_path();
        let app = race_test_app(base.0.clone());
        app.command("oxwire:make card --class").await.assert_successful();
        app.command("oxwire:convert card --to inline")
            .await
            .assert_successful();
        let source = base.0.join("src/components/card.rs");
        let view = base.0.join("resources/views/livewire/card.blade.html");
        let hook_source = source.clone();
        BEFORE_INSTALL.set(Some(Box::new(move || {
            fs::remove_file(&hook_source).unwrap();
            fs::write(hook_source, "// replacement class").unwrap();
        })));
        let hook_view = view.clone();
        BEFORE_CLEANUP_RENAME.set(Some(Box::new(move || {
            fs::remove_file(&hook_view).unwrap();
            fs::write(hook_view, "<div>Replacement view</div>").unwrap();
        })));
        let command = app.command("oxwire:convert card --to separate --quiet").await;
        command
            .assert_failed()
            .assert_error_output_contains("source changed: ")
            .assert_error_output_contains("Rollback could not finish");
        let recovery = fs::read_dir(view.parent().unwrap())?
            .collect::<std::io::Result<Vec<_>>>()?
            .into_iter()
            .find(|entry| {
                entry
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(crate::finder::RECOVERY_DIRECTORY_PREFIX.as_bytes())
            })
            .expect("replacement retained for recovery")
            .path()
            .join(view.file_name().unwrap());
        command.assert_error_output_contains(&recovery.to_string_lossy());
        assert_eq!(fs::read_to_string(recovery)?, "<div>Replacement view</div>");
        assert_eq!(fs::read_to_string(source)?, "// replacement class");
        Ok(())
    }

    #[tokio::test]
    async fn sfc_commands_do_not_adopt_destination_tests() -> Result<()> {
        use std::fs;

        let base = tempfile_path();
        let root = base.0.join("resources/views/components");
        fs::create_dir_all(root.join("card"))?;
        let sidecar = root.join("card.test.rs");
        fs::write(&sidecar, "// unrelated test")?;
        let app = race_test_app(base.0.clone());
        app.command("oxwire:make card --emoji=false")
            .await
            .assert_failed()
            .assert_error_output_contains("destination sidecar already exists");
        let source = root.join("card/card.blade.html");
        fs::write(&source, "<div>Original</div>")?;
        app.command("oxwire:convert card --sfc")
            .await
            .assert_failed()
            .assert_error_output_contains("destination sidecar already exists");
        assert!(source.is_file());
        assert!(!root.join("card.blade.html").exists());
        assert_eq!(fs::read_to_string(sidecar)?, "// unrelated test");
        Ok(())
    }

    #[tokio::test]
    async fn conversion_keeps_sources_when_the_combined_view_exceeds_the_byte_limit() -> Result<()> {
        use std::fs;

        let base = tempfile_path();
        let root = base.0.join("resources/views/components");
        let source = root.join("card");
        fs::create_dir_all(&source)?;
        let view = "<div>Original</div>";
        let script = format!("//{}", "é".repeat((crate::finder::MAX_SOURCE_BYTES - 2) / 2));
        fs::write(source.join("card.blade.html"), view)?;
        fs::write(source.join("card.js"), &script)?;
        fs::write(source.join("card.test.rs"), "// original test")?;

        let app = race_test_app(base.0.clone());
        app.command("oxwire:convert card --sfc")
            .await
            .assert_failed()
            .assert_error_output_contains("combined single-file view exceeds the source byte limit");

        assert_eq!(fs::read_to_string(source.join("card.blade.html"))?, view);
        assert!(fs::read_to_string(source.join("card.js"))? == script);
        assert_eq!(
            fs::read_to_string(source.join("card.test.rs"))?,
            "// original test"
        );
        assert!(!root.join("card.blade.html").exists());
        assert!(!root.join("card.test.rs").exists());
        Ok(())
    }

    #[tokio::test]
    async fn failed_mfc_creation_can_be_retried() -> Result<()> {
        use std::fs;

        let base = tempfile_path();
        let root = base.0.join("resources/views/components");
        let test = base.0.join("tests/card.rs");
        fs::create_dir_all(test.parent().unwrap())?;
        fs::write(&test, "// existing")?;
        let app = race_test_app(base.0.clone());
        let command = "oxwire:make card --mfc --test --emoji=false";
        app.command(command).await.assert_failed();
        assert_eq!(fs::read_to_string(&test)?, "// existing");
        assert!(!root.join("card/card.blade.html").exists());
        fs::remove_file(&test)?;
        app.command(command).await.assert_successful();
        assert!(root.join("card/card.blade.html").is_file());
        assert!(test.is_file());
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn console_conversion_rejects_non_regular_sources_and_sidecars() -> Result<()> {
        use rustix::fs::{CWD, Mode, mkfifoat};
        use std::fs;

        let directory = tempfile_path();
        let base = directory.0.clone();
        let root = base.join("resources/views/components");
        fs::create_dir_all(root.join("example-card"))?;
        fs::write(
            root.join("example-card/example-card.blade.html"),
            "<div>Example</div>",
        )?;
        for file in ["fifo-card.blade.html", "example-card/example-card.js"] {
            mkfifoat(CWD, root.join(file), Mode::from_bits_truncate(0o600)).map_err(std::io::Error::from)?;
        }
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_config(move |config, _| config.app.base_path.clone_from(&base))
            .with_providers(|providers| {
                providers.add(crate::OxwireServiceProvider::default());
            })
            .create();
        app.command("oxwire:convert fifo-card --mfc")
            .await
            .assert_failed();
        app.command("oxwire:convert example-card --sfc")
            .await
            .assert_failed();
        assert!(root.join("example-card/example-card.blade.html").is_file());
        assert!(!root.join("example-card.blade.html").exists());
        Ok(())
    }

    #[test]
    fn opened_parents_cannot_be_redirected_by_a_symlink_swap() -> Result<()> {
        use std::{fs, os::unix::fs::symlink};

        let directory = tempfile_path();
        let outside = tempfile_path();
        assert!(Project::open(&directory.0.join("app")).is_err());
        assert!(
            !directory.0.exists(),
            "must not create a parent of the project root"
        );
        let parent = directory.0.join("components");
        fs::create_dir_all(&parent)?;
        fs::create_dir_all(&outside.0)?;
        for file in ["replace", "remove"] {
            fs::write(parent.join(file), "original")?;
            fs::write(outside.0.join(file), "outside")?;
        }
        let project = Project::open(&directory.0)?;
        let create = project.entry(&parent.join("create"), false)?;
        let replace = project.entry(&parent.join("replace"), false)?;
        let (_, remove) = project
            .entry(&parent.join("remove"), false)?
            .require_text_snapshot()?;
        let moved = directory.0.join("moved");
        fs::rename(&parent, &moved)?;
        symlink(&outside.0, &parent)?;
        assert!(project.entry(&parent.join("create"), true).is_err());
        create.write(b"created", false)?;
        replace.write(b"replaced", true)?;
        assert!(remove.remove_if_current()?);
        assert_eq!(fs::read(moved.join("replace"))?, b"replaced");
        assert_eq!(fs::read(moved.join("create"))?, b"created");
        assert!(!moved.join("remove").exists());
        assert_eq!(fs::read(outside.0.join("replace"))?, b"outside");
        assert_eq!(fs::read(outside.0.join("remove"))?, b"outside");
        assert!(!outside.0.join("create").exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn asset_destinations_cannot_escape_the_public_root() -> Result<()> {
        use std::{fs, os::unix::fs::symlink};

        struct Directory(PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let base =
            Directory(std::env::temp_dir().join(format!("oxwire-assets-{}", laravel::str::random(32))));
        let public = base.0.join("public");
        let outside = base.0.join("outside");
        fs::create_dir_all(&public)?;
        fs::create_dir_all(outside.join("oxwire"))?;
        fs::write(outside.join("oxwire/asset.js"), "untouched")?;
        symlink(&outside, public.join("vendor"))?;
        let files = [("asset.js", b"bundle".as_slice()), ("new.js", b"bundle")];
        for force in [false, true] {
            assert!(publish_assets::publish(&public, &public.join("vendor/oxwire"), files, force).is_err());
        }
        fs::remove_file(public.join("vendor"))?;
        fs::create_dir(public.join("vendor"))?;
        symlink(outside.join("oxwire"), public.join("vendor/oxwire"))?;
        for force in [false, true] {
            assert!(publish_assets::publish(&public, &public.join("vendor/oxwire"), files, force).is_err());
            assert!(
                publish_assets::publish(&public, &public.join("../outside/oxwire"), files, force).is_err()
            );
            assert!(
                publish_assets::publish(
                    &public,
                    &public.join("vendor"),
                    [("../new.js", b"bundle".as_slice())],
                    force
                )
                .is_err()
            );
        }
        assert_eq!(fs::read(outside.join("oxwire/asset.js"))?, b"untouched");
        assert_eq!(fs::read_dir(outside.join("oxwire"))?.count(), 1);
        assert!(!public.join("new.js").exists());
        Ok(())
    }

    #[tokio::test]
    async fn view_first_command_shapes_match_the_native_oracle() -> Result<()> {
        let directory = tempfile_path();
        let base = directory.0.clone();
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_config(move |config, _| {
                config.app.base_path.clone_from(&base);
                let oxwire = config.section_mut::<crate::OxwireConfig>();
                oxwire
                    .component_namespaces
                    .insert("examples".into(), "custom/components".into());
                oxwire.component_layout = "examples::layouts.shell".into();
            })
            .with_providers(|providers| {
                providers.add(crate::OxwireServiceProvider::default());
            })
            .create();
        let native: serde_json::Value =
            serde_json::from_str(include_str!("../../../conformance/native/devtools/wp7.json"))?;
        let root = directory.0.join("custom/components");
        let single = root.join("⚡status-card.blade.html");
        let sidecar_test = root.join("⚡status-card.test.rs");
        let cargo_tests = directory.0.join("tests");
        let multi = root.join("⚡status-card");
        let defaults = &app.config().section::<crate::OxwireConfig>().make_command;
        assert_eq!(
            native["make"],
            serde_json::json!({
                "type": format!("{:?}", defaults.kind).to_ascii_lowercase(),
                "emoji": defaults.emoji,
                "with": { "js": defaults.with.js, "css": defaults.with.css, "test": defaults.with.test },
            })
        );
        app.command("make:oxwire examples::StatusCard")
            .await
            .assert_successful();
        assert_eq!(native["default_single"], single.is_file());
        assert!(!cargo_tests.exists());
        let content = "<div>Example</div>
@placeholder
<div>Waiting</div>
@endplaceholder
<script>
console.log('example');
</script>
<style>
div { color: red; }
</style>
<style global>
body { color: black; }
</style>
";
        tokio::fs::write(&single, content).await?;
        app.command("oxwire:make examples::status-card --test")
            .await
            .assert_successful();
        assert_eq!(
            native["test_only"],
            tokio::fs::read_dir(&cargo_tests)
                .await?
                .next_entry()
                .await?
                .is_some()
        );
        assert_eq!(tokio::fs::read_to_string(&single).await?, content);

        tokio::fs::write(
            &sidecar_test,
            "// Synthetic adjacent test
",
        )
        .await?;
        app.command("oxwire:convert examples::status-card --mfc")
            .await
            .assert_successful();
        assert!(!single.exists());
        for (key, suffix) in [
            ("view", "blade.html"),
            ("js", "js"),
            ("css", "css"),
            ("global_css", "global.css"),
            ("test", "test.rs"),
        ] {
            assert_eq!(
                native["converted"][key],
                multi.join(format!("status-card.{suffix}")).is_file()
            );
        }
        let view = tokio::fs::read_to_string(multi.join("status-card.blade.html")).await?;
        assert!(view.contains("@placeholder") && !view.contains("<script>"));
        assert_eq!(
            tokio::fs::read_to_string(multi.join("status-card.js")).await?,
            "console.log('example');"
        );
        tokio::fs::write(multi.join("notes.txt"), "Keep this").await?;
        app.command("oxwire:convert examples::status-card")
            .await
            .assert_successful();
        assert_eq!(
            native["round_trip"],
            single.is_file() && sidecar_test.is_file() && !multi.join("status-card.blade.html").exists()
        );
        assert_eq!(
            tokio::fs::read_to_string(multi.join("notes.txt")).await?,
            "Keep this"
        );
        assert_eq!(
            crate::view_sources::split_for_conversion(content)
                .map_err(laravel::Error::msg)?
                .1,
            crate::view_sources::split_for_conversion(&tokio::fs::read_to_string(&single).await?)
                .map_err(laravel::Error::msg)?
                .1
        );

        app.command("oxwire:make examples::demo --mfc --js --css --emoji=false")
            .await
            .assert_successful();
        assert!(root.join("demo/demo.js").is_file() && root.join("demo/demo.css").is_file());
        app.command("oxwire:layout").await.assert_successful();
        assert!(root.join("layouts/shell.blade.html").is_file());

        app.command("oxwire:stubs").await.assert_successful();
        let stubs = directory.0.join("stubs/oxwire");
        tokio::fs::write(
            stubs.join("feature.rs"),
            "pub struct __TYPE__;
",
        )
        .await?;
        app.command("oxwire:attribute AuditTrait")
            .await
            .assert_successful();
        let feature = directory.0.join("src/features/audit_trait.rs");
        assert_eq!(
            tokio::fs::read_to_string(&feature).await?,
            "pub struct AuditTrait;
"
        );
        app.command("oxwire:attribute AuditTrait").await.assert_failed();
        app.command("oxwire:attribute AuditTrait --force")
            .await
            .assert_successful();

        app.command("oxwire:publish").await.assert_successful();
        let config = directory.0.join("config/oxwire.rs");
        assert_eq!(tokio::fs::read_to_string(&config).await?, scaffold::CONFIG);
        assert!(
            directory
                .0
                .join("resources/views/vendor/oxwire-pagination/tailwind.blade.html")
                .is_file()
        );
        tokio::fs::write(&config, "// Customized").await?;
        app.command("oxwire:config").await.assert_failed();
        assert_eq!(tokio::fs::read_to_string(&config).await?, "// Customized");
        app.command("oxwire:publish --config --force")
            .await
            .assert_successful();
        assert_ne!(tokio::fs::read_to_string(config).await?, "// Customized");
        Ok(())
    }

    struct TestDirectory(PathBuf);

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tempfile_path() -> TestDirectory {
        TestDirectory(std::env::temp_dir().join(format!("oxwire-console-{}", laravel::str::random(32))))
    }

    #[tokio::test]
    async fn scaffolds_and_converts_without_overwriting_other_files() -> Result<()> {
        struct Directory(PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let base =
            Directory(std::env::temp_dir().join(format!("oxwire-console-{}", laravel::str::random(32))));
        let config_path = base.0.clone();
        let app = Application::configure()
            .replace_env(Env::default())
            .with_env("APP_ENV", "testing")
            .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
            .with_config(move |config, _| config.app.base_path.clone_from(&config_path))
            .with_providers(|providers| {
                providers.add(crate::OxwireServiceProvider::default());
            })
            .create();

        app.command("oxwire:publish-pagination").await.assert_successful();
        let published = base.0.join("resources/views/vendor/oxwire-pagination");
        for name in ["tailwind", "simple-tailwind", "bootstrap", "simple-bootstrap"] {
            assert!(published.join(format!("{name}.blade.html")).is_file());
        }
        let edited = published.join("simple-bootstrap.blade.html");
        tokio::fs::write(&edited, "Customized").await?;
        app.command("oxwire:publish-pagination").await.assert_failed();
        assert_eq!(tokio::fs::read_to_string(edited).await?, "Customized");

        #[cfg(unix)]
        {
            app.command("oxwire:publish-assets").await.assert_successful();
            app.command("oxwire:publish-assets").await.assert_successful();
            let static_dir = base.0.join("public/vendor/oxwire");
            for (name, bytes) in crate::assets::published_files() {
                assert_eq!(tokio::fs::read(static_dir.join(name)).await?, bytes);
            }
            use sha2::{Digest as _, Sha384};
            let native: std::collections::BTreeMap<String, String> = serde_json::from_str(include_str!(
                "../../../conformance/native/page-effects/published.json"
            ))?;
            for (name, expected) in native {
                let bytes = tokio::fs::read(static_dir.join(&name)).await?;
                assert_eq!(format!("{:x}", Sha384::digest(bytes)), expected, "{name}");
            }
            let stale = static_dir.join("livewire.min.js");
            tokio::fs::write(&stale, "stale").await?;
            app.command("oxwire:publish-assets").await.assert_failed();
            assert_eq!(tokio::fs::read(&stale).await?, b"stale");
            app.command("oxwire:publish-assets --force")
                .await
                .assert_successful();
            assert_eq!(
                tokio::fs::read(&stale).await?,
                include_bytes!("../assets/livewire/livewire.min.js")
            );
        }

        app.command("oxwire:stubs").await.assert_successful();
        app.command("oxwire:layout dashboard").await.assert_successful();
        app.command("oxwire:form signup").await.assert_successful();
        let template = "<div>Custom</div>\n";
        tokio::fs::write(base.0.join("stubs/oxwire/view.blade.html"), template).await?;
        app.command("make:oxwire status-card --class --test")
            .await
            .assert_successful();
        let source = base.0.join("src/components/status_card.rs");
        let view = base.0.join("resources/views/livewire/status-card.blade.html");
        let original = tokio::fs::read_to_string(&source).await?;
        assert!(original.contains("template_file = "));
        assert_eq!(tokio::fs::read_to_string(&view).await?, template);
        assert!(base.0.join("tests/status_card.rs").is_file());
        assert!(base.0.join("src/forms/signup.rs").is_file());
        assert!(
            base.0
                .join("resources/views/layouts/dashboard.blade.html")
                .is_file()
        );
        app.command("oxwire:make status-card").await.assert_failed();
        app.command("oxwire:make ../outside").await.assert_failed();
        app.command("oxwire:convert status-card --to inline")
            .await
            .assert_successful();
        assert!(!view.exists());
        assert!(tokio::fs::read_to_string(&source).await?.contains("template = "));
        app.command("oxwire:convert status-card --to separate")
            .await
            .assert_successful();
        assert_eq!(tokio::fs::read_to_string(&source).await?, original);
        assert_eq!(tokio::fs::read_to_string(&view).await?, template);
        Ok(())
    }
}
