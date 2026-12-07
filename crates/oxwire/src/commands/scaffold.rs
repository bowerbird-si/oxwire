use std::path::{Component, Path, PathBuf};

use laravel::console::{Commands, Console, clap};

use super::{Convert, LAYOUT, Name, PublishAssets, VIEW, base, generate, stub, write_new};
use crate::{MakeFormat, OxwireConfig, Result};

const COMPONENT: &str = r#"use oxwire::prelude::*;

#[oxwire::component(name = __NAME__, __TEMPLATE__)]
#[derive(Default, Serialize, Deserialize)]
pub struct __TYPE__ {
    pub title: ::std::string::String,
}
"#;
const STATIC_VIEW: &str = "<div>Example component</div>\n";
const FORM: &str = r#"use oxwire::prelude::*;

#[derive(Default, Serialize, Deserialize, Wire, oxwire::Rules)]
pub struct __TYPE__ {
    #[rules(required)]
    pub title: ::std::string::String,
}
"#;
const FEATURE: &str = r#"#[derive(Default)]
pub struct __TYPE__;

impl<T> oxwire::Feature<T> for __TYPE__ {
    fn hook(&self, _component: &mut T, _step: oxwire::Lifecycle<'_>, _cx: &mut oxwire::Cx) -> oxwire::Result<()> {
        Ok(())
    }
}
"#;
const CLASS_TEST: &str = r#"#[path = __SOURCE__]
mod component;

#[test]
fn is_registered() {
    assert_eq!(<component::__TYPE__ as oxwire::Component>::NAME, __NAME__);
}
"#;
const VIEW_TEST: &str = r#"use std::path::Path;

#[test]
fn has_component_view() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"));
    let candidates: &[&str] = __VIEWS__;
    assert!(candidates.iter().any(|path| app.join(path).is_file()), "view for {}", __NAME__);
}
"#;
const JS: &str = "// Component-local JavaScript.\n";
const CSS: &str = "/* Component-local styles. */\n";
const STUBS: &[(&str, &str)] = &[
    ("component.rs", COMPONENT),
    ("view.blade.html", VIEW),
    ("sfc.blade.html", STATIC_VIEW),
    ("mfc.blade.html", STATIC_VIEW),
    ("component-test.rs", CLASS_TEST),
    ("view-test.rs", VIEW_TEST),
    ("component.js", JS),
    ("component.css", CSS),
    ("feature.rs", FEATURE),
    ("form.rs", FORM),
    ("layout.blade.html", LAYOUT),
];

pub(super) fn register(commands: &mut Commands) {
    commands.add::<Make>();
    commands.add::<Convert>();
    commands.add::<Form>();
    commands.add::<Attribute>();
    commands.add::<Layout>();
    commands.add::<Stubs>();
    commands.add::<Config>();
    commands.add::<Publish>();
}

pub(super) struct ComponentName {
    pub(super) public: String,
    pub(super) leaf: Name,
    namespace: Option<String>,
    parents: Vec<String>,
}

