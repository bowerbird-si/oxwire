use std::{collections::BTreeMap, path::PathBuf};

use crate::Limits;

/// The Oxwire configuration section, registered by [`crate::OxwireServiceProvider`].
///
/// ```
/// use oxwire::OxwireConfig;
/// let mut config = OxwireConfig::default();
/// config.csp = true;
/// assert_eq!(config.path, "/oxwire");
/// ```
#[derive(Clone, Debug)]
pub struct OxwireConfig {
    /// Mount prefix for the Oxwire endpoints, such as `"/oxwire"`.
    pub path: String,
    /// Override the update endpoint with a literal, root-relative path.
    pub update_uri: Option<String>,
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
    /// Optional request-wide Blade work allowance. None is unlimited. Zero is invalid.
    ///
    /// ```
    /// let config = oxwire::OxwireConfig {
    ///     work_limit: Some(oxwire::RECOMMENDED_WORK_LIMIT),
    ///     ..Default::default()
    /// };
    /// assert_eq!(config.work_limit, Some(1_073_741_824));
    /// ```
    pub work_limit: Option<usize>,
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
    /// let config = oxwire::OxwireConfig { max_blade_iterations: 50_000, ..Default::default() };
    /// assert_eq!(config.max_blade_iterations, 50_000);
    /// ```
    pub max_blade_iterations: usize,

    /// Total Blade collection expansion entries across an admitted request. Must be nonzero.
    ///
    /// ```
    /// let config = oxwire::OxwireConfig { max_blade_expansions: 50_000, ..Default::default() };
    /// assert_eq!(config.max_blade_expansions, 50_000);
    /// ```
    pub max_blade_expansions: usize,
}

impl Default for OxwireConfig {
    fn default() -> Self {
        Self {
            path: "/oxwire".into(),
            update_uri: None,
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
            component_layout: "layouts::app".into(),
            release: "a".into(),
            timezone: "UTC".into(),
            bind: BindMode::Off,
            csp: false,
            inject_assets: true,
            show_progress_bar: true,
            progress_bar_color: "#2299dd".into(),
            payload: Limits::default(),
            max_mounts: 200,
            max_mount_depth: 10,
            render_concurrency: None,
            admission_timeout: std::time::Duration::from_secs(5),
            render_timeout: std::time::Duration::from_secs(30),
            work_limit: None,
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
    /// The resolved update path, also advertised to the client.
    ///
    /// ```
    /// let config = oxwire::OxwireConfig { update_uri: Some("/actions".into()), ..Default::default() };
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
        request.method() == laravel::http::Method::POST && request.path() == self.update_path()
    }
}

/// Snapshot binding policy. The default retains Livewire's cross-session behavior.
///
/// ```
/// use oxwire::{BindMode, OxwireConfig};
/// let config = OxwireConfig { bind: BindMode::Session, ..Default::default() };
/// assert_eq!(config.bind, BindMode::Session);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BindMode {
    /// Omit the binding tag and accept only unbound snapshots.
    #[default]
    Off,
    /// Bind to a secret kept in the current session.
    Session,
    /// Also bind to the resolved user and configured tenant.
    Strict,
}
