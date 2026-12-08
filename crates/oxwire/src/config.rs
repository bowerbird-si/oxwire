use std::{collections::BTreeMap, path::PathBuf};

use laravel::console::clap;

use crate::Limits;

/// Default format for `make:oxwire`.
///
/// For example, set `config.make_command.kind = MakeFormat::Mfc` for directories.
///
/// ```
/// use oxwire::{MakeFormat, OxwireConfig};
/// let default = OxwireConfig::default();
/// assert_eq!(default.make_command.kind, MakeFormat::Sfc);
/// let config = default.with(|wire| wire.make_command.kind = MakeFormat::Mfc);
/// assert_eq!(config.make_command.kind, MakeFormat::Mfc);
/// let config = config.with(|wire| wire.make_command.kind = MakeFormat::Class);
/// assert_eq!(config.make_command.kind, MakeFormat::Class);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
#[non_exhaustive]
pub enum MakeFormat {
    /// Single-file Blade component (the default).
    #[default]
    Sfc,
    /// Multi-file Blade component with optional JS and CSS sidecars.
    Mfc,
    /// Compiled Rust component with a separate Blade template.
    Class,
}

/// Optional files created by the generator.
///
/// For example, set `config.make_command.with.test = true` to always emit a smoke test.
///
/// ```
/// let mut files = oxwire::MakeWith::default();
/// files.js = true;
/// files.css = true;
/// files.test = true;
/// assert!(files.js && files.css && files.test);
/// ```
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct MakeWith {
    /// Generate JavaScript for multi-file components.
    pub js: bool,
    /// Generate a stylesheet for multi-file components.
    pub css: bool,
    /// Generate a Rust smoke test.
    pub test: bool,
}

/// Defaults for `make:oxwire`.
///
/// ```
/// use oxwire::{MakeFormat, OxwireConfig};
/// let config = OxwireConfig::default().with(|wire| {
///     wire.make_command.kind = MakeFormat::Mfc;
///     wire.make_command.emoji = false;
///     wire.make_command.with.js = true;
/// });
/// assert_eq!(config.make_command.kind, MakeFormat::Mfc);
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct MakeCommand {
    /// Default component type. Rust uses `kind` for Livewire's `type` key.
    pub kind: MakeFormat,
    /// Prefix view-first sources with a lightning bolt.
    pub emoji: bool,
    /// Additional generated files.
    pub with: MakeWith,
}

impl Default for MakeCommand {
    fn default() -> Self {
        Self {
            kind: MakeFormat::Sfc,
            emoji: true,
            with: MakeWith::default(),
        }
    }
}