impl ComponentName {
    pub(super) fn parse(input: &str) -> Result<Self> {
        use heck::ToKebabCase as _;
        let input = input.replace(['/', '\\'], ".");
        let normalize = |part: &str| {
            if part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return Err(laravel::Error::msg("invalid component name segment"));
            }
            Name::parse(&part.to_kebab_case())
        };
        let (namespace, local) = match input.split_once("::") {
            Some((namespace, local)) => (Some(normalize(namespace)?.slug), local),
            None => (None, input.as_str()),
        };
        let mut parts = local.split('.').map(normalize).collect::<Result<Vec<_>>>()?;
        let leaf = parts
            .pop()
            .ok_or_else(|| laravel::Error::msg("component name required"))?;
        let parents = parts.into_iter().map(|name| name.slug).collect::<Vec<_>>();
        let mut public = parents
            .iter()
            .map(String::as_str)
            .chain([leaf.slug.as_str()])
            .collect::<Vec<_>>()
            .join(".");
        if let Some(namespace) = &namespace {
            public = format!("{namespace}::{public}");
        }
        crate::finder::normalize(&public).ok_or_else(|| laravel::Error::msg("invalid component name"))?;
        Ok(Self {
            public,
            leaf,
            namespace,
            parents,
        })
    }

    fn class_dir(&self, base: &Path, root: &Path) -> PathBuf {
        let mut dir = base.join(root);
        dir.extend(
            self.namespace
                .iter()
                .chain(&self.parents)
                .map(|name| name.replace('-', "_")),
        );
        dir
    }

    pub(super) fn class_source(&self, base: &Path, config: &OxwireConfig) -> PathBuf {
        self.class_dir(base, &config.class_path)
            .join(format!("{}.rs", self.leaf.module))
    }

    pub(super) fn class_view(&self, base: &Path, config: &OxwireConfig) -> PathBuf {
        self.class_dir(base, &config.class_view_path)
            .join(format!("{}.blade.html", self.leaf.slug))
    }

    fn roots<'a>(&self, config: &'a OxwireConfig) -> Result<&'a [PathBuf]> {
        match &self.namespace {
            None => Ok(&config.component_locations),
            Some(namespace) => config
                .component_namespaces
                .get(namespace)
                .map(std::slice::from_ref)
                .ok_or_else(|| laravel::Error::msg(format!("unknown component namespace: {namespace}"))),
        }
    }

    fn shapes(&self, base: &Path, config: &OxwireConfig) -> Result<Vec<ViewPaths>> {
        let mut paths = Vec::new();
        for root in self.roots(config)? {
            let mut parent = base.join(root);
            parent.extend(&self.parents);
            for prefix in ["⚡", "⚡\u{fe0e}", "⚡\u{fe0f}", ""] {
                paths.push(ViewPaths::new(&parent, &self.leaf.slug, prefix));
            }
        }
        Ok(paths)
    }

    fn test_path(&self, base: &Path) -> PathBuf {
        // Cargo discovers only top-level integration tests. Hex-encode the
        // full hierarchical name to keep those tests distinct from flat names.
        let module = if self.namespace.is_none() && self.parents.is_empty() {
            self.leaf.module.clone()
        } else {
            use std::fmt::Write as _;
            self.public.bytes().fold("oxwire__".to_owned(), |mut acc, byte| {
                let _ = write!(acc, "{byte:02x}");
                acc
            })
        };
        base.join("tests").join(format!("{module}.rs"))
    }
}

struct ViewPaths {
    stem: String,
    decorated: PathBuf,
}

impl ViewPaths {
    fn new(parent: &Path, stem: &str, prefix: &str) -> Self {
        Self {
            stem: stem.to_owned(),
            decorated: parent.join(format!("{prefix}{stem}")),
        }
    }
    fn single(&self, suffix: &str) -> PathBuf {
        self.decorated.with_extension(suffix)
    }
    fn multi(&self, suffix: &str) -> PathBuf {
        self.decorated.join(format!("{}.{suffix}", self.stem))
    }
    fn exists(&self) -> bool {
        present(&self.single("blade.html")) || present(&self.multi("blade.html"))
    }
}

