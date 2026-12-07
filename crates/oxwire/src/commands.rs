use std::path::{Path, PathBuf};

use laravel::console::{Commands, Console, clap};

use crate::Result;

const VIEW: &str = "<div>\n    {{ title }}\n</div>\n";
const LAYOUT: &str = "<!doctype html>\n<html lang=\"en\">\n<head>\n    <meta charset=\"utf-8\">\n    <title>Application</title>\n    @oxwireStyles\n</head>\n<body>\n    {!! slot !!}\n    @oxwireScripts\n</body>\n</html>\n";

pub(crate) fn register(commands: &mut Commands) {
    commands.add::<Make>();
    commands.add::<Form>();
    commands.add::<Layout>();
    commands.add::<Stubs>();
    commands.add::<Convert>();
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

    fn component_file(&self) -> String {
        format!("src/components/{}.rs", self.module)
    }

    fn view_file(&self) -> String {
        format!("resources/views/oxwire/{}.blade.html", self.slug)
    }
}

fn base() -> PathBuf {
    laravel::config().app.base_path.clone()
}

fn generated_attribute(name: &Name, template: &str) -> String {
    format!("#[oxwire::component(name = {:?}, {template})]", name.slug)
}

async fn stub(base: &Path, name: &str, fallback: &str) -> Result<String> {
    match tokio::fs::read_to_string(base.join("stubs/oxwire").join(name)).await {
        Ok(contents) => Ok(contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(fallback.to_owned()),
        Err(error) => Err(error.into()),
    }
}

fn component(name: &Name, template: &str) -> String {
    format!(
        "use oxwire::prelude::*;\n\n{}\n#[derive(Default, Serialize, Deserialize)]\npub struct {} {{\n    pub title: String,\n}}\n",
        generated_attribute(name, template),
        name.type_name,
    )
}

fn test(name: &Name) -> String {
    format!(
        "#[path = \"../{}\"]\nmod component;\n\n#[test]\nfn is_registered() {{\n    assert_eq!(<component::{} as oxwire::Component>::NAME, {:?});\n}}\n",
        name.component_file(),
        name.type_name,
        name.slug,
    )
}

async fn write_new(path: &Path, contents: &[u8]) -> Result<()> {
    use tokio::io::AsyncWriteExt as _;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut file = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .await?;
    file.write_all(contents).await?;
    Ok(())
}

async fn generate(files: Vec<(PathBuf, String)>, console: &mut Console) -> Result<()> {
    for (path, _) in &files {
        if tokio::fs::symlink_metadata(path).await.is_ok() {
            return Err(laravel::Error::msg(format!("already exists: {}", path.display())));
        }
    }
    let mut created = Vec::new();
    for (path, contents) in files {
        if let Err(error) = write_new(&path, contents.as_bytes()).await {
            for file in created {
                let _ = tokio::fs::remove_file(file).await;
            }
            return Err(error);
        }
        console.info(format!("Created {}", path.display()));
        created.push(path);
    }
    Ok(())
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
            let paths = tokio::task::spawn_blocking(move || {
                let files = crate::assets::published_files();
                publish_assets::publish(&root, Path::new("vendor/oxwire"), files, self.force)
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

#[cfg(unix)]
mod publish_assets {
    use std::{
        fs::{File, create_dir_all},
        io::{self, Read as _, Write as _},
        path::{Component, Path, PathBuf},
    };

    use rustix::fs::{
        AtFlags, FileType, Mode, OFlags, fstat, linkat, mkdirat, open, openat, renameat, unlinkat,
    };
    use rustix::io::Errno;

    use crate::Result;

    const DIR: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    pub(super) fn publish<'a>(
        root: &Path,
        relative: &Path,
        files: impl IntoIterator<Item = (&'a str, &'a [u8])>,
        force: bool,
    ) -> Result<Vec<PathBuf>> {
        // The configured public root is trusted. Nothing below it can redirect
        // us through a symlink, including after a directory was just created.
        let files = files.into_iter().collect::<Vec<_>>();
        if !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
            || files.iter().any(|(name, _)| {
                let mut parts = Path::new(name).components();
                !matches!(parts.next(), Some(Component::Normal(part)) if part == *name)
                    || parts.next().is_some()
            })
        {
            return Err(laravel::Error::msg("invalid relative asset destination"));
        }
        create_dir_all(root)?;
        let root = root.canonicalize()?;
        let mut dir = open(&root, DIR, Mode::empty()).map_err(io::Error::from)?;
        for part in relative.components() {
            match mkdirat(&dir, part.as_os_str(), Mode::from_bits_truncate(0o777)) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(error) => return Err(io::Error::from(error).into()),
            }
            dir = openat(&dir, part.as_os_str(), DIR, Mode::empty()).map_err(io::Error::from)?;
        }

        let mut changes = Vec::new();
        for (name, bytes) in files {
            let path = root.join(relative).join(name);
            match openat(
                &dir,
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Ok(fd) => {
                    let stat = fstat(&fd).map_err(io::Error::from)?;
                    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
                        return Err(laravel::Error::msg(format!(
                            "not a regular file: {}",
                            path.display()
                        )));
                    }
                    let mut current = Vec::new();
                    File::from(fd)
                        .take(bytes.len() as u64 + 1)
                        .read_to_end(&mut current)?;
                    if current == bytes {
                        continue;
                    }
                    if !force {
                        return Err(laravel::Error::msg(format!(
                            "{} differs; republish with --force",
                            path.display()
                        )));
                    }
                    changes.push((name, path, bytes, true));
                }
                Err(Errno::NOENT) => changes.push((name, path, bytes, false)),
                Err(error) => return Err(io::Error::from(error).into()),
            }
        }

        let mut published = Vec::with_capacity(changes.len());
        for (name, path, bytes, replace) in changes {
            let stage = format!(".oxwire-publish-{}", crate::page::random_id(20));
            let fd = openat(
                &dir,
                &stage,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_bits_truncate(0o666),
            )
            .map_err(io::Error::from)?;
            let result = File::from(fd).write_all(bytes).and_then(|()| {
                if replace {
                    // Rename replaces the directory entry, not its target.
                    renameat(&dir, &stage, &dir, name)
                } else {
                    // Install atomically without overwriting a concurrent publisher.
                    linkat(&dir, &stage, &dir, name, AtFlags::empty())
                }
                .map_err(io::Error::from)
            });
            if !replace || result.is_err() {
                let cleanup = unlinkat(&dir, &stage, AtFlags::empty());
                result?;
                cleanup.map_err(io::Error::from)?;
            } else {
                result?;
            }
            published.push(path);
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
        generate(
            files
                .into_iter()
                .map(|(name, content)| (directory.join(name), content.into()))
                .collect(),
            console,
        )
        .await
    }
}

/// Generate an Oxwire component, its view, and a test.
#[derive(clap::Parser)]
#[command(name = "oxwire:make")]
struct Make {
    name: String,
    /// Put the Blade template in the Rust attribute.
    #[arg(long)]
    inline: bool,
}

#[laravel::console::command]
impl Make {
    async fn handle(self, console: &mut Console) -> Result<()> {
        let name = Name::parse(&self.name)?;
        let base = base();
        let view = name.view_file();
        let template = stub(&base, "view.blade.html", VIEW).await?;
        let arg = if self.inline {
            format!("template = {template:?}")
        } else {
            format!("template_file = {view:?}")
        };
        let mut files = vec![
            (base.join(name.component_file()), component(&name, &arg)),
            (base.join(format!("tests/{}.rs", name.module)), test(&name)),
        ];
        if !self.inline {
            files.push((base.join(view), template));
        }
        generate(files, console).await
    }
}

/// Generate a component form with an example validation rule.
#[derive(clap::Parser)]
#[command(name = "oxwire:form")]
struct Form {
    name: String,
}

#[laravel::console::command]
impl Form {
    async fn handle(self, console: &mut Console) -> Result<()> {
        let name = Name::parse(&self.name)?;
        let source = format!(
            "use oxwire::prelude::*;\n\n#[derive(Default, Serialize, Deserialize, Wire, oxwire::Rules)]\npub struct {} {{\n    #[rules(required)]\n    pub title: String,\n}}\n",
            name.type_name,
        );
        generate(
            vec![(base().join(format!("src/forms/{}.rs", name.module)), source)],
            console,
        )
        .await
    }
}

/// Generate the Blade layout for page components.
#[derive(clap::Parser)]
#[command(name = "oxwire:layout")]
struct Layout {
    #[arg(default_value = "app")]
    name: String,
}

#[laravel::console::command]
impl Layout {
    async fn handle(self, console: &mut Console) -> Result<()> {
        let name = Name::parse(&self.name)?;
        let base = base();
        let path = base.join(format!("resources/views/layouts/{}.blade.html", name.slug));
        let layout = stub(&base, "layout.blade.html", LAYOUT).await?;
        generate(vec![(path, layout)], console).await
    }
}

/// Export the view and layout scaffold templates.
#[derive(clap::Parser)]
#[command(name = "oxwire:stubs")]
struct Stubs;

#[laravel::console::command]
impl Stubs {
    async fn handle(self, console: &mut Console) -> Result<()> {
        let base = base().join("stubs/oxwire");
        generate(
            vec![
                (base.join("view.blade.html"), VIEW.into()),
                (base.join("layout.blade.html"), LAYOUT.into()),
            ],
            console,
        )
        .await
    }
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
    to: Format,
}

#[laravel::console::command]
impl Convert {
    async fn handle(self, console: &mut Console) -> Result<()> {
        let name = Name::parse(&self.name)?;
        let view = name.view_file();
        let base = base();
        let source_file = base.join(name.component_file());
        let source = tokio::fs::read_to_string(&source_file).await?;
        let view_file = base.join(&view);
        let argument = template_argument(&source, &name)?;
        let replacement = match (self.to, argument.inline) {
            (Format::Inline, false) if argument.value == view => {
                let template = tokio::fs::read_to_string(&view_file).await?;
                format!("template = {template:?}")
            }
            (Format::Separate, true) => {
                write_new(&view_file, argument.value.as_bytes()).await?;
                format!("template_file = {view:?}")
            }
            _ => {
                return Err(laravel::Error::msg(
                    "the component already uses this layout or has a custom file path",
                ));
            }
        };
        let mut next = source;
        next.replace_range(argument.range, &replacement);
        let scratch = source_file.with_extension(laravel::str::random(32));
        write_new(&scratch, next.as_bytes()).await?;
        if let Err(error) = tokio::fs::rename(&scratch, &source_file).await {
            let _ = tokio::fs::remove_file(&scratch).await;
            return Err(error.into());
        }
        if matches!(self.to, Format::Inline) {
            tokio::fs::remove_file(&view_file).await?;
        }
        console.info(format!("Converted {}", name.slug));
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
mod tests {
    use laravel::{Application, config::Env, testing::MakesConsoleRequests as _};

    use super::*;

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
            assert!(publish_assets::publish(&public, Path::new("vendor/oxwire"), files, force).is_err());
        }
        fs::remove_file(public.join("vendor"))?;
        fs::create_dir(public.join("vendor"))?;
        symlink(outside.join("oxwire"), public.join("vendor/oxwire"))?;
        for force in [false, true] {
            assert!(publish_assets::publish(&public, Path::new("vendor/oxwire"), files, force).is_err());
            assert!(publish_assets::publish(&public, Path::new("../outside/oxwire"), files, force).is_err());
            assert!(
                publish_assets::publish(
                    &public,
                    Path::new("vendor"),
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
        app.command("oxwire:make status-card").await.assert_successful();
        let source = base.0.join("src/components/status_card.rs");
        let view = base.0.join("resources/views/oxwire/status-card.blade.html");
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