/// The Oxwire configuration section, registered by [`crate::OxwireServiceProvider`].
///
/// ```
/// use oxwire::{BindMode, Limits, OxwireConfig, PaginationTheme};
/// use std::time::Duration;
///
/// let config = OxwireConfig::default().with(|wire| {
///     // Routes and view discovery.
///     wire.path = "/panel/oxwire".into();
///     wire.update_uri = Some("/panel/update".into());
///     wire.script_uri = Some("/assets/oxwire.js".into());
///     wire.view_path = "panel".into();
///     wire.component_locations = vec!["resources/views/panel".into()];
///     wire.component_namespaces.insert("admin".into(), "resources/views/admin".into());
///     wire.component_aliases.insert("totals".into(), "sales-totals".into());
///     wire.component_view_bindings.insert("report".into(), "daily-report".into());
///     wire.component_placeholder = Some("shared::loading".into());
///     wire.component_layout = "layouts::panel".into();
///
///     // Scaffolds and deployment.
///     wire.make_command.with.test = true;
///     wire.class_path = "src/panel".into();
///     wire.class_view_path = "resources/views/panel".into();
///     wire.release = "panel-v2".into();
///     wire.timezone = "Europe/Brussels".into();
///     wire.bind = BindMode::Session;
///     wire.csp = true;
///     wire.inject_assets = false;
///     wire.show_progress_bar = false;
///     wire.progress_bar_color = "#336699".into();
///     wire.pagination_theme = PaginationTheme::Bootstrap;
///     wire.render_on_redirect = true;
///
///     // Request, render and file budgets.
///     wire.payload = Limits::default().with(|limits| limits.max_calls = Some(10));
///     wire.max_mounts = 100;
///     wire.max_mount_depth = 8;
///     wire.render_concurrency = Some(4);
///     wire.admission_timeout = Duration::from_secs(2);
///     wire.render_timeout = Duration::from_secs(15);
///     wire.temporary_file_upload.requests_per_minute = 30;
///     wire.max_download_bytes = 4 * 1024 * 1024;
///     wire.max_output_bytes = 2 * 1024 * 1024;
/// });
/// assert_eq!(config.update_path(), "/panel/update");
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct OxwireConfig {
    /// Mount prefix for the Oxwire endpoints, such as `"/oxwire"`.
    pub path: String,
    /// Override the update route, e.g. `Some("/{tenant}/wire/update".into())`.
    /// Use the provider's `update_route_parameter` to supply parameter values.
    pub update_uri: Option<String>,
    /// Serve the pinned script at a custom literal path, e.g. `Some("/assets/wire.js".into())`.
    pub script_uri: Option<String>,
    /// Additional script tag attributes, e.g. `data-navigate-once` or `defer`.
    /// Only scalar data attributes and safe script metadata are accepted.
    ///
    /// ```
    /// let mut config = oxwire::OxwireConfig::default();
    /// config.script_tag_attributes.insert("defer".into(), serde_json::json!(true));
    /// ```
    pub script_tag_attributes: BTreeMap<String, serde_json::Value>,
    /// Dot-delimited prefix for component views, e.g. `"oxwire"`.
    pub view_path: String,
    /// Ordered view-first component roots, relative to the app base path unless absolute.
    pub component_locations: Vec<PathBuf>,
    /// View-first component roots looked up as `namespace::component`.
    pub component_namespaces: BTreeMap<String, PathBuf>,
    /// Additional public names for inventory-registered components. Targets must be registered names.
    pub component_aliases: BTreeMap<String, String>,
    /// Optional native Rust behavior for a discovered view, keyed by its public component name.
    pub component_view_bindings: BTreeMap<String, String>,
    /// Global named Blade skeleton used when a lazy component has no placeholder of its own.
    pub component_placeholder: Option<String>,
    /// Defaults for `make:oxwire`, e.g. `config.make_command.with.test = true`.
    pub make_command: MakeCommand,
    /// Rust component source root, relative to the application or an absolute path inside it.
    pub class_path: PathBuf,
    /// Blade template root for generated Rust components.
    pub class_view_path: PathBuf,
    /// Default layout for full-page components, e.g. `"layouts::app"`.
    pub component_layout: String,
    /// Deployment release identifier. Change it to expire old snapshots.
    pub release: String,
    /// Application timezone for Date wire inputs that have no offset.
    pub timezone: String,
    /// Opt-in snapshot binding, off for Livewire parity.
    pub bind: BindMode,
    /// Serve the CSP-safe client bundle.
    pub csp: bool,
    /// Inject styles and client scripts into qualifying HTML documents.
    pub inject_assets: bool,
    /// Emit Livewire structural morph comments in Blade component responses.
    ///
    /// ```
    /// let config = oxwire::OxwireConfig::default().with(|config| config.inject_morph_markers = false);
    /// assert!(!config.inject_morph_markers);
    /// ```
    pub inject_morph_markers: bool,
    /// Show the navigation progress bar.
    pub show_progress_bar: bool,
    /// CSS hexadecimal navigation progress bar color.
    pub progress_bar_color: String,
    /// The update envelope's raw and decoded limits.
    pub payload: Limits,
    /// Request-wide number of mounts (including nested invocations).
    pub max_mounts: usize,
    /// Maximum depth of nested mounts.
    pub max_mount_depth: usize,
    /// Maximum number of admitted renders. None uses half the runtime's blocking pool, capped by worker headroom.
    pub render_concurrency: Option<usize>,
    /// Maximum time to wait for admission before returning 503.
    pub admission_timeout: std::time::Duration,
    /// Maximum elapsed time from admission before returning 504.
    pub render_timeout: std::time::Duration,
    /// Optional request-wide Blade work allowance. Zero is invalid.
    ///
    /// None adds no request-wide work ceiling. The Blade engine's own work limit
    /// (finite by default) still applies to each render.
    ///
    /// ```
    /// let config = oxwire::OxwireConfig::default().with(|config| {
    ///     config.work_limit = Some(oxwire::RECOMMENDED_WORK_LIMIT);
    /// });
    /// assert_eq!(config.work_limit, Some(1_073_741_824));
    /// ```
    pub work_limit: Option<usize>,
    /// Total number of concrete field paths expanded across validation in a request.
    ///
    /// ```
    /// let mut config = oxwire::OxwireConfig::default();
    /// config.max_validation_paths = 8192;
    /// ```
    pub max_validation_paths: usize,
    /// Request-wide byte allowance for validation allocations, including expanded
    /// paths, copied input and rule arguments, dependent parameters, and error messages
    /// and keys. Exhaustion aborts the request with 413.
    ///
    /// ```
    /// let mut config = oxwire::OxwireConfig::default();
    /// config.max_validation_path_bytes = 512 * 1024;
    /// ```
    pub max_validation_path_bytes: usize,
    /// Default theme selected by the Oxwire pagination view helper.
    pub pagination_theme: crate::PaginationTheme,
    /// Settings for multipart uploads and previews.
    pub temporary_file_upload: crate::UploadConfig,
    /// Maximum unencoded download bytes in one component response.
    pub max_download_bytes: usize,
    /// Render a component before delivering its redirect (off by default).
    pub render_on_redirect: bool,
    /// Byte cap applied independently to shared Blade output, final HTML and encoded stream frames.
    pub max_output_bytes: usize,

    /// Total Blade loop iterations across an admitted request. Must be nonzero.
    ///
    /// ```
    /// let config = oxwire::OxwireConfig::default().with(|config| config.max_blade_iterations = 50_000);
    /// assert_eq!(config.max_blade_iterations, 50_000);
    /// ```
    pub max_blade_iterations: usize,

    /// Total Blade collection expansion entries across an admitted request. Must be nonzero.
    ///
    /// ```
    /// let config = oxwire::OxwireConfig::default().with(|config| config.max_blade_expansions = 50_000);
    /// assert_eq!(config.max_blade_expansions, 50_000);
    /// ```
    pub max_blade_expansions: usize,
}