fn present(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

pub(super) fn relative_string(base: &Path, path: &Path) -> Result<String> {
    path.strip_prefix(base)
        .ok()
        .filter(|path| path.components().all(|part| matches!(part, Component::Normal(_))))
        .and_then(Path::to_str)
        .map(|path| path.replace(std::path::MAIN_SEPARATOR, "/"))
        .ok_or_else(|| laravel::Error::msg(format!("expected a path inside the project: {}", path.display())))
}

// Do not follow symlinked descendants of the selected project or source root.
pub(super) fn check_path(path: &Path) -> Result<()> {
    for parent in path.ancestors() {
        match parent.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => {
                return Err(laravel::Error::msg(format!(
                    "symlink destination: {}",
                    parent.display()
                )));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    if path.components().any(|part| matches!(part, Component::ParentDir)) {
        return Err(laravel::Error::msg("parent traversal in scaffold path"));
    }
    Ok(())
}

pub(super) async fn write_files(
    files: Vec<(PathBuf, String)>,
    force: bool,
    console: &mut Console,
) -> Result<()> {
    for (path, _) in &files {
        check_path(path)?;
        if path.exists() && !path.is_file() {
            return Err(laravel::Error::msg(format!(
                "not a regular file: {}",
                path.display()
            )));
        }
    }
    if !force {
        return generate(files, console).await;
    }
    for (path, contents) in files {
        let stage = path.with_extension(format!("oxwire-{}", laravel::str::random(32)));
        write_new(&stage, contents.as_bytes()).await?;
        if let Err(error) = tokio::fs::rename(&stage, &path).await {
            let _ = tokio::fs::remove_file(stage).await;
            return Err(error.into());
        }
        console.info(format!("Published {}", path.display()));
    }
    Ok(())
}

async fn class_test(base: &Path, name: &ComponentName, source: &Path) -> Result<(PathBuf, String)> {
    let relative = format!("../{}", relative_string(base, source)?);
    let code = stub(base, "component-test.rs", CLASS_TEST)
        .await?
        .replace("__TYPE__", &name.leaf.type_name)
        .replace("__NAME__", &format!("{:?}", name.public))
        .replace("__SOURCE__", &format!("{relative:?}"));
    Ok((name.test_path(base), code))
}

async fn view_test(base: &Path, name: &ComponentName, paths: &[ViewPaths]) -> Result<(PathBuf, String)> {
    let candidates = paths
        .iter()
        .flat_map(|shape| [shape.single("blade.html"), shape.multi("blade.html")])
        .collect::<Vec<_>>();
    let candidates = candidates
        .iter()
        .map(|path| relative_string(base, path))
        .collect::<Result<Vec<_>>>()?;
    let code = stub(base, "view-test.rs", VIEW_TEST)
        .await?
        .replace("__NAME__", &format!("{:?}", name.public))
        .replace("__VIEWS__", &format!("&{candidates:?}"));
    Ok((name.test_path(base), code))
}

/// Generate a component in the configured format.
#[derive(clap::Parser)]
#[command(name = "make:oxwire", visible_alias = "oxwire:make")]
struct Make {
    name: Option<String>,
    #[arg(long = "type", value_enum)]
    kind: Option<MakeFormat>,
    #[arg(long, conflicts_with_all = ["mfc", "sfc", "inline", "kind"])]
    class: bool,
    #[arg(long, conflicts_with_all = ["sfc", "inline", "kind"])]
    mfc: bool,
    #[arg(long, conflicts_with_all = ["inline", "kind"])]
    sfc: bool,
    /// Embed the template in a Rust component (native convenience).
    #[arg(long, conflicts_with = "kind")]
    inline: bool,
    /// Override the configured lightning prefix, e.g. --emoji=false.
    #[arg(long)]
    emoji: Option<bool>,
    #[arg(long)]
    js: bool,
    #[arg(long)]
    css: bool,
    #[arg(long)]
    test: bool,
}

#[laravel::console::command]
impl Make {
    async fn handle(self, console: &mut Console) -> Result<()> {
        let name = match self.name {
            Some(ref name) => ComponentName::parse(name)?,
            None => ComponentName::parse(&console.ask("What should the component be named?").await?)?,
        };
        let base = base();
        let app_config = laravel::config();
        let config = app_config.section::<OxwireConfig>();
        let options = &config.make_command;
        let kind = if self.class || self.inline {
            MakeFormat::Class
        } else if self.mfc {
            MakeFormat::Mfc
        } else if self.sfc {
            MakeFormat::Sfc
        } else {
            self.kind.unwrap_or(options.kind)
        };
        let shapes = name.shapes(&base, config)?;
        let source = name.class_source(&base, config);
        let has_class = present(&source);
        let registered = inventory::iter::<crate::component::Registration>
            .into_iter()
            .any(|entry| entry.name == name.public)
            || config.component_aliases.contains_key(&name.public);
        let has_view = shapes.iter().any(ViewPaths::exists);
        if has_class || registered || has_view {
            if self.test && has_class {
                return write_files(vec![class_test(&base, &name, &source).await?], false, console).await;
            }
            if self.test && has_view && !registered {
                return write_files(vec![view_test(&base, &name, &shapes).await?], false, console).await;
            }
            return Err(laravel::Error::msg(
                "component already exists; use oxwire:convert to change formats",
            ));
        }
        let mut files = Vec::new();
        if kind == MakeFormat::Class {
            let view = name.class_view(&base, config);
            let template = stub(&base, "view.blade.html", VIEW).await?;
            let arg = if self.inline {
                format!("template = {template:?}")
            } else {
                let relative = relative_string(&base, &view)?;
                files.push((view, template));
                format!("template_file = {relative:?}")
            };
            let code = stub(&base, "component.rs", COMPONENT)
                .await?
                .replace("__TYPE__", &name.leaf.type_name)
                .replace("__NAME__", &format!("{:?}", name.public))
                .replace("__TEMPLATE__", &arg);
            if self.test || options.with.test {
                files.push(class_test(&base, &name, &source).await?);
            }
            files.push((source, code));
        } else {
            let root = name
                .roots(config)?
                .first()
                .ok_or_else(|| laravel::Error::msg("no component location configured"))?;
            let mut parent = base.join(root);
            parent.extend(&name.parents);
            let prefix = if self.emoji.unwrap_or(options.emoji) {
                "⚡"
            } else {
                ""
            };
            let path = ViewPaths::new(&parent, &name.leaf.slug, prefix);
            if kind == MakeFormat::Mfc {
                files.push((
                    path.multi("blade.html"),
                    stub(&base, "mfc.blade.html", STATIC_VIEW).await?,
                ));
                if self.js || options.with.js {
                    files.push((path.multi("js"), stub(&base, "component.js", JS).await?));
                }
                if self.css || options.with.css {
                    files.push((path.multi("css"), stub(&base, "component.css", CSS).await?));
                }
            } else {
                files.push((
                    path.single("blade.html"),
                    stub(&base, "sfc.blade.html", STATIC_VIEW).await?,
                ));
            }
            if self.test || options.with.test {
                files.push(view_test(&base, &name, &shapes).await?);
            }
        }
        write_files(files, false, console).await
    }
}

pub(super) async fn convert(command: Convert, console: &mut Console) -> Result<()> {
    let name = ComponentName::parse(&command.name)?;
    let base = base();
    let app_config = laravel::config();
    let config = app_config.section::<OxwireConfig>();
    if present(&name.class_source(&base, config))
        || inventory::iter::<crate::component::Registration>
            .into_iter()
            .any(|entry| entry.name == name.public)
    {
        return Err(laravel::Error::msg(
            "compiled Rust components cannot be converted to view-first sources",
        ));
    }
    let shapes = name.shapes(&base, config)?;
    let mut existing = shapes.iter().flat_map(|shape| {
        [shape.single("blade.html"), shape.multi("blade.html")]
            .into_iter()
            .enumerate()
            .filter(|(_, file)| present(file))
            .map(move |(kind, path)| (shape, kind == 0, path))
    });
    let (source, single, view) = existing
        .next()
        .ok_or_else(|| laravel::Error::msg("component source not found"))?;
    if existing.next().is_some() {
        return Err(laravel::Error::msg(
            "ambiguous component sources; resolve duplicates before conversion",
        ));
    }
    if (single && command.sfc) || (!single && command.mfc) {
        return Err(laravel::Error::msg("component is already in the target format"));
    }
    check_path(&view)?;
    let destination = source
        .decorated
        .parent()
        .ok_or_else(|| laravel::Error::msg("missing component directory"))?;
    let target = command.emoji.map_or_else(
        || ViewPaths {
            stem: source.stem.clone(),
            decorated: source.decorated.clone(),
        },
        |emoji| ViewPaths::new(destination, &source.stem, if emoji { "⚡" } else { "" }),
    );
    let mut contents = tokio::fs::read_to_string(&view).await?;
    let mut files = Vec::new();
    let mut remove = vec![view];
    let extensions = ["js", "css", "global.css"];
    let tags = [("script", ""), ("style", ""), ("style", " global")];
    if single {
        let (body, modules) =
            crate::view_sources::split_for_conversion(&contents).map_err(laravel::Error::msg)?;
        files.push((target.multi("blade.html"), body));
        for (extension, module) in extensions.into_iter().zip(modules) {
            if let Some(module) = module {
                files.push((target.multi(extension), module));
            }
        }
    } else {
        let (_, embedded) =
            crate::view_sources::split_for_conversion(&contents).map_err(laravel::Error::msg)?;
        if embedded.iter().any(Option::is_some) {
            return Err(laravel::Error::msg(
                "multi-file view already contains source-level modules",
            ));
        }
        for (extension, (tag, attrs)) in extensions.into_iter().zip(tags) {
            let path = source.multi(extension);
            if present(&path) {
                check_path(&path)?;
                let body = tokio::fs::read_to_string(&path).await?;
                if body.to_ascii_lowercase().contains(&format!("</{tag}>")) {
                    return Err(laravel::Error::msg(format!(
                        "cannot inline a literal closing {tag} tag"
                    )));
                }
                contents.push_str(&format!("\n<{tag}{attrs}>\n{body}\n</{tag}>\n"));
                remove.push(path);
            }
        }
        // Confirm that the runtime would recognize each appended module.
        let (_, modules) =
            crate::view_sources::split_for_conversion(&contents).map_err(laravel::Error::msg)?;
        if modules.iter().flatten().count() != remove.len() - 1 {
            return Err(laravel::Error::msg(
                "view contains ambiguous inline component modules",
            ));
        }
        files.push((target.single("blade.html"), contents));
    }
    let previous_test = if single {
        source.single("test.rs")
    } else {
        source.multi("test.rs")
    };
    if present(&previous_test) {
        check_path(&previous_test)?;
        let test = tokio::fs::read_to_string(&previous_test).await?;
        let path = if single {
            target.multi("test.rs")
        } else {
            target.single("test.rs")
        };
        files.push((path, test));
        remove.push(previous_test);
    } else if command.test && !present(&name.test_path(&base)) {
        files.push(view_test(&base, &name, &shapes).await?);
    }
    write_files(files, false, console).await?;
    for path in remove {
        tokio::fs::remove_file(path).await?;
    }
    if !single {
        // Leave unrecognized files in place rather than deleting user work.
        let _ = tokio::fs::remove_dir(&source.decorated).await;
    }
    Ok(())
}

async fn rust_item(
    name: &str,
    directory: &str,
    template: (&str, &str),
    force: bool,
    console: &mut Console,
) -> Result<()> {
    let name = ComponentName::parse(name)?;
    let base = base();
    let path = name
        .class_dir(&base, Path::new(directory))
        .join(format!("{}.rs", name.leaf.module));
    let source = stub(&base, template.0, template.1)
        .await?
        .replace("__TYPE__", &name.leaf.type_name);
    write_files(vec![(path, source)], force, console).await
}

/// Generate a component form with an example validation rule.
#[derive(clap::Parser)]
#[command(name = "oxwire:form")]
struct Form {
    name: String,
    #[arg(long)]
    force: bool,
}

#[laravel::console::command]
impl Form {
    async fn handle(self, console: &mut Console) -> Result<()> {
        rust_item(&self.name, "src/forms", ("form.rs", FORM), self.force, console).await
    }
}

/// Generate a reusable native component feature.
#[derive(clap::Parser)]
#[command(name = "oxwire:attribute")]
struct Attribute {
    name: String,
    #[arg(long)]
    force: bool,
}

#[laravel::console::command]
impl Attribute {
    async fn handle(self, console: &mut Console) -> Result<()> {
        rust_item(
            &self.name,
            "src/features",
            ("feature.rs", FEATURE),
            self.force,
            console,
        )
        .await
    }
}

/// Generate the configured Blade layout for page components.
#[derive(clap::Parser)]
#[command(name = "oxwire:layout")]
struct Layout {
    name: Option<String>,
    #[arg(long)]
    force: bool,
    #[arg(long)]
    stub: Option<String>,
}

#[laravel::console::command]
impl Layout {
    async fn handle(self, console: &mut Console) -> Result<()> {
        let base = base();
        let app_config = laravel::config();
        let config = app_config.section::<OxwireConfig>();
        let layout = match self.name {
            Some(name) if !name.contains("::") => format!("layouts::{name}"),
            Some(name) => name,
            None => config.component_layout.clone(),
        };
        let name = ComponentName::parse(&layout)?;
        let mut dir = match name.namespace.as_deref() {
            Some(namespace) => config.component_namespaces.get(namespace).map_or_else(
                || base.join("resources/views").join(namespace),
                |root| base.join(root),
            ),
            None => base.join("resources/views"),
        };
        dir.extend(&name.parents);
        let path = dir.join(format!("{}.blade.html", name.leaf.slug));
        let layout_stub = match self.stub {
            Some(stub) => {
                let stub_path = Path::new(&stub);
                if !stub_path
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
                {
                    return Err(laravel::Error::msg("stub must be a relative subdirectory"));
                }
                let path = base
                    .join("stubs/oxwire")
                    .join(stub_path)
                    .join("layout.blade.html");
                check_path(&path)?;
                tokio::fs::read_to_string(path).await?
            }
            None => stub(&base, "layout.blade.html", LAYOUT).await?,
        };
        write_files(vec![(path, layout_stub)], self.force, console).await
    }
}

/// Export the customizable generator templates.
#[derive(clap::Parser)]
#[command(name = "oxwire:stubs")]
struct Stubs {
    #[arg(long)]
    force: bool,
}

#[laravel::console::command]
impl Stubs {
    async fn handle(self, console: &mut Console) -> Result<()> {
        let dir = base().join("stubs/oxwire");
        write_files(
            STUBS
                .iter()
                .map(|(name, source)| (dir.join(name), (*source).into()))
                .collect(),
            self.force,
            console,
        )
        .await
    }
}

const CONFIG: &str = r#"//! Application overrides for Oxwire. Unspecified fields keep their package defaults.

use oxwire::{MakeCommand, MakeFormat, MakeWith, OxwireConfig};

#[laravel::config::section]
fn oxwire(env: &laravel::config::Env) -> OxwireConfig {
    OxwireConfig {
        make_command: MakeCommand {
            kind: MakeFormat::Sfc,
            emoji: true,
            with: MakeWith { js: false, css: false, test: false },
        },
        ..OxwireConfig::from_env(env)
    }
}
"#;

/// Publish a native configuration section.
#[derive(clap::Parser)]
#[command(name = "oxwire:config")]
struct Config {
    #[arg(long)]
    force: bool,
}

#[laravel::console::command]
impl Config {
    async fn handle(self, console: &mut Console) -> Result<()> {
        write_files(
            vec![(base().join("config/oxwire.rs"), CONFIG.into())],
            self.force,
            console,
        )
        .await
    }
}

/// Publish config and pagination views by default, or select a specific group.
#[derive(clap::Parser)]
#[command(name = "oxwire:publish")]
struct Publish {
    #[arg(long)]
    assets: bool,
    #[arg(long)]
    config: bool,
    #[arg(long)]
    pagination: bool,
    #[arg(long)]
    force: bool,
}

#[laravel::console::command]
impl Publish {
    async fn handle(self, console: &mut Console) -> Result<()> {
        if self.assets {
            return PublishAssets { force: self.force }.handle(console).await;
        }
        if self.config {
            return Config { force: self.force }.handle(console).await;
        }
        let mut files = super::pagination_files();
        if !self.pagination {
            files.push((base().join("config/oxwire.rs"), CONFIG.into()));
        }
        write_files(files, self.force, console).await
    }
}
