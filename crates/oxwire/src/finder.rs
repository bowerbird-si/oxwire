use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{
    OxwireConfig,
    component::Registration,
    modules,
    view_sources::{PreparedSource, VIEW_ONLY},
};

pub(crate) type MissingResolver = Arc<dyn Fn(&str) -> Option<&'static str> + Send + Sync>;

pub(crate) const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;

pub(crate) const RECOVERY_DIRECTORY_PREFIX: &str = ".oxwire-cleanup-";

const VIEW_SUFFIX: &str = ".blade.html";
pub(crate) const DECORATORS: [&str; 4] = ["⚡", "⚡\u{fe0e}", "⚡\u{fe0f}", ""];

pub(crate) fn normalize(name: &str) -> Option<String> {
    let name = name
        .replace("⚡\u{fe0e}", "")
        .replace("⚡\u{fe0f}", "")
        .replace('⚡', "")
        .replace('/', ".");
    valid_name(&name).then_some(name)
}

fn valid_name(name: &str) -> bool {
    modules::decode_name(&modules::encode_name(name)).as_deref() == Some(name)
}

pub(crate) enum Found<'a> {
    Class(&'static Registration),
    View(&'a PreparedSource),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum ViewKind {
    Multi,
    Single,
}

#[derive(Debug)]
pub(crate) struct ViewSource {
    path: PathBuf,
    root: Arc<Path>,
    pub(crate) identity: String,
    pub(crate) kind: ViewKind,
}

type Rank = (ViewKind, usize, usize);

pub(crate) struct Catalogue {
    classes: HashMap<String, &'static Registration>,
    aliases: BTreeMap<String, String>,
    views: BTreeMap<String, (Rank, ViewSource)>,
    resolvers: Vec<MissingResolver>,
    prepared: BTreeMap<String, PreparedSource>,
}

impl Catalogue {
    pub(crate) fn build(
        config: &OxwireConfig,
        base: &Path,
        entries: impl IntoIterator<Item = &'static Registration>,
        resolvers: Vec<MissingResolver>,
    ) -> Result<Self, String> {
        let mut classes = HashMap::new();
        for entry in entries {
            if !valid_name(entry.name) {
                return Err(format!("invalid Oxwire component name {}", entry.name));
            }
            if classes.insert(entry.name.to_owned(), entry).is_some() {
                return Err(format!("duplicate Oxwire component name {}", entry.name));
            }
        }
        let mut aliases = BTreeMap::new();
        for (alias, target) in &config.component_aliases {
            let alias = normalize(alias).ok_or_else(|| format!("invalid Oxwire component alias {alias}"))?;
            let target = normalize(target)
                .filter(|target| classes.contains_key(target))
                .ok_or_else(|| format!("Oxwire alias {alias} must target a registered component"))?;
            if classes.contains_key(&alias) || aliases.insert(alias.clone(), target).is_some() {
                return Err(format!("duplicate Oxwire component alias {alias}"));
            }
        }

        let mut catalogue = Self {
            classes,
            aliases,
            views: BTreeMap::new(),
            resolvers,
            prepared: BTreeMap::new(),
        };
        for (index, root) in config.component_locations.iter().enumerate() {
            catalogue.discover(base, root, None, index)?;
        }
        for (namespace, root) in &config.component_namespaces {
            if !valid_segment(namespace) {
                return Err(format!("invalid Oxwire component namespace {namespace}"));
            }
            catalogue.discover(base, root, Some(namespace), 0)?;
        }
        catalogue.prepare(config)?;
        Ok(catalogue)
    }

    pub(crate) fn registrations(&self) -> impl Iterator<Item = &'static Registration> + '_ {
        self.classes.values().copied()
    }

    fn prepare(&mut self, config: &OxwireConfig) -> Result<(), String> {
        let mut bindings = BTreeMap::new();
        for (name, behavior) in &config.component_view_bindings {
            let name = normalize(name).ok_or_else(|| format!("invalid Oxwire view binding {name}"))?;
            if !self.views.contains_key(&name)
                || self.classes.contains_key(&name)
                || self.aliases.contains_key(&name)
            {
                return Err(format!(
                    "Oxwire view binding {name} must name an unshadowed discovered view"
                ));
            }
            let target = normalize(behavior)
                .and_then(|behavior| self.classes.get(&behavior).copied())
                .ok_or_else(|| {
                    format!("Oxwire view binding {name} must target a registered Rust component")
                })?;
            if bindings.insert(name.clone(), target).is_some() {
                return Err(format!("duplicate Oxwire view binding {name}"));
            }
        }
        // Keep source processing separate from the render/output limit. A small skeleton
        // or a large module may legitimately use very different budgets.
        for (name, (_, source)) in &self.views {
            if !self.classes.contains_key(name) && !self.aliases.contains_key(name) {
                let behavior = bindings.get(name).copied().unwrap_or(&VIEW_ONLY);
                let prepared = PreparedSource::load(
                    &source.path,
                    &source.root,
                    &source.identity,
                    source.kind,
                    behavior,
                    MAX_SOURCE_BYTES,
                )?;
                self.prepared.insert(name.clone(), prepared);
            }
        }
        Ok(())
    }

    pub(crate) fn prepared(&self, name: &str) -> Option<&PreparedSource> {
        self.prepared.get(name)
    }

    pub(crate) fn find(&self, name: &str) -> Option<Found<'_>> {
        self.find_static(name).or_else(|| {
            self.resolvers
                .iter()
                .filter_map(|resolve| resolve(name))
                .find_map(|registered| self.classes.get(registered).copied())
                .map(Found::Class)
        })
    }

    pub(crate) fn find_static(&self, name: &str) -> Option<Found<'_>> {
        debug_assert!(valid_name(name));
        let target = self.aliases.get(name).map_or(name, String::as_str);
        self.classes
            .get(target)
            .map(|&entry| Found::Class(entry))
            .or_else(|| self.prepared.get(name).map(Found::View))
    }

    fn discover(
        &mut self,
        base: &Path,
        root: &Path,
        namespace: Option<&str>,
        root_index: usize,
    ) -> Result<(), String> {
        Self::scan(
            base,
            root,
            namespace,
            root_index,
            |name, rank, source| match self.views.entry(name) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert((rank, source));
                }
                std::collections::btree_map::Entry::Occupied(mut slot) if rank < slot.get().0 => {
                    slot.insert((rank, source));
                }
                _ => {}
            },
        )
    }

    /// Keep all matching sources for the console, which must not convert just
    /// the first of several runtime candidates. Return the original configured
    /// path so the mutation layer can reject symlinked roots, not resolve them.
    #[cfg(unix)]
    pub(crate) fn source_paths(
        base: &Path,
        roots: &[PathBuf],
        namespace: Option<&str>,
        name: &str,
    ) -> Result<Vec<(PathBuf, ViewKind, usize)>, String> {
        let mut matches = Vec::new();
        for (index, root) in roots.iter().enumerate() {
            Self::scan(base, root, namespace, index, |candidate, rank, source| {
                if candidate == name
                    && let Ok(relative) = source.path.strip_prefix(&*source.root)
                {
                    matches.push((rank, base.join(root).join(relative)));
                }
            })?;
        }
        matches.sort_by_key(|(rank, _)| *rank);
        let mut seen = std::collections::BTreeSet::new();
        Ok(matches
            .into_iter()
            .filter_map(|(rank, path)| seen.insert(path.clone()).then_some((path, rank.0, rank.1)))
            .collect())
    }

    fn scan(
        base: &Path,
        root: &Path,
        namespace: Option<&str>,
        root_index: usize,
        mut register: impl FnMut(String, Rank, ViewSource),
    ) -> Result<(), String> {
        let configured_root = base.join(root);
        let canonical = match configured_root.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(format!(
                    "cannot resolve Oxwire component root {}: {error}",
                    root.display()
                ));
            }
        };
        let app_root = base
            .canonicalize()
            .map_err(|error| format!("cannot resolve Oxwire app root: {error}"))?;
        let relative_root = canonical.strip_prefix(&app_root);
        if root.is_relative() && relative_root.is_err() {
            return Err(format!(
                "relative Oxwire component root escapes the app: {}",
                root.display()
            ));
        }
        let identity_root = relative_root.map_or_else(
            |_| {
                namespace.map_or_else(
                    || format!("locations/{root_index}"),
                    |name| format!("namespaces/{name}"),
                )
            },
            |relative| {
                relative
                    .iter()
                    .map(|part| part.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/")
            },
        );
        let root: Arc<Path> = Arc::from(canonical.as_path());
        let mut directories = vec![canonical.clone()];
        while let Some(directory) = directories.pop() {
            let entries = fs::read_dir(&directory)
                .map_err(|error| format!("cannot list Oxwire component root {}: {error}", root.display()))?;
            for entry in entries {
                let entry = entry.map_err(|error| format!("cannot read Oxwire component entry: {error}"))?;
                // Console cleanup keeps private staging and recovery entries out of the catalogue.
                if entry
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(RECOVERY_DIRECTORY_PREFIX.as_bytes())
                {
                    continue;
                }
                let kind = entry
                    .file_type()
                    .map_err(|error| format!("cannot inspect Oxwire component entry: {error}"))?;
                let path = entry.path();
                // Do not follow symlinked descendants, including file symlinks.
                if kind.is_dir() {
                    directories.push(path);
                } else if kind.is_file()
                    && let Ok(relative) = path.strip_prefix(&canonical)
                {
                    let Some(parts) = relative
                        .iter()
                        .map(|part| part.to_str())
                        .collect::<Option<Vec<_>>>()
                    else {
                        continue;
                    };
                    let Some((file, parents)) = parts.split_last() else {
                        continue;
                    };
                    let Some(stem) = file.strip_suffix(VIEW_SUFFIX) else {
                        continue;
                    };
                    let relative_identity = parts.join("/");
                    let identity = if identity_root.is_empty() {
                        relative_identity
                    } else {
                        format!("{identity_root}/{relative_identity}")
                    };
                    Self::candidates(
                        parents,
                        stem,
                        namespace,
                        ViewKind::Single,
                        root_index,
                        &path,
                        &root,
                        &identity,
                        &mut register,
                    );
                    if let Some((folder, parents)) = parents.split_last()
                        && decorated(folder).is_some_and(|(stem_name, _)| stem_name == stem)
                    {
                        Self::candidates(
                            parents,
                            folder,
                            namespace,
                            ViewKind::Multi,
                            root_index,
                            &path,
                            &root,
                            &identity,
                            &mut register,
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn candidates(
        parents: &[&str],
        leaf: &str,
        namespace: Option<&str>,
        kind: ViewKind,
        root_index: usize,
        path: &Path,
        root: &Arc<Path>,
        identity: &str,
        emit: &mut impl FnMut(String, Rank, ViewSource),
    ) {
        let Some((stem, decorator)) = decorated(leaf) else {
            return;
        };
        if !parents.iter().all(|name| valid_segment(name)) {
            return;
        }
        // Within each root, all decorated paths precede all plain paths.
        let variant = |shape: usize| {
            if decorator == 3 {
                9 + shape
            } else {
                shape * 3 + decorator
            }
        };
        let mut register = |parents: &[&str], name: &str, shape| {
            let local = parents
                .iter()
                .copied()
                .chain([name])
                .collect::<Vec<_>>()
                .join(".");
            let name = namespace.map_or(local.clone(), |namespace| format!("{namespace}::{local}"));
            if !valid_name(&name) {
                return;
            }
            let rank = (kind, root_index, variant(shape));
            emit(
                name,
                rank,
                ViewSource {
                    path: path.to_owned(),
                    root: Arc::clone(root),
                    identity: identity.to_owned(),
                    kind,
                },
            );
        };
        register(parents, stem, 0);
        if let Some((parent, leading)) = parents.split_last() {
            if stem == "index" {
                register(leading, parent, 1);
            }
            if stem == *parent {
                register(leading, parent, 2);
            }
        }
    }
}

fn valid_segment(segment: &str) -> bool {
    segment.split('-').all(|word| {
        !word.is_empty()
            && word
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

#[cfg(unix)]
pub(crate) fn decoration(name: &str) -> Option<&'static str> {
    decorated(name).map(|(_, index)| DECORATORS[index])
}

fn decorated(name: &str) -> Option<(&str, usize)> {
    DECORATORS.iter().enumerate().find_map(|(index, decoration)| {
        let segment = name.strip_prefix(decoration)?;
        valid_segment(segment).then_some((segment, index))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelude::*;

    #[crate::component(name = "finder-counter")]
    #[derive(Serialize, Deserialize, Default)]
    struct Counter {}

    static COUNTER: Registration = Registration::new::<Counter>(&[]);

    struct Tree(PathBuf);

    impl Tree {
        fn new() -> std::io::Result<Self> {
            let path = std::env::temp_dir().join(format!("oxwire-finder-{:016x}", rand::random::<u64>()));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }

        fn put(&self, name: &str) -> std::io::Result<()> {
            let path = self.0.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, "<div>source</div>")
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn config() -> OxwireConfig {
        OxwireConfig {
            component_locations: ["first", "second"].into_iter().map(PathBuf::from).collect(),
            component_namespaces: BTreeMap::from([("pages".into(), "pages".into())]),
            ..OxwireConfig::default()
        }
    }

    fn identity<'a>(catalogue: &'a Catalogue, name: &str) -> Option<&'a str> {
        catalogue
            .views
            .get(name)
            .map(|(_, source)| source.identity.as_str())
    }

    #[test]
    fn finder_resolves_classes_then_multi_then_single_within_ordered_roots()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let tree = Tree::new()?;
        for file in [
            "second/⚡finder-counter/finder-counter.blade.html",
            "first/finder-counter.blade.html",
            "first/shelf.blade.html",
            "first/⚡shelf.blade.html",
            "second/shelf/shelf.blade.html",
            "first/panel.blade.html",
            "first/panel/⚡index.blade.html",
            "first/panel/⚡\u{fe0e}index.blade.html",
            "second/⚡panel.blade.html",
            "first/deep/card/index/index.blade.html",
            "pages/⚡panel/panel.blade.html",
        ] {
            tree.put(file)?;
        }
        let config = config();
        let catalogue = Catalogue::build(&config, &tree.0, [&COUNTER], vec![])?;
        assert!(
            matches!(catalogue.find("finder-counter"), Some(Found::Class(entry)) if std::ptr::eq(entry, &COUNTER))
        );
        assert_eq!(
            identity(&catalogue, "shelf"),
            Some("second/shelf/shelf.blade.html")
        );
        assert_eq!(
            identity(&catalogue, "panel"),
            Some("first/panel/⚡index.blade.html")
        );
        assert_eq!(
            identity(&catalogue, "deep.card"),
            Some("first/deep/card/index/index.blade.html")
        );
        assert_eq!(
            identity(&catalogue, "pages::panel"),
            Some("pages/⚡panel/panel.blade.html")
        );
        assert!(catalogue.find("pages::shelf").is_none());

        // Relative identities are independent of deployment path and ephemeral scans.
        let other = Tree::new()?;
        other.put("first/panel/⚡index.blade.html")?;
        let other_catalogue = Catalogue::build(&config, &other.0, [], vec![])?;
        assert_eq!(identity(&catalogue, "panel"), identity(&other_catalogue, "panel"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn finder_ignores_inaccessible_console_recovery_directories()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt as _;

        let tree = Tree::new()?;
        tree.put("first/nested/card.blade.html")?;
        let recovery = format!("first/nested/{RECOVERY_DIRECTORY_PREFIX}test");
        tree.put(&format!("{recovery}/old.blade.html"))?;
        let recovery = tree.0.join(recovery);
        // Model a mode-0700 recovery directory owned by a different runtime UID.
        fs::set_permissions(&recovery, fs::Permissions::from_mode(0o000))?;
        let catalogue = Catalogue::build(&config(), &tree.0, [], vec![]);
        fs::set_permissions(&recovery, fs::Permissions::from_mode(0o700))?;
        assert_eq!(
            identity(&catalogue?, "nested.card"),
            Some("first/nested/card.blade.html")
        );
        Ok(())
    }

    #[test]
    fn finder_aliases_and_fallbacks_resolve_only_registered_targets()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let tree = Tree::new()?;
        tree.put("first/found.blade.html")?;
        let mut config = config();
        config
            .component_aliases
            .insert("pages::legacy/finder".into(), "finder-counter".into());
        let catalogue = Catalogue::build(
            &config,
            &tree.0,
            [&COUNTER],
            vec![
                Arc::new(|_| Some("not-registered")),
                Arc::new(|name| (name == "fallback" || name == "found").then_some("finder-counter")),
            ],
        )?;
        for candidate in ["pages::legacy.finder", "fallback"] {
            assert!(
                matches!(catalogue.find(candidate), Some(Found::Class(entry)) if std::ptr::eq(entry, &COUNTER))
            );
        }
        assert!(matches!(catalogue.find("found"), Some(Found::View(_))));
        assert!(catalogue.find("unknown").is_none());

        config
            .component_aliases
            .insert("pages::legacy.finder".into(), "finder-counter".into());
        assert!(Catalogue::build(&config, &tree.0, [&COUNTER], vec![]).is_err());
        assert!(Catalogue::build(&OxwireConfig::default(), &tree.0, [&COUNTER, &COUNTER], vec![]).is_err());
        Ok(())
    }

    #[test]
    fn finder_validates_names_before_lookup() {
        assert_eq!(
            normalize("pages::orders/⚡\u{fe0f}index").as_deref(),
            Some("pages::orders.index")
        );
        for name in [
            "..",
            "orders/../index",
            "alias--index",
            "x%2findex",
            "x\\index",
            "pkg:::index",
        ] {
            assert!(normalize(name).is_none(), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn finder_does_not_follow_file_or_directory_symlinks_under_roots()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let tree = Tree::new()?;
        tree.put("first/local.blade.html")?;
        tree.put("outside/leak.blade.html")?;
        std::os::unix::fs::symlink(
            tree.0.join("outside/leak.blade.html"),
            tree.0.join("first/link.blade.html"),
        )?;
        std::os::unix::fs::symlink(tree.0.join("outside"), tree.0.join("first/other"))?;
        let catalogue = Catalogue::build(&config(), &tree.0, [], vec![])?;
        assert!(catalogue.find("local").is_some());
        assert!(catalogue.find("link").is_none());
        assert!(catalogue.find("other.leak").is_none());
        let external = Tree::new()?;
        std::os::unix::fs::symlink(&external.0, tree.0.join("external"))?;
        let config = OxwireConfig {
            component_locations: vec!["external".into()],
            ..config()
        };
        assert!(Catalogue::build(&config, &tree.0, [], vec![]).is_err());
        Ok(())
    }
}
