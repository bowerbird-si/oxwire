use std::path::{Component, Path, PathBuf};

use laravel::console::{Commands, Console, clap};

use super::project_fs::Entry;

use super::{Convert, LAYOUT, Name, Project, PublishAssets, VIEW, base, stub};
use crate::finder::{Catalogue, ViewKind};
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
        let normalized = crate::finder::normalize(input);
        let input = normalized.as_deref().unwrap_or(input).replace(['/', '\\'], ".");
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

    fn sources(&self, base: &Path, config: &OxwireConfig) -> Result<Vec<(PathBuf, ViewKind, usize)>> {
        Catalogue::source_paths(base, self.roots(config)?, self.namespace.as_deref(), &self.public)
            .map_err(laravel::Error::msg)
    }

    fn registered(&self, config: &OxwireConfig) -> bool {
        inventory::iter::<crate::component::Registration>
            .into_iter()
            .any(|entry| entry.name == self.public)
            || config
                .component_aliases
                .keys()
                .any(|alias| crate::finder::normalize(alias).as_deref() == Some(&self.public))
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

pub(super) fn write_files(files: Vec<(PathBuf, String)>, force: bool, console: &mut Console) -> Result<()> {
    write_project_files(&Project::open(&base())?, files, force, console)
}

fn write_project_files(
    project: &Project,
    files: Vec<(PathBuf, String)>,
    force: bool,
    console: &mut Console,
) -> Result<()> {
    write_entries(bind_files(project, files)?, force, console)
}

fn bind_files(project: &Project, files: Vec<(PathBuf, String)>) -> Result<Vec<(Entry, String)>> {
    files
        .into_iter()
        .map(|(path, contents)| Ok((project.entry(&path, true)?, contents)))
        .collect()
}

fn write_entries(plan: Vec<(Entry, String)>, force: bool, console: &mut Console) -> Result<()> {
    for (entry, _) in &plan {
        entry.check_write(force)?;
    }
    #[cfg(test)]
    super::project_fs::test_hook::before_install();

    let mut created = Vec::new();
    for (entry, contents) in plan {
        match entry.write(contents.as_bytes(), force) {
            Ok(snapshot) if !force => created.push(snapshot),
            Ok(_) => {}
            Err(error) => {
                for snapshot in created {
                    snapshot.rollback(console);
                }
                return Err(error);
            }
        }
        console.info(format!(
            "{} {}",
            if force { "Published" } else { "Created" },
            entry.path.display()
        ));
    }
    Ok(())
}

fn check_sidecars(view: &Entry, stem: &str, extensions: &[&str]) -> Result<()> {
    for extension in extensions {
        let sidecar = view.sibling(format!("{stem}.{extension}").into());
        if sidecar.kind()?.is_some() {
            return Err(laravel::Error::msg(format!(
                "destination sidecar already exists: {}",
                sidecar.path.display()
            )));
        }
    }
    Ok(())
}

fn class_test(
    project: &Project,
    base: &Path,
    name: &ComponentName,
    source: &Path,
) -> Result<(PathBuf, String)> {
    let relative = format!("../{}", relative_string(base, source)?);
    let code = stub(project, "component-test.rs", CLASS_TEST)?
        .replace("__TYPE__", &name.leaf.type_name)
        .replace("__NAME__", &format!("{:?}", name.public))
        .replace("__SOURCE__", &format!("{relative:?}"));
    Ok((name.test_path(base), code))
}

fn view_test(
    project: &Project,
    base: &Path,
    config: &OxwireConfig,
    name: &ComponentName,
    view: &Path,
) -> Result<(PathBuf, String)> {
    let mut candidates = vec![relative_string(base, view)?];
    // Include the direct targets for later format conversions.
    for root in name.roots(config)? {
        let mut parent = base.join(root);
        parent.extend(&name.parents);
        for prefix in crate::finder::DECORATORS {
            let shape = ViewPaths::new(&parent, &name.leaf.slug, prefix);
            for path in [shape.single("blade.html"), shape.multi("blade.html")] {
                if let Ok(path) = relative_string(base, &path)
                    && !candidates.contains(&path)
                {
                    candidates.push(path);
                }
            }
        }
    }
    let code = stub(project, "view-test.rs", VIEW_TEST)?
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
        let project = Project::open(&base)?;
        let sources = name.sources(&base, config)?;
        let source = name.class_source(&base, config);
        let has_class = present(&source);
        let registered = name.registered(config);
        if has_class || registered || !sources.is_empty() {
            if self.test && has_class {
                project.entry(&source, false)?.require_text()?;
                return write_project_files(
                    &project,
                    vec![class_test(&project, &base, &name, &source)?],
                    false,
                    console,
                );
            }
            if self.test
                && !registered
                && let Some((view, _, _)) = sources.first()
            {
                project.entry(view, false)?.require_text()?;
                return write_project_files(
                    &project,
                    vec![view_test(&project, &base, config, &name, view)?],
                    false,
                    console,
                );
            }
            return Err(laravel::Error::msg(
                "component already exists; use oxwire:convert to change formats",
            ));
        }
        let mut files = Vec::new();
        if kind == MakeFormat::Class {
            let view = name.class_view(&base, config);
            let template = stub(&project, "view.blade.html", VIEW)?;
            let arg = if self.inline {
                format!("template = {template:?}")
            } else {
                let relative = relative_string(&base, &view)?;
                files.push((view, template));
                format!("template_file = {relative:?}")
            };
            let code = stub(&project, "component.rs", COMPONENT)?
                .replace("__TYPE__", &name.leaf.type_name)
                .replace("__NAME__", &format!("{:?}", name.public))
                .replace("__TEMPLATE__", &arg);
            if self.test || options.with.test {
                files.push(class_test(&project, &base, &name, &source)?);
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
            let view = if kind == MakeFormat::Mfc {
                path.multi("blade.html")
            } else {
                path.single("blade.html")
            };
            if self.test || options.with.test {
                files.push(view_test(&project, &base, config, &name, &view)?);
            }
            let mut plan = bind_files(&project, files)?;
            if kind == MakeFormat::Mfc {
                let template = stub(&project, "mfc.blade.html", STATIC_VIEW)?;
                let mut modules = Vec::new();
                if self.js || options.with.js {
                    modules.push(("js", stub(&project, "component.js", JS)?));
                }
                if self.css || options.with.css {
                    modules.push(("css", stub(&project, "component.css", CSS)?));
                }
                let directory = project.entry(&path.decorated, true)?.open_directory(true)?;
                // A failed attempt can leave an empty directory. Reuse it,
                // but never adopt files left by the user or another command.
                directory.check_empty()?;
                let view = directory.child(format!("{}.blade.html", path.stem).into());
                for (extension, contents) in modules {
                    plan.push((
                        view.sibling(format!("{}.{extension}", path.stem).into()),
                        contents,
                    ));
                }
                plan.push((view, template));
            } else {
                let entry = project.entry(&view, true)?;
                let decorated = format!("{prefix}{}", path.stem);
                check_sidecars(&entry, &decorated, &["test.rs"])?;
                plan.push((entry, stub(&project, "sfc.blade.html", STATIC_VIEW)?));
            }
            return write_entries(plan, false, console);
        }
        write_project_files(&project, files, false, console)
    }
}

pub(super) fn convert(command: Convert, console: &mut Console) -> Result<()> {
    let name = ComponentName::parse(&command.name)?;
    let base = base();
    let app_config = laravel::config();
    let config = app_config.section::<OxwireConfig>();
    if present(&name.class_source(&base, config)) || name.registered(config) {
        return Err(laravel::Error::msg(
            "compiled Rust components cannot be converted to view-first sources",
        ));
    }
    let project = Project::open(&base)?;
    let sources = name.sources(&base, config)?;
    let (view, kind, root) = match sources.as_slice() {
        [] => return Err(laravel::Error::msg("component source not found")),
        [source] => source,
        _ => {
            return Err(laravel::Error::msg(
                "ambiguous component sources; resolve duplicates before conversion",
            ));
        }
    };
    let single = *kind == ViewKind::Single;
    if (single && command.sfc) || (!single && command.mfc) {
        return Err(laravel::Error::msg("component is already in the target format"));
    }
    // Use the logical name for the destination. For an index or repeated-leaf
    // view the source is nested one level deeper; simply replacing its suffix
    // would give the converted component a different public name.
    let mut parent = base.join(&name.roots(config)?[*root]);
    parent.extend(&name.parents);
    let source_dir = view
        .parent()
        .ok_or_else(|| laravel::Error::msg("missing source directory"))?;
    let source_stem = view
        .file_name()
        .and_then(|file| file.to_str())
        .and_then(|file| file.strip_suffix(".blade.html"))
        .ok_or_else(|| laravel::Error::msg("invalid source filename"))?;
    let decorated = if single {
        source_stem
    } else {
        source_dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
    };
    let prefix = command.emoji.map_or_else(
        || crate::finder::decoration(decorated).unwrap_or_default(),
        |emoji| if emoji { "⚡" } else { "" },
    );
    let target = ViewPaths::new(&parent, &name.leaf.slug, prefix);
    let source_directory = if single {
        None
    } else {
        Some(project.entry(source_dir, false)?.open_directory(false)?)
    };
    let entry = if let Some(directory) = &source_directory {
        directory.child(format!("{source_stem}.blade.html").into())
    } else {
        project.entry(view, false)?
    };
    let (mut contents, source) = entry.require_text_snapshot()?;
    let sibling = |extension: &str| entry.sibling(format!("{source_stem}.{extension}").into());
    let mut plan = Vec::new();
    let mut sidecars = Vec::new();
    let extensions = ["js", "css", "global.css"];
    let tags = [("script", ""), ("style", ""), ("style", " global")];
    let (target_view, target_stem) = if single {
        (target.multi("blade.html"), target.stem.clone())
    } else {
        (target.single("blade.html"), format!("{prefix}{}", target.stem))
    };
    let mut modules_to_write = Vec::new();
    if single {
        let (body, modules) =
            crate::view_sources::split_for_conversion(&contents).map_err(laravel::Error::msg)?;
        contents = body;
        for (extension, module) in extensions.into_iter().zip(modules) {
            if let Some(module) = module {
                modules_to_write.push((extension, module));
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
            if let Some((body, snapshot)) = sibling(extension).read_text_snapshot()? {
                if body.to_ascii_lowercase().contains(&format!("</{tag}>")) {
                    return Err(laravel::Error::msg(format!(
                        "cannot inline a literal closing {tag} tag"
                    )));
                }
                contents.push_str(&format!("\n<{tag}{attrs}>\n{body}\n</{tag}>\n"));
                sidecars.push(snapshot);
            }
        }
        if contents.len() > crate::finder::MAX_SOURCE_BYTES {
            return Err(laravel::Error::msg(
                "combined single-file view exceeds the source byte limit",
            ));
        }
        // Confirm that the runtime would recognize each appended module.
        let (_, modules) =
            crate::view_sources::split_for_conversion(&contents).map_err(laravel::Error::msg)?;
        if modules.iter().flatten().count() != sidecars.len() {
            return Err(laravel::Error::msg(
                "view contains ambiguous inline component modules",
            ));
        }
    }
    if let Some((test, snapshot)) = sibling("test.rs").read_text_snapshot()? {
        modules_to_write.push(("test.rs", test));
        sidecars.push(snapshot);
    }
    let test_path = name.test_path(&base);
    if command.test && !present(&test_path) {
        let (path, test) = view_test(&project, &base, config, &name, &target_view)?;
        plan.push((project.entry(&path, true)?, test));
    }
    // Bind exactly once. Sidecar checks and all installs in this destination
    // use the parent descriptor from this entry, even if its path is moved.
    let target_entry = project.entry(&target_view, true)?;
    let reserved: &[_] = if single {
        &["js", "css", "global.css", "test.rs"]
    } else {
        &["test.rs"]
    };
    check_sidecars(&target_entry, &target_stem, reserved)?;
    for (extension, body) in modules_to_write {
        plan.push((
            target_entry.sibling(format!("{target_stem}.{extension}").into()),
            body,
        ));
    }
    plan.push((target_entry, contents));
    write_entries(plan, false, console)?;
    for sidecar in sidecars {
        sidecar.cleanup(console)?;
    }
    source.cleanup(console)?;
    if let Some(directory) = source_directory {
        // Leave replacements and unrecognized files in place.
        let _ = directory.remove_if_empty();
    }
    Ok(())
}

fn rust_item(
    name: &str,
    directory: &str,
    template: (&str, &str),
    force: bool,
    console: &mut Console,
) -> Result<()> {
    let name = ComponentName::parse(name)?;
    let base = base();
    let project = Project::open(&base)?;
    let path = name
        .class_dir(&base, Path::new(directory))
        .join(format!("{}.rs", name.leaf.module));
    let source = stub(&project, template.0, template.1)?.replace("__TYPE__", &name.leaf.type_name);
    write_project_files(&project, vec![(path, source)], force, console)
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
        rust_item(&self.name, "src/forms", ("form.rs", FORM), self.force, console)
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
        let project = Project::open(&base)?;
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
                project.entry(&path, false)?.require_text()?
            }
            None => stub(&project, "layout.blade.html", LAYOUT)?,
        };
        write_project_files(&project, vec![(path, layout_stub)], self.force, console)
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
    }
}

pub(super) const CONFIG: &str = include_str!("oxwire_config.rs");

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
        write_files(files, self.force, console)
    }
}