impl Default for OxwireConfig {
    fn default() -> Self {
        Self {
            path: "/oxwire".into(),
            update_uri: None,
            script_uri: None,
            script_tag_attributes: BTreeMap::new(),
            view_path: "oxwire".into(),
            component_locations: ["resources/views/components", "resources/views/livewire"]
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            component_namespaces: BTreeMap::from([
                ("layouts".into(), "resources/views/layouts".into()),
                ("pages".into(), "resources/views/pages".into()),
            ]),
            component_aliases: BTreeMap::new(),
            component_view_bindings: BTreeMap::new(),
            component_placeholder: None,
            make_command: MakeCommand::default(),
            class_path: "src/components".into(),
            class_view_path: "resources/views/livewire".into(),
            component_layout: "layouts::app".into(),
            release: "a".into(),
            timezone: "UTC".into(),
            bind: BindMode::Off,
            csp: false,
            inject_assets: true,
            inject_morph_markers: true,
            show_progress_bar: true,
            progress_bar_color: "#2299dd".into(),
            payload: Limits::default(),
            max_mounts: 200,
            max_mount_depth: 10,
            render_concurrency: None,
            admission_timeout: std::time::Duration::from_secs(5),
            render_timeout: std::time::Duration::from_secs(30),
            work_limit: None,
            max_validation_paths: 4096,
            max_validation_path_bytes: 1024 * 1024,
            pagination_theme: Default::default(),
            temporary_file_upload: Default::default(),
            max_download_bytes: 10 * 1024 * 1024,
            render_on_redirect: false,
            max_output_bytes: 8 * 1024 * 1024,
            max_blade_iterations: oxblade::engine::Limits::default().iterations,
            max_blade_expansions: oxblade::engine::Limits::default().expansion,
        }
    }
}

impl OxwireConfig {
    /// Apply field overrides to this configuration and return it.
    ///
    /// ```
    /// let config = oxwire::OxwireConfig::default().with(|config| {
    ///     config.csp = true;
    ///     config.temporary_file_upload.requests_per_minute = 30;
    /// });
    /// assert!(config.csp);
    /// ```
    #[must_use]
    pub fn with(mut self, configure: impl FnOnce(&mut Self)) -> Self {
        configure(&mut self);
        self
    }

    /// Apply Laravel environment defaults before application overrides.
    ///
    /// For example, set `LIVEWIRE_TEMPORARY_FILE_UPLOAD_DISK` to a configured
    /// private disk. An explicit assignment to `temporary_file_upload.disk` wins.
    ///
    /// ```
    /// use laravel::config::Env;
    /// let wire = oxwire::OxwireConfig::from_env(&Env::default());
    /// assert_eq!(wire.path, "/oxwire");
    /// ```
    pub fn from_env(env: &laravel::config::Env) -> Self {
        let mut config = Self::default();
        config.temporary_file_upload.disk = env
            .get::<String>("LIVEWIRE_TEMPORARY_FILE_UPLOAD_DISK")
            .filter(|value| !value.is_empty());
        config
    }

    /// The configured update path pattern, before parameter substitution.
    ///
    /// ```
    /// let config = oxwire::OxwireConfig::default().with(|config| config.update_uri = Some("/actions".into()));
    /// assert_eq!(config.update_path(), "/actions");
    /// ```
    pub fn update_path(&self) -> String {
        self.update_uri
            .clone()
            .unwrap_or_else(|| format!("{}/update", self.path))
    }

    /// Check the request method and path, independently of its Livewire header.
    /// This describes the configured endpoint, not whether the request is trusted.
    ///
    /// ```
    /// fn is_update(request: &laravel::http::Request) -> bool {
    ///     oxwire::OxwireConfig::default().is_update_route(request)
    /// }
    /// ```
    pub fn is_update_route(&self, request: &laravel::http::Request) -> bool {
        request.method() == laravel::http::Method::POST
            && if let Some(route) = request.current_route() {
                route.is(crate::endpoint::update) && route.uri() == self.update_path()
            } else {
                let pattern = self.update_path();
                let mut segments = request.path().split('/');
                pattern.split('/').all(|part| {
                    segments.next().is_some_and(|actual| {
                        if route_parameter(part).is_some() {
                            !actual.is_empty()
                        } else {
                            actual == part
                        }
                    })
                }) && segments.next().is_none()
            }
    }
}

pub(crate) fn route_parameter(segment: &str) -> Option<&str> {
    let name = segment.strip_prefix('{')?.strip_suffix('}')?;
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).then_some(name)
}

pub(crate) fn valid_endpoint(path: &str, parameters: bool) -> bool {
    let mut names = std::collections::BTreeSet::new();
    path.strip_prefix('/').is_some_and(|path| {
        path.split('/').all(|segment| {
            if let Some(name) = route_parameter(segment).filter(|_| parameters) {
                return names.insert(name);
            }
            !matches!(segment, "" | "." | "..")
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
        })
    })
}

pub(crate) fn resolve_endpoint(
    pattern: &str,
    mut parameter: impl FnMut(&str) -> Option<String>,
) -> Option<String> {
    use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
    const ESCAPE: &AsciiSet = &segment_escape();
    // Encode one path segment, preserving only RFC 3986 unreserved characters.
    const fn segment_escape() -> AsciiSet {
        let mut set = CONTROLS.add(b' ');
        let mut byte = b'!';
        while byte < 127 {
            if !byte.is_ascii_alphanumeric() && !matches!(byte, b'-' | b'.' | b'_' | b'~') {
                set = set.add(byte);
            }
            byte += 1;
        }
        set
    }
    let mut path = String::new();
    for segment in pattern.strip_prefix('/')?.split('/') {
        path.push('/');
        if let Some(name) = route_parameter(segment) {
            let value = parameter(name)?;
            if matches!(value.as_str(), "" | "." | "..")
                || value.contains(['/', '\\'])
                || value.chars().any(char::is_control)
            {
                return None;
            }
            path.push_str(&utf8_percent_encode(&value, ESCAPE).to_string());
        } else {
            path.push_str(segment);
        }
    }
    Some(path)
}

/// Snapshot binding policy. The default retains Livewire's cross-session behavior.
///
/// ```
/// use oxwire::{BindMode, OxwireConfig};
/// let config = OxwireConfig::default();
/// assert_eq!(config.bind, BindMode::Off);
/// let config = config.with(|config| config.bind = BindMode::Session);
/// assert_eq!(config.bind, BindMode::Session);
/// let config = config.with(|config| config.bind = BindMode::Strict);
/// assert_eq!(config.bind, BindMode::Strict);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum BindMode {
    /// Omit the binding tag and accept only unbound snapshots.
    #[default]
    Off,
    /// Bind to a secret kept in the current session.
    Session,
    /// Also bind to the resolved user and configured tenant.
    Strict,
}

#[cfg(test)]
mod endpoint_tests {
    use super::{resolve_endpoint, valid_endpoint};

    #[test]
    fn update_parameters_are_required_and_stay_within_one_segment() {
        let pattern = "/{tenant}/actions/{region}";
        assert!(valid_endpoint(pattern, true));
        assert!(!valid_endpoint(pattern, false));
        for invalid in [
            "/{tenant?}/actions",
            "/{tenant}/{tenant}",
            "//actions",
            "/../actions",
            "/actions?q=x",
            "/file.{ext}",
        ] {
            assert!(!valid_endpoint(invalid, true), "{invalid}");
        }

        assert_eq!(
            resolve_endpoint(pattern, |name| Some(
                if name == "tenant" { "café & tea#?" } else { "west" }.into()
            )),
            Some("/caf%C3%A9%20%26%20tea%23%3F/actions/west".into())
        );
        assert_eq!(
            resolve_endpoint(pattern, |name| (name == "tenant").then(|| "orchard".into())),
            None
        );
        for invalid in ["", ".", "..", "a/b", "a\\b", "a\nb"] {
            assert_eq!(
                resolve_endpoint("/{tenant}/actions", |_| Some(invalid.into())),
                None,
                "{invalid:?}"
            );
        }
    }
}
