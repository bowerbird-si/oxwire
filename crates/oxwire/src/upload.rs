use std::{
    future::{Future, IntoFuture},
    pin::Pin,
    time::{Duration, Instant, SystemTime},
};

use laravel::{
    config::filesystems::DiskConfig,
    console::{Console, clap},
    container::Inject,
    http::{HeaderValue, IntoResponse, Json, Request, Response, UploadedFile, header},
    rate_limit::{self, Limit},
    storage::{self, Disk},
    validation::{Rule, Rules, ValidatesRequest},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;

use crate::{
    Call, CallParams, Cx, Lifecycle, Memo, Path, Result, SnapshotKeys,
    component::{Instance, Registration, protocol},
    provider::Runtime,
};

#[cfg(feature = "s3")]
pub(crate) mod s3;

const DAY: u64 = 86_400;
const OCTET_STREAM: &str = "application/octet-stream";
const MAX_FILES: usize = 20;

/// The server-side checks that apply to temporary uploads.
/// ```
/// use oxwire::UploadRule;
/// let rules = [
///     UploadRule::File,
///     UploadRule::Image,
///     UploadRule::Mimes(&["jpg", "png"]),
///     UploadRule::MinKilobytes(1),
///     UploadRule::MaxKilobytes(1024),
/// ];
/// assert_eq!(rules.len(), 5);
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum UploadRule {
    /// Require that the multipart part is a file.
    File,
    /// Require an image recognized by Laravel (excluding SVG).
    Image,
    /// Check the detected format, e.g. `Mimes(&["jpg", "image/png"])`.
    Mimes(&'static [&'static str]),
    /// Minimum length in units of 1,024 bytes.
    MinKilobytes(usize),
    /// Maximum length in units of 1,024 bytes.
    MaxKilobytes(usize),
}

impl UploadRule {
    fn framework(self) -> Rule {
        match self {
            Self::File => Rule::file(),
            Self::Image => Rule::image(),
            Self::Mimes(kinds) => Rule::mimes(kinds.iter().copied()),
            Self::MinKilobytes(size) => Rule::min_kilobytes(size),
            Self::MaxKilobytes(size) => Rule::max_kilobytes(size),
        }
    }
}

/// How temporary upload tickets, handles, previews, and S3 upload rate limits
/// are scoped to the active session.
///
/// ```
/// use oxwire::{BindMode, OxwireConfig, UploadSessionBinding};
///
/// let config = OxwireConfig::default().with(|wire| {
///     wire.bind = BindMode::Session;
///     wire.temporary_file_upload.session_binding = UploadSessionBinding::SessionBinding;
/// });
/// assert_eq!(
///     config.temporary_file_upload.session_binding,
///     UploadSessionBinding::SessionBinding
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum UploadSessionBinding {
    /// Scope uploads to Laravel's storage `session.id()` (the default; preserves
    /// two-way wire compatibility with 0.2.x).
    #[default]
    SessionId,
    /// Scope uploads to a SHA-256 digest of Oxwire's session binding
    /// (`_oxwire_bind` and CSRF token, plus the authenticated principal in
    /// [`crate::BindMode::Strict`]). Requires [`crate::BindMode::Session`] or
    /// [`crate::BindMode::Strict`].
    SessionBinding,
}

/// Settings for the temporary upload disk, rules, and previews.
/// ```
/// let config = oxwire::OxwireConfig::default().with(|wire| {
///     let uploads = &mut wire.temporary_file_upload;
///     uploads.disk = Some("private".into());
///     uploads.directory = "avatar-tmp".into();
///     uploads.rules = vec![oxwire::UploadRule::File, oxwire::UploadRule::MaxKilobytes(2048)];
///     uploads.requests_per_minute = 30;
///     uploads.preview_mimes = vec!["png".into(), "jpeg".into()];
///     uploads.max_upload_time = 3;
///     uploads.max_direct_bytes = 2 * 1024 * 1024;
///     uploads.cleanup = true;
///     uploads.session_binding = oxwire::UploadSessionBinding::SessionId;
/// });
/// assert_eq!(config.temporary_file_upload.max_upload_time, 3);
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct UploadConfig {
    /// Private temporary disk. `None` selects the app's configured default.
    pub disk: Option<String>,
    /// Dedicated storage prefix, such as `"oxwire-tmp"`.
    pub directory: String,
    /// Global rules replacing the defaults when assigned. Field rules are additive.
    pub rules: Vec<UploadRule>,
    /// Maximum uploads per minute per client IP (multipart) or per session (direct S3 issuance).
    pub requests_per_minute: u32,
    /// Previewable detected extensions, such as `"png"` and `"jpeg"`.
    pub preview_mimes: Vec<String>,
    /// Lifetime of the signed ingress URL, in minutes.
    pub max_upload_time: u64,
    /// Maximum bytes allowed in a direct-upload PUT and checked again at finalization.
    pub max_direct_bytes: u64,
    /// Sweep expired local uploads after finalization and when the cleanup command runs.
    pub cleanup: bool,
    /// Session scope used for temporary upload tickets, handles, previews, and S3 issuance limits.
    pub session_binding: UploadSessionBinding,
}

impl Default for UploadConfig {
    fn default() -> Self {
        Self {
            disk: None,
            directory: "oxwire-tmp".into(),
            rules: vec![UploadRule::File, UploadRule::MaxKilobytes(12_288)],
            requests_per_minute: 60,
            preview_mimes: [
                "png", "gif", "bmp", "svg", "wav", "mp4", "mov", "avi", "wmv", "mp3", "m4a", "jpg", "jpeg",
                "mpga", "webp", "wma",
            ]
            .map(str::to_owned)
            .into(),
            max_upload_time: 5,
            cleanup: true,
            max_direct_bytes: 12 * 1024 * 1024,
            session_binding: UploadSessionBinding::SessionId,
        }
    }
}

impl UploadConfig {
    fn upload_minutes(&self) -> u64 {
        if self.max_upload_time == 0 {
            5
        } else {
            self.max_upload_time
        }
    }

    fn disk(&self) -> Result<Disk> {
        let config = laravel::config();
        let name = self.disk.as_deref().unwrap_or(&config.filesystems.default);
        let allowed = match config.filesystems.disks.get(name) {
            Some(DiskConfig::Local(local)) => !local.public,
            #[cfg(feature = "s3")]
            Some(DiskConfig::S3(_)) => true,
            _ => false,
        };
        if !allowed {
            return Err(laravel::abort_with(
                500,
                "Oxwire temporary uploads require a private local or S3 disk",
            ));
        }
        storage::disk(name)
    }

    fn direct(&self) -> bool {
        #[cfg(feature = "s3")]
        {
            s3::disk(self).is_some()
        }
        #[cfg(not(feature = "s3"))]
        false
    }

    fn key(&self, id: &str) -> String {
        format!("{}/{}", self.directory.trim_end_matches('/'), id)
    }
}

/// Information verified at ingress, not copied from the upload's declared MIME type.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct Metadata {
    policy: String,
    name: String,
    size: u64,
    content_type: String,
    extension: Option<String>,
}

/// A validated temporary file held by a component.
/// ```
/// # async fn save(file: &oxwire::TemporaryUpload) -> oxwire::Result<String> {
/// file.store("avatars").disk("public").await
/// # }
/// ```
#[derive(Clone, Debug, Serialize)]
pub struct TemporaryUpload {
    #[serde(flatten)]
    reference: UploadReference,
    meta: Metadata,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
struct UploadReference {
    handle: String,
    scope: Field,
    seal: String,
}

// The serialized state also serves as a preview hint, never as the
// authority for action arguments or storage operations.
#[derive(Deserialize)]
struct StoredUpload {
    #[serde(flatten)]
    reference: UploadReference,
    meta: Metadata,
}

#[derive(Default)]
pub(crate) struct ResolvedArguments(std::sync::Arc<std::collections::HashMap<UploadReference, Metadata>>);

// The borrowed action map never stays active across an await. Separate
// scopes distinguish unsigned parameters from verified snapshot restoration.
#[derive(Clone)]
pub(crate) enum UploadRequest {
    Update(std::sync::Arc<crate::guard::RequestHead>),
    Page {
        head: std::sync::Arc<crate::guard::RequestHead>,
        captured: std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<Request>>>>,
    },
}

tokio::task_local! {
    static VERIFIED_STATE: ();
}
tokio::task_local! {
    static RESOLVED_ARGUMENTS: ResolvedArguments;
}
tokio::task_local! {
    static UPLOAD_REQUEST: UploadRequest;
}

pub(crate) async fn with_update_request<T>(
    head: std::sync::Arc<crate::guard::RequestHead>,
    future: impl Future<Output = T>,
) -> T {
    UPLOAD_REQUEST.scope(UploadRequest::Update(head), future).await
}

pub(crate) async fn with_page_request<T>(
    head: std::sync::Arc<crate::guard::RequestHead>,
    captured: std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<Request>>>>,
    future: impl Future<Output = T>,
) -> T {
    UPLOAD_REQUEST
        .scope(UploadRequest::Page { head, captured }, future)
        .await
}

pub(crate) fn record_captured_request(request: &std::sync::Arc<Request>) {
    let _ = UPLOAD_REQUEST.try_with(|slot| {
        if let UploadRequest::Page { captured, .. } = slot {
            *captured.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(std::sync::Arc::clone(request));
        }
    });
}

async fn storage_scope(runtime: &Runtime, request: Option<&Request>) -> Result<String> {
    if runtime.config.temporary_file_upload.session_binding == UploadSessionBinding::SessionId {
        return laravel::session::csrf_token();
    }
    if let Some(request) = request {
        return runtime.upload_session(request).await;
    }
    let slot = UPLOAD_REQUEST.try_with(Clone::clone).map_err(|_| forbidden())?;
    let request = match slot {
        UploadRequest::Update(head) => head.bodyless()?,
        UploadRequest::Page { head, captured } => {
            let captured = captured
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            match captured {
                Some(request) => request,
                None if runtime.config.bind == crate::BindMode::Strict => return Err(forbidden()),
                None => head.bodyless()?,
            }
        }
    };
    runtime.upload_session(&request).await
}

pub(crate) fn decode_verified<T>(decode: impl FnOnce() -> T) -> T {
    VERIFIED_STATE.sync_scope((), decode)
}

impl ResolvedArguments {
    pub(crate) fn decode<T>(&self, decode: impl FnOnce() -> T) -> T {
        RESOLVED_ARGUMENTS.sync_scope(Self(self.0.clone()), decode)
    }
}

impl<'de> Deserialize<'de> for TemporaryUpload {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        use serde::de::Error as _;
        if VERIFIED_STATE.try_with(|()| ()).is_ok() {
            let StoredUpload { reference, meta } = StoredUpload::deserialize(deserializer)?;
            return Ok(Self { reference, meta });
        }
        let reference = UploadReference::deserialize(deserializer)?;
        let meta = RESOLVED_ARGUMENTS
            .try_with(|resolved| resolved.0.get(&reference).cloned())
            .ok()
            .flatten()
            .ok_or_else(|| D::Error::custom("expected a resolved Oxwire upload reference"))?;
        Ok(Self { reference, meta })
    }
}

impl TemporaryUpload {
    /// The original filename, e.g. `avatar.png`. Never use it as an unchecked storage path.
    ///
    /// ```
    /// # fn label(file: &oxwire::TemporaryUpload) -> String {
    /// format!("Selected: {}", file.client_name())
    /// # }
    /// ```
    pub fn client_name(&self) -> &str {
        &self.meta.name
    }

    /// Verified file length, in bytes.
    ///
    /// ```
    /// # fn size_in_kib(file: &oxwire::TemporaryUpload) -> u64 {
    /// file.size().div_ceil(1024)
    /// # }
    /// ```
    pub fn size(&self) -> u64 {
        self.meta.size
    }

    /// Detected media type, or `application/octet-stream` for unrecognized bytes.
    ///
    /// ```
    /// # fn is_png(file: &oxwire::TemporaryUpload) -> bool {
    /// file.content_type() == "image/png"
    /// # }
    /// ```
    pub fn content_type(&self) -> &str {
        &self.meta.content_type
    }

    /// Copy the file to a generated name in `directory`, e.g. `file.store("avatars").await`.
    ///
    /// ```
    /// # async fn action(file: &oxwire::TemporaryUpload) -> oxwire::Result<String> {
    /// file.store("avatars").await
    /// # }
    /// ```
    pub fn store(&self, directory: impl Into<String>) -> UploadStore<'_> {
        UploadStore {
            file: self,
            directory: directory.into(),
            name: None,
            disk: None,
        }
    }

    /// Copy the file under an application-chosen name, e.g. `file.store_as("avatars", "user.png").await`.
    ///
    /// ```
    /// # async fn action(file: &oxwire::TemporaryUpload) -> oxwire::Result<String> {
    /// file.store_as("avatars", "user-42.png").await
    /// # }
    /// ```
    pub fn store_as(&self, directory: impl Into<String>, name: impl Into<String>) -> UploadStore<'_> {
        UploadStore {
            file: self,
            directory: directory.into(),
            name: Some(name.into()),
            disk: None,
        }
    }

    /// Read the verified temporary file's bytes up to `max_bytes`.
    ///
    /// Returns HTTP 403 if the upload seal is invalid for the active session,
    /// HTTP 404 when the temporary file has already been deleted or expired,
    /// and HTTP 422 when the stored file exceeds `max_bytes` or disagrees
    /// with its validated size metadata.
    ///
    /// ```
    /// # async fn read(file: &oxwire::TemporaryUpload) -> oxwire::Result<Vec<u8>> {
    /// file.bytes(4 * 1024 * 1024).await
    /// # }
    /// ```
    pub async fn bytes(&self, max_bytes: u64) -> Result<Vec<u8>> {
        let config = laravel::config();
        let settings = &config.section::<crate::OxwireConfig>().temporary_file_upload;
        let key = self
            .key_checked(settings, laravel::http::StatusCode::NOT_FOUND)
            .await?;
        let disk = settings.disk()?;
        let meta: Metadata = disk.json(&sidecar(&key)).await.map_err(|error| {
            if error.downcast_ref::<storage::NotFound>().is_some() {
                laravel::abort(404)
            } else {
                error
            }
        })?;
        if meta.size > max_bytes || meta.size != self.meta.size {
            return Err(laravel::abort(422));
        }
        let bytes = disk.get_with_limit(&key, meta.size).await.map_err(|error| {
            if error.downcast_ref::<storage::NotFound>().is_some() {
                laravel::abort(404)
            } else if error.downcast_ref::<storage::TooLarge>().is_some() {
                laravel::abort(422)
            } else {
                error
            }
        })?;
        if bytes.len() as u64 != meta.size {
            return Err(laravel::abort(422));
        }
        Ok(bytes.to_vec())
    }

    /// Delete the temporary file and its validation metadata.
    ///
    /// ```
    /// # async fn action(file: &oxwire::TemporaryUpload) -> oxwire::Result<()> {
    /// file.delete().await
    /// # }
    /// ```
    pub async fn delete(&self) -> Result<()> {
        let config = laravel::config();
        let settings = &config.section::<crate::OxwireConfig>().temporary_file_upload;
        let key = self.key(settings).await?;
        let disk = settings.disk()?;
        disk.delete(&key).await?;
        disk.delete(&sidecar(&key)).await
    }

    async fn key(&self, settings: &UploadConfig) -> Result<String> {
        self.key_checked(settings, laravel::http::StatusCode::FORBIDDEN)
            .await
    }

    async fn key_checked(
        &self,
        settings: &UploadConfig,
        expired_status: laravel::http::StatusCode,
    ) -> Result<String> {
        let runtime = laravel::resolve::<std::sync::Arc<Runtime>>().await?;
        let scope = storage_scope(&runtime, None).await?;
        self.reference
            .key_checked(runtime.keys()?, settings, &scope, expired_status)
    }
}

impl UploadReference {
    fn key(&self, keys: &SnapshotKeys, settings: &UploadConfig, session: &str) -> Result<String> {
        self.key_checked(keys, settings, session, laravel::http::StatusCode::FORBIDDEN)
    }

    fn key_checked(
        &self,
        keys: &SnapshotKeys,
        settings: &UploadConfig,
        session: &str,
        expired_status: laravel::http::StatusCode,
    ) -> Result<String> {
        let (id, expires, _) = parse_handle(&self.handle)?;
        let payload = self.scope.mac("storage", session, id, expires)?;
        if !keys.verify_upload(&payload, &self.seal) {
            return Err(forbidden());
        }
        if now() >= expires {
            return Err(laravel::abort(expired_status));
        }
        Ok(settings.key(id))
    }
}

impl crate::Wire for TemporaryUpload {
    fn shape() -> oxwire_core::__private::Shape {
        oxwire_core::__private::Shape::Upload
    }

    fn read(&self, path: &[&str]) -> std::result::Result<Value, crate::PathError> {
        oxwire_core::__private::leaf_get(self, path)
    }

    fn edit(
        &self,
        _: &[&str],
        _: Option<Value>,
    ) -> std::result::Result<oxwire_core::__private::Edit<Self>, crate::PathError> {
        Err(crate::PathError::Protected)
    }
}

/// A pending copy from temporary storage to a durable disk.
/// ```
/// # async fn save(file: &oxwire::TemporaryUpload) -> oxwire::Result<String> {
/// file.store_as("avatars", "profile.png").disk("public").await
/// # }
/// ```
pub struct UploadStore<'a> {
    file: &'a TemporaryUpload,
    directory: String,
    name: Option<String>,
    disk: Option<String>,
}

impl UploadStore<'_> {
    /// Choose a named destination disk, e.g. `.disk("public")`.
    ///
    /// ```
    /// # async fn action(file: &oxwire::TemporaryUpload) -> oxwire::Result<String> {
    /// file.store("avatars").disk("public").await
    /// # }
    /// ```
    pub fn disk(mut self, disk: impl Into<String>) -> Self {
        self.disk = Some(disk.into());
        self
    }
}

impl<'a> IntoFuture for UploadStore<'a> {
    type Output = Result<String>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send + 'a>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let config = laravel::config();
            let settings = &config.section::<crate::OxwireConfig>().temporary_file_upload;
            let source = settings.disk()?;
            let key = self.file.key(settings).await?;
            let meta: Metadata = source.json(&sidecar(&key)).await?;
            let name = self.name.unwrap_or_else(|| durable_name(&meta));
            let target = storage::disk(self.disk.as_deref().unwrap_or(&config.filesystems.default))?;
            if name.is_empty() || name.contains(['/', '\\']) || matches!(name.as_str(), "." | "..") {
                return Err(laravel::abort(400));
            }
            let directory = self.directory.trim_end_matches('/');
            let destination = if directory.is_empty() {
                name
            } else {
                format!("{directory}/{name}")
            };
            source.copy_to_disk_as(&target, &key, &destination).await?;
            Ok(destination)
        })
    }
}

fn durable_name(meta: &Metadata) -> String {
    let mut name = random_name();
    if let Some(ext) = &meta.extension
        && !ext.is_empty()
        && ext.bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        name.push('.');
        name.push_str(ext);
    }
    name
}

/// A type accepted by an upload field.
pub trait UploadSlot {
    /// Whether single-file selection appends to this field.
    const LIST: bool;
}

impl UploadSlot for Option<TemporaryUpload> {
    const LIST: bool = false;
}

impl UploadSlot for Vec<TemporaryUpload> {
    const LIST: bool = true;
}

/// The component macro's static upload field descriptor.
pub struct UploadField {
    pub(crate) name: &'static str,
    rules: &'static [UploadRule],
    pub(crate) list: bool,
}

impl UploadField {
    /// Declare an upload field's wire name, Rust shape and ingress rules.
    pub const fn new<T: UploadSlot>(name: &'static str, rules: &'static [UploadRule]) -> Self {
        Self {
            name,
            rules,
            list: T::LIST,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
pub(crate) struct Field {
    pub(crate) component: String,
    pub(crate) instance: String,
    pub(crate) field: String,
}

impl Field {
    fn from_memo(memo: &Memo, field: &str) -> Self {
        Self {
            component: memo.name.clone(),
            instance: memo.id.clone(),
            field: field.into(),
        }
    }

    fn from_query(request: &Request) -> Result<Self> {
        let query = crate::url::query(request.uri());
        let get = |key| {
            query
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(forbidden)
        };
        Ok(Self {
            component: get("component")?,
            instance: get("instance")?,
            field: get("field")?,
        })
    }

    pub(crate) fn params(&self) -> [(&str, &str); 3] {
        [
            ("component", &self.component),
            ("instance", &self.instance),
            ("field", &self.field),
        ]
    }

    pub(crate) fn mac(&self, purpose: &str, session: &str, id: &str, expires: u64) -> Result<Vec<u8>> {
        crate::component::action_value((
            purpose,
            session,
            &self.component,
            &self.instance,
            &self.field,
            id,
            expires,
        ))
        .and_then(|value| serde_json::to_vec(&value).map_err(|error| laravel::Error::new(500, error)))
    }
}

fn forbidden() -> laravel::Error {
    laravel::abort(403)
}

fn random_name() -> String {
    use rand::RngExt as _;
    rand::rng()
        .sample_iter(rand::distr::Alphanumeric)
        .take(40)
        .map(char::from)
        .collect()
}

fn now() -> u64 {
    laravel::now().timestamp().as_second().unsigned_abs()
}

fn expiration(seconds: u64) -> Result<laravel::time::Timestamp> {
    let seconds = i64::try_from(seconds).map_err(|error| laravel::Error::new(500, error))?;
    laravel::time::Timestamp::from_second(seconds).map_err(|error| laravel::Error::new(500, error))
}

pub(crate) fn handle(
    keys: &SnapshotKeys,
    purpose: &str,
    scope: &Field,
    session: &str,
    id: &str,
    expires: u64,
) -> Result<String> {
    let tag = keys
        .sign_upload(&scope.mac(purpose, session, id, expires)?)
        .map_err(protocol)?;
    Ok(format!("{id}.{expires}.{tag}"))
}

fn valid_id(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

pub(crate) fn parse_handle(handle: &str) -> Result<(&str, u64, &str)> {
    let (id, claims) = handle.split_once('.').ok_or_else(forbidden)?;
    let (expires, tag) = claims.split_once('.').ok_or_else(forbidden)?;
    if !valid_id(id) || tag.len() != 64 {
        return Err(forbidden());
    }
    let timestamp: u64 = expires.parse().map_err(|_| forbidden())?;
    if expires != timestamp.to_string() {
        return Err(forbidden());
    }
    Ok((id, timestamp, tag))
}

fn verify<'a>(
    keys: &SnapshotKeys,
    purpose: &str,
    scope: &Field,
    session: &str,
    token: &'a str,
) -> Result<&'a str> {
    verify_at(keys, purpose, scope, session, token, now())
}

pub(crate) fn verify_at<'a>(
    keys: &SnapshotKeys,
    purpose: &str,
    scope: &Field,
    session: &str,
    token: &'a str,
    now: u64,
) -> Result<&'a str> {
    let (id, expires, tag) = parse_handle(token)?;
    if !keys.verify_upload(&scope.mac(purpose, session, id, expires)?, tag) || now >= expires {
        return Err(forbidden());
    }
    Ok(id)
}

/// A client file name that S3 direct uploads may carry into a multipart header.
#[cfg(any(feature = "s3", fuzzing))]
pub(crate) fn valid_client_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | '/' | '"'))
}

/// The multipart head that replays a validated S3 object through the framework's file rules.
#[cfg(any(feature = "s3", fuzzing))]
pub(crate) fn multipart_head(boundary: &str, name: &str) -> String {
    format!("--{boundary}\r\nContent-Disposition: form-data; name=\"files[]\"; filename=\"{name}\"\r\n\r\n")
}

fn sidecar(key: &str) -> String {
    format!("{key}.json")
}

fn upload_field<'a>(entry: &'a Registration, name: &str) -> Result<&'a UploadField> {
    entry
        .uploads
        .iter()
        .find(|field| field.name == name)
        .ok_or_else(forbidden)
}

#[derive(Clone)]
struct IngressRules(Vec<UploadRule>);

#[derive(Deserialize, laravel::validation::Validate)]
struct MultipartFiles {
    files: Vec<UploadedFile>,
}

impl ValidatesRequest for MultipartFiles {
    async fn authorize(_: &Request) -> Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, rules: Rules) -> Result<Rules> {
        let definitions = request
            .extension::<IngressRules>()
            .ok_or_else(|| laravel::abort(500))?;
        let mut file = vec![Rule::required(), Rule::file()];
        file.extend(definitions.0.iter().map(|rule| rule.framework()));
        Ok(rules.field("files", [Rule::required()]).each_value("files", file))
    }
}

fn validation_policy(rules: impl IntoIterator<Item = UploadRule>) -> String {
    use sha2::Digest as _;
    let mut hash = sha2::Sha256::new();
    for rule in rules {
        hash.update(format!("{rule:?}\n").as_bytes());
    }
    hex::encode(hash.finalize())
}

async fn metadata(file: &UploadedFile, rules: &[UploadRule]) -> Result<Metadata> {
    let mut content_type = file.content_type().unwrap_or(OCTET_STREAM);
    let mut extension = file.extension();
    if extension.is_none() {
        // Laravel recognizes binary image signatures. SVG is previewable
        // only as an attachment, never as inline active content.
        let mut first = Vec::new();
        tokio::fs::File::open(file.path())
            .await?
            .take(4096)
            .read_to_end(&mut first)
            .await?;
        if looks_like_svg(&first) {
            content_type = "image/svg+xml";
            extension = Some("svg");
        }
    }
    Ok(Metadata {
        policy: validation_policy(rules.iter().copied()),
        name: file.client_name().into(),
        size: file.size(),
        content_type: content_type.into(),
        extension: extension.map(str::to_owned),
    })
}

/// Whether the first bytes of an upload without a recognized binary format are an SVG document.
pub(crate) fn looks_like_svg(first: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(first) else {
        return false;
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let root = text
        .strip_prefix("<?xml")
        .and_then(|s| s.split_once("?>").map(|(_, rest)| rest.trim_start()))
        .unwrap_or(text);
    root.strip_prefix("<svg")
        .and_then(|s| s.chars().next())
        .is_some_and(|c| c.is_ascii_whitespace() || matches!(c, '>' | '/'))
}

#[derive(Clone)]
pub(crate) struct Guard(pub std::sync::Arc<Runtime>);

#[derive(Clone)]
struct AuthorizedUpload {
    scope: Field,
    session: String,
    list: bool,
}

impl laravel::http::Middleware for Guard {
    async fn handle(&self, mut request: Request, next: laravel::http::Next) -> Result<Response> {
        let runtime = &self.0;
        let settings = &runtime.config.temporary_file_upload;
        if runtime.default_upload_throttle {
            rate_limit::attempt(
                &format!("oxwire:upload:{}", request.ip()),
                Limit::per(settings.requests_per_minute, Duration::from_secs(60)),
            )
            .await??;
        }
        if settings.direct() || !request.has_valid_signature() {
            return Err(forbidden());
        }
        let scope = Field::from_query(&request)?;
        let entry = runtime.component(&scope.component).ok_or_else(forbidden)?;
        let field = upload_field(entry, &scope.field)?;
        let query = crate::url::query(request.uri());
        let token = query
            .get("ticket")
            .and_then(Value::as_str)
            .ok_or_else(forbidden)?;
        let session = runtime.upload_session(&request).await?;
        verify(runtime.keys()?, "ingress", &scope, &session, token)?;

        let rules = settings.rules.iter().chain(field.rules).copied().collect();
        request.extensions_mut().insert(IngressRules(rules));
        request.extensions_mut().insert(AuthorizedUpload {
            scope,
            session,
            list: field.list,
        });
        Ok(next.run(request).await)
    }
}

pub(crate) async fn upload(runtime: Inject<std::sync::Arc<Runtime>>, request: Request) -> Result<Response> {
    let AuthorizedUpload { scope, session, list } = request
        .extension::<AuthorizedUpload>()
        .cloned()
        .ok_or_else(forbidden)?;
    let settings = &runtime.config.temporary_file_upload;
    let disk = settings.disk()?;
    let policy = request.extension::<IngressRules>().ok_or_else(forbidden)?;
    let MultipartFiles { files } = request.validate().await?;
    if files.is_empty() || files.len() > if list { MAX_FILES } else { 1 } {
        return Ok((
            laravel::http::StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "message": "Invalid number of uploads.",
                "errors": { "files.0": ["Invalid number of uploads."] }
            })),
        )
            .into_response());
    }
    let expires = now().saturating_add(DAY);
    let mut paths = Vec::with_capacity(files.len());
    for file in files {
        let id = random_name();
        let token = handle(runtime.keys()?, "file", &scope, &session, &id, expires)?;
        let meta = metadata(&file, &policy.0).await?;
        let key = disk.put_file_as(&settings.directory, &file, &id).await?;
        disk.put(&sidecar(&key), serde_json::to_vec(&meta)?).await?;
        paths.push(token);
    }
    Ok(Json(json!({"paths": paths})).into_response())
}

fn preview_allowed(settings: &UploadConfig, meta: &Metadata) -> bool {
    preview_allowed_extension(settings, meta.extension.as_deref())
}

pub(crate) fn preview_allowed_extension(settings: &UploadConfig, extension: Option<&str>) -> bool {
    extension.is_some_and(|ext| {
        settings.preview_mimes.iter().any(|allowed| {
            allowed.eq_ignore_ascii_case(ext) || (ext == "jpg" && allowed.eq_ignore_ascii_case("jpeg"))
        })
    })
}

/// Generate the signed URL of an allowed preview inside a web request.
/// ```
/// # fn avatar(file: &oxwire::TemporaryUpload) -> oxwire::Result<String> {
/// oxwire::temporary_url(file)
/// # }
/// ```
pub fn temporary_url(upload: &TemporaryUpload) -> Result<String> {
    preview_url(&upload.reference, &upload.meta)
}

pub(crate) fn view_preview_url(json: &str) -> Result<String> {
    // Blade computes a URL, not a TemporaryUpload. The preview route
    // authenticates the reference and checks the actual sidecar again.
    let StoredUpload { reference, meta } = serde_json::from_str(json)?;
    preview_url(&reference, &meta)
}

fn preview_url(reference: &UploadReference, meta: &Metadata) -> Result<String> {
    let config = laravel::config();
    let settings = &config.section::<crate::OxwireConfig>().temporary_file_upload;
    if !preview_allowed(settings, meta) {
        return Err(laravel::abort(404));
    }
    // Livewire 4.4.11, TemporaryUploadedFile::temporaryUrl (MIT).
    let expires = now().saturating_add(1800).div_ceil(3600) * 3600;
    let mut params = reference.scope.params().to_vec();
    params.push(("filename", &reference.handle));
    laravel::url::temporary_signed_route(preview, expiration(expires)?, params)
}

/// A verified private file passed to an application preview signer.
///
/// ```
/// # async fn sign(file: oxwire::PreviewFile) -> oxwire::Result<String> {
/// if file.disk_name != "private" || !file.content_type.starts_with("image/") {
///     return Err(laravel::abort(403));
/// }
/// let _label = file.original_name;
/// file.disk.temporary_url(&file.key, file.expires_at).await
/// # }
/// ```
#[non_exhaustive]
pub struct PreviewFile {
    /// Disk selected by the temporary upload configuration.
    pub disk: Disk,
    /// Configured name of the disk, e.g. `"s3"`.
    pub disk_name: String,
    /// Validated disk-relative key, never derived from the client's filename.
    pub key: String,
    /// Original filename for a safe attachment disposition.
    pub original_name: String,
    /// Detected media type, e.g. `"image/png"`.
    pub content_type: String,
    /// Latest permitted expiration of the provider URL.
    pub expires_at: laravel::time::Timestamp,
}

pub(crate) type PreviewSigner =
    dyn Fn(PreviewFile) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send>> + Send + Sync;

pub(crate) async fn preview(runtime: Inject<std::sync::Arc<Runtime>>, request: Request) -> Result<Response> {
    if !request.has_valid_signature() {
        return Err(forbidden());
    }
    let scope = Field::from_query(&request)?;
    let token = request.route("filename").ok_or_else(forbidden)?;
    let session = runtime.upload_session(&request).await?;
    let id = verify(runtime.keys()?, "file", &scope, &session, token)?;
    let settings = &runtime.config.temporary_file_upload;
    let key = settings.key(id);
    let disk = settings.disk()?;
    if !disk.exists(&sidecar(&key)).await? || !disk.exists(&key).await? {
        return Err(laravel::abort(404));
    }
    let meta: Metadata = disk.json(&sidecar(&key)).await.map_err(|error| {
        if error.downcast_ref::<storage::NotFound>().is_some() {
            laravel::abort(404)
        } else {
            error
        }
    })?;
    if !preview_allowed(settings, &meta) {
        return Err(laravel::abort(404));
    }
    // Never delegate active content. An external host might send it inline,
    // without the sandbox and attachment headers of the Oxwire route.
    let active = matches!(
        meta.content_type.as_str(),
        "image/svg+xml" | "text/html" | "application/xhtml+xml"
    );
    if !active && let Some(signer) = &runtime.preview_signer {
        let (_, expires, _) = parse_handle(token)?;
        // Do not let a provider URL outlive either the initiating signed
        // preview URL or the file reference itself.
        let route_expires = crate::url::query(request.uri())
            .get("expires")
            .and_then(Value::as_str)
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(forbidden)?;
        let disk_name = settings
            .disk
            .clone()
            .unwrap_or_else(|| laravel::config().filesystems.default.clone());
        if let Some(url) = signer(PreviewFile {
            disk: disk.clone(),
            disk_name,
            key: key.clone(),
            original_name: meta.name,
            content_type: meta.content_type.clone(),
            expires_at: expiration(expires.min(route_expires))?,
        })
        .await?
        {
            let uri = url.parse::<axum::http::Uri>().map_err(|_| laravel::abort(500))?;
            if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.authority().is_none() {
                return Err(laravel::abort(500));
            }
            let mut response = laravel::http::StatusCode::TEMPORARY_REDIRECT.into_response();
            response
                .headers_mut()
                .insert(header::LOCATION, HeaderValue::from_str(&url)?);
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            response
                .headers_mut()
                .insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
            return Ok(response);
        }
    }
    let file = if settings.direct() || active {
        disk.download(&key)?.name("preview")
    } else {
        disk.response(&key)?
    };
    let mut response = file.content_type(meta.content_type).into_response();
    response
        .headers_mut()
        .insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    response.headers_mut().insert(
        "content-security-policy",
        HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

// Livewire v4.4.11, SupportFileUploads/WithFileUploads.php (MIT).
pub(crate) async fn call(
    entry: &Registration,
    instance: &mut dyn Instance,
    runtime: &Runtime,
    memo: &Memo,
    cx: &mut Cx,
    call: &Call,
) -> Result<Value> {
    let CallParams::Positional(args) = &call.params else {
        return Err(forbidden());
    };
    let Some(name) = args.first().and_then(Value::as_str) else {
        return Err(forbidden());
    };
    let field = upload_field(entry, name)?;
    let field_path = Path::parse(name).map_err(|_| forbidden())?;
    let scope = Field::from_memo(memo, name);
    let session = runtime.upload_session(cx.request()).await?;
    let settings = &runtime.config.temporary_file_upload;
    match (call.method.as_str(), args.as_slice()) {
        ("_startUpload", [_, Value::Array(files), Value::Bool(multiple)]) => {
            if files.is_empty()
                || files.len() > MAX_FILES
                || (!multiple && files.len() != 1)
                || (*multiple && !field.list)
            {
                return Err(forbidden());
            }
            let _ = settings.disk()?;
            let expires = now().saturating_add(settings.upload_minutes().saturating_mul(60));
            #[cfg(feature = "s3")]
            if settings.direct() {
                if *multiple {
                    return Err(laravel::abort_with(
                        422,
                        "S3 direct upload accepts one file per request",
                    ));
                }
                let payload = s3::start(runtime, field, &scope, &session, &files[0], expires).await?;
                cx.dispatch("upload:generatedSignedUrlForS3")
                    .with(json!({"name": name, "payload": payload}))
                    .to_self();
                cx.renderless_call();
                return Ok(Value::Null);
            }
            let ticket = handle(
                runtime.keys()?,
                "ingress",
                &scope,
                &session,
                &random_name(),
                expires,
            )?;
            let mut params = scope.params().to_vec();
            params.push(("ticket", &ticket));
            let url = laravel::url::temporary_signed_route(upload, expiration(expires)?, params)?;
            cx.dispatch("upload:generatedSignedUrl")
                .with(json!({"name": name, "url": url}))
                .to_self();
            cx.renderless_call();
        }
        ("_finishUpload", [_, Value::Array(paths), Value::Bool(multiple), tail @ ..]) => {
            let append = match tail {
                [] => true,
                [Value::Bool(append)] => *append,
                _ => return Err(forbidden()),
            };
            if paths.is_empty()
                || paths.len() > MAX_FILES
                || (!multiple && paths.len() != 1)
                || (*multiple && !field.list)
            {
                return Err(forbidden());
            }
            if settings.direct() && *multiple {
                return Err(forbidden());
            }
            let disk = settings.disk()?;
            let mut uploads = Vec::with_capacity(paths.len());
            let mut names = Vec::with_capacity(paths.len());
            for token in paths {
                let token = token.as_str().ok_or_else(forbidden)?;
                #[cfg(feature = "s3")]
                let finalized;
                #[cfg(feature = "s3")]
                let token = if settings.direct() {
                    finalized = s3::finalize(runtime, field, &scope, &session, token).await?;
                    finalized.as_str()
                } else {
                    token
                };
                let id = verify(runtime.keys()?, "file", &scope, &session, token)?;
                let key = settings.key(id);
                let meta: Metadata = disk.json(&sidecar(&key)).await.map_err(|error| {
                    if error.downcast_ref::<storage::NotFound>().is_some() {
                        forbidden()
                    } else {
                        error
                    }
                })?;
                if meta.policy != validation_policy(settings.rules.iter().chain(field.rules).copied())
                    || !disk.exists(&key).await?
                {
                    return Err(forbidden());
                }
                let (_, expires, _) = parse_handle(token)?;
                let seal_scope = if settings.session_binding == UploadSessionBinding::SessionId {
                    laravel::session::csrf_token()?
                } else {
                    session.clone()
                };
                let proof = scope.mac("storage", &seal_scope, id, expires)?;
                let seal = runtime.keys()?.sign_upload(&proof).map_err(protocol)?;
                uploads.push(crate::component::action_value(TemporaryUpload {
                    reference: UploadReference {
                        handle: token.into(),
                        scope: scope.clone(),
                        seal,
                    },
                    meta,
                })?);
                names.push(token.to_owned());
            }
            let value = if field.list {
                if append || !multiple {
                    let mut old = current_files(instance, &field_path)?;
                    old.append(&mut uploads);
                    uploads = old;
                }
                Value::Array(uploads)
            } else {
                uploads.pop().ok_or_else(forbidden)?
            };
            cx.dispatch("upload:finished")
                .with(json!({"name": name, "tmpFilenames": names}))
                .to_self();
            write(instance, cx, &field_path, name, value).await?;
            clean_after_finish(runtime, settings, &disk).await;
        }
        ("_removeUpload", [_, Value::String(token)]) => {
            let mut values = current_files(instance, &field_path)?;
            let Some(index) = values
                .iter()
                .position(|file| file["handle"].as_str() == Some(token))
            else {
                return Ok(Value::Null);
            };
            verify(runtime.keys()?, "file", &scope, &session, token)?;
            let upload: TemporaryUpload = decode_verified(|| serde_json::from_value(values.remove(index)))?;
            // A repeated finish may have appended this same file twice.
            // Match Livewire's filter and discard every copy, in order.
            values.retain(|file| file["handle"].as_str() != Some(token));
            upload.delete().await?;
            let value = if field.list {
                Value::Array(values)
            } else {
                Value::Null
            };
            cx.dispatch("upload:removed")
                .with(json!({"name": name, "tmpFilename": token}))
                .to_self();
            write(instance, cx, &field_path, name, value).await?;
        }
        ("_uploadErrored", [_, errors, Value::Bool(multiple)]) => {
            cx.dispatch("upload:errored")
                .with(json!({"name": name}))
                .to_self();
            let messages = errors
                .as_str()
                .and_then(|value| serde_json::from_str::<Value>(value).ok())
                .and_then(|mut value| value.get_mut("errors").map(Value::take));
            let mut added = false;
            if let Some(Value::Object(messages)) = messages {
                for (path, list) in messages {
                    let Some(index) = path
                        .strip_prefix("files.")
                        .and_then(|id| id.parse::<usize>().ok())
                    else {
                        continue;
                    };
                    if let Value::Array(list) = list {
                        let path = if *multiple {
                            format!("{name}.{index}")
                        } else {
                            name.to_owned()
                        };
                        for message in list.iter().filter_map(Value::as_str) {
                            cx.add_error(path.clone(), message.replace(&format!("files.{index}"), &path));
                            added = true;
                        }
                    }
                }
            }
            if !added {
                cx.add_error(name.to_owned(), format!("The {name} failed to upload."));
            }
        }
        _ => return Err(forbidden()),
    }
    Ok(Value::Null)
}

// Use only the handle, scope and seal from unsigned action values. Scan
// before serde so nested temporary uploads use the same verified metadata.
pub(crate) async fn resolve_arguments(cx: &Cx, params: &CallParams) -> Result<ResolvedArguments> {
    fn references(value: &Value, found: &mut Vec<UploadReference>) {
        match value {
            Value::Object(object) => {
                if object.contains_key("handle")
                    && object.contains_key("scope")
                    && object.contains_key("seal")
                    && let Ok(reference) = UploadReference::deserialize(value)
                {
                    found.push(reference);
                }
                for value in object.values() {
                    references(value, found);
                }
            }
            Value::Array(values) => {
                for value in values {
                    references(value, found);
                }
            }
            _ => {}
        }
    }

    let mut found = Vec::new();
    match params {
        CallParams::Positional(values) => {
            for value in values {
                references(value, &mut found);
            }
        }
        CallParams::Named(values) => {
            for value in values.values() {
                references(value, &mut found);
            }
        }
    }
    let mut resolved = std::collections::HashMap::new();
    if !found.is_empty() && cx.session().is_some() {
        let runtime = laravel::resolve::<std::sync::Arc<Runtime>>().await?;
        if let Some(entry) = runtime.component(&cx.computed_state.component) {
            let session_id = match runtime.upload_session(cx.request()).await {
                Ok(session_id) => session_id,
                Err(error) if error.status() == laravel::http::StatusCode::FORBIDDEN => {
                    return Ok(ResolvedArguments(std::sync::Arc::new(resolved)));
                }
                Err(error) => return Err(error),
            };
            let settings = &runtime.config.temporary_file_upload;
            let seal_scope = if settings.session_binding == UploadSessionBinding::SessionId {
                laravel::session::csrf_token()?
            } else {
                session_id.clone()
            };
            let keys = runtime.keys()?;
            for reference in found {
                let scope = &reference.scope;
                if scope.component != cx.computed_state.component
                    || scope.instance != cx.computed_state.id
                    || resolved.contains_key(&reference)
                {
                    continue;
                }
                let Ok(field) = upload_field(entry, &scope.field) else {
                    continue;
                };
                if verify(keys, "file", scope, &session_id, &reference.handle).is_err() {
                    continue;
                }
                let Ok(key) = reference.key(keys, settings, &seal_scope) else {
                    continue;
                };
                let disk = settings.disk()?;
                let meta: Metadata = match disk.json(&sidecar(&key)).await {
                    Ok(meta) => meta,
                    Err(error) if error.downcast_ref::<storage::NotFound>().is_some() => continue,
                    Err(error) => return Err(error),
                };
                if meta.policy == validation_policy(settings.rules.iter().chain(field.rules).copied())
                    && disk.exists(&key).await?
                {
                    resolved.insert(reference, meta);
                }
            }
        }
    }
    Ok(ResolvedArguments(resolved.into()))
}

// Only re-check files which were validated at ingress. Never reinterpret an
// arbitrary client value as an UploadedFile or read its indicated path.
pub(crate) async fn validate_metadata(
    cx: &mut Cx,
    input: &crate::component::Props,
    only: Option<&str>,
    prefix: &str,
) -> Result<bool> {
    if !prefix.is_empty() {
        return Ok(true);
    }
    let runtime = laravel::resolve::<std::sync::Arc<Runtime>>().await?;
    let Some(entry) = runtime.component(&cx.computed_state.component) else {
        return Ok(true);
    };
    let mut valid = true;
    for field in entry
        .uploads
        .iter()
        .filter(|field| only.is_none_or(|name| name == field.name))
    {
        let Some(value) = input.get(field.name).filter(|value| !value.is_null()) else {
            continue;
        };
        let files = value
            .as_array()
            .map_or_else(|| std::slice::from_ref(value), Vec::as_slice);
        let mut field_valid = true;
        for value in files {
            let check = async {
                let file: TemporaryUpload = decode_verified(|| serde_json::from_value(value.clone()))?;
                if file.reference.scope.field != field.name
                    || file.reference.scope.instance != cx.computed_state.id
                {
                    return Ok(false);
                }
                let settings = &runtime.config.temporary_file_upload;
                let disk = settings.disk()?;
                let key = file.key(settings).await?;
                let valid: Metadata = disk.json(&sidecar(&key)).await?;
                Ok::<_, laravel::Error>(
                    valid == file.meta
                        && valid.policy
                            == validation_policy(settings.rules.iter().chain(field.rules).copied())
                        && disk.exists(&key).await?,
                )
            };
            match check.await {
                Ok(true) => {}
                Ok(false) => field_valid = false,
                Err(error)
                    if error.status() == 403 || error.downcast_ref::<storage::NotFound>().is_some() =>
                {
                    field_valid = false;
                }
                Err(error) => return Err(error),
            }
        }
        if !field_valid {
            valid = false;
            cx.add_error(field.name, format!("The {} failed to upload.", field.name));
        }
    }
    Ok(valid)
}

fn current_files(instance: &dyn Instance, path: &Path<'_>) -> Result<Vec<Value>> {
    Ok(match instance.get(path).map_err(|err| protocol(err.into()))? {
        Value::Array(files) => files,
        Value::Null => Vec::new(),
        file => vec![file],
    })
}

async fn write(
    instance: &mut dyn Instance,
    cx: &mut Cx,
    path: &Path<'_>,
    name: &str,
    value: Value,
) -> Result<()> {
    instance.hook(Lifecycle::Updating(path, &value), cx).await?;
    decode_verified(|| instance.seed(name, value.clone()))?;
    crate::component::finish_write(instance, path, value, cx).await
}

async fn clean_after_finish(runtime: &Runtime, settings: &UploadConfig, disk: &Disk) {
    if !settings.cleanup || settings.direct() {
        return;
    }
    {
        let mut last = runtime
            .upload_cleanup_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if last.is_some_and(|last| last.elapsed() < Duration::from_secs(60)) {
            return;
        }
        *last = Some(Instant::now());
    }
    // A housekeeping failure must not discard a successfully validated upload.
    if let Err(error) = clean_expired(settings, disk).await {
        tracing::warn!(status = %error.status(), "Oxwire temporary upload cleanup failed");
    }
}

async fn clean_expired(settings: &UploadConfig, disk: &Disk) -> Result<usize> {
    use futures_util::TryStreamExt as _;
    if !disk.directory_exists(&settings.directory).await? {
        return Ok(0);
    }
    let cutoff = SystemTime::now() - Duration::from_secs(DAY);
    let mut files = disk.files(&settings.directory);
    let mut removed = 0;
    while let Some(file) = files.try_next().await? {
        let name = file.rsplit('/').next().unwrap_or_default();
        if !valid_id(name.strip_suffix(".json").unwrap_or(name)) {
            continue;
        }
        match disk.last_modified(&file).await {
            Ok(Some(modified)) if modified < cutoff => match disk.delete(&file).await {
                Ok(()) => removed += 1,
                Err(error) if error.downcast_ref::<storage::NotFound>().is_some() => {}
                Err(error) => return Err(error),
            },
            Ok(_) => {}
            Err(error) if error.downcast_ref::<storage::NotFound>().is_some() => {}
            Err(error) => return Err(error),
        }
    }
    Ok(removed)
}

/// Remove expired files from the private temporary upload directory.
#[derive(clap::Parser)]
#[command(name = "oxwire:clean-uploads")]
pub(crate) struct CleanUploads;

#[laravel::console::command]
impl CleanUploads {
    async fn handle(self, console: &mut Console) -> Result<()> {
        let config = laravel::config();
        let settings = &config.section::<crate::OxwireConfig>().temporary_file_upload;
        if !settings.cleanup || settings.direct() {
            return Ok(());
        }
        let removed = clean_expired(settings, &settings.disk()?).await?;
        console.info(format!("Removed {removed} expired temporary upload entries."));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_decode_uses_resolved_metadata_at_every_depth() -> Result<()> {
        #[derive(Deserialize)]
        struct Nested {
            files: Vec<TemporaryUpload>,
        }

        let reference = UploadReference {
            handle: "reference".into(),
            scope: Field {
                component: "form".into(),
                instance: "instance".into(),
                field: "photo".into(),
            },
            seal: "seal".into(),
        };
        let verified = Metadata {
            policy: "policy".into(),
            name: "original.png".into(),
            size: 64,
            content_type: "image/png".into(),
            extension: Some("png".into()),
        };
        let mut value = serde_json::to_value(&reference)?;
        value["meta"] = json!({"size": 1, "content_type": "text/plain", "extension": "txt"});
        assert!(serde_json::from_value::<TemporaryUpload>(value.clone()).is_err());
        let resolved = ResolvedArguments(
            [(reference, verified.clone())]
                .into_iter()
                .collect::<std::collections::HashMap<_, _>>()
                .into(),
        );
        let file: TemporaryUpload = resolved.decode(|| serde_json::from_value(value.clone()))?;
        assert_eq!(file.size(), 64);
        assert_eq!(file.content_type(), "image/png");
        let nested: Nested = resolved.decode(|| serde_json::from_value(json!({"files": [value]})))?;
        assert_eq!(nested.files[0].meta, verified);
        assert!(durable_name(&nested.files[0].meta).ends_with(".png"));
        let signed_state: TemporaryUpload =
            decode_verified(|| serde_json::from_value(serde_json::to_value(file)?))?;
        assert_eq!(signed_state.meta, verified);
        Ok(())
    }

    #[tokio::test]
    async fn upload_handles_only_authenticate_in_their_original_scope() -> Result<()> {
        laravel::Application::configure()
            .replace_env(laravel::config::Env::default())
            .create()
            .scope(async || check_handles())
            .await
    }

    fn check_handles() -> Result<()> {
        let keys = SnapshotKeys::new(&[1; 32], &[]).map_err(protocol)?;
        let scope = Field {
            component: "avatar".into(),
            instance: "one".into(),
            field: "photo".into(),
        };
        let id = random_name();
        let token = handle(&keys, "file", &scope, "session", &id, u64::MAX)?;
        assert_eq!(verify(&keys, "file", &scope, "session", &token)?, id);
        assert!(verify(&keys, "file", &scope, "other", &token).is_err());
        assert!(verify(&keys, "ingress", &scope, "session", &token).is_err());
        assert!(
            verify(
                &keys,
                "file",
                &Field {
                    instance: "two".into(),
                    ..scope.clone()
                },
                "session",
                &token
            )
            .is_err()
        );
        assert!(
            verify(
                &keys,
                "file",
                &Field {
                    field: "other".into(),
                    ..scope.clone()
                },
                "session",
                &token
            )
            .is_err()
        );
        assert!(verify(&keys, "file", &scope, "session", &token[..token.len() - 1]).is_err());
        assert!(
            verify(
                &keys,
                "file",
                &scope,
                "session",
                &handle(&keys, "file", &scope, "session", &id, 1)?
            )
            .is_err()
        );
        assert!(parse_handle(&format!("../{token}")).is_err());
        Ok(())
    }
    #[tokio::test]
    async fn local_cleanup_preserves_recent_and_unrelated_files() -> Result<()> {
        use laravel::testing::MakesConsoleRequests as _;
        struct Directory(std::path::PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = Directory(std::env::temp_dir().join(format!("oxwire-clean-{}", random_name())));
        let directory = root.0.join("oxwire-tmp");
        std::fs::create_dir_all(&directory)?;
        let expired = directory.join("E".repeat(40));
        let expired_sidecar = expired.with_extension("json");
        let recent = directory.join("R".repeat(40));
        let unrelated = directory.join("unrelated.txt");
        let old = std::time::SystemTime::now() - Duration::from_secs(DAY * 2);
        for path in [&expired, &expired_sidecar, &unrelated] {
            std::fs::File::create(path)?.set_modified(old)?;
        }
        std::fs::File::create(&recent)?;
        for cleanup in [false, true] {
            let storage = root.0.clone();
            let app = laravel::Application::configure()
                .replace_env(laravel::config::Env::default())
                .with_env("APP_ENV", "testing")
                .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
                .with_providers(|providers| {
                    providers.add(crate::OxwireServiceProvider::default());
                })
                .with_config(move |config, _| {
                    config
                        .filesystems
                        .add_disk("local", laravel::config::filesystems::LocalDisk::new(&storage));
                    config
                        .section_mut::<crate::OxwireConfig>()
                        .temporary_file_upload
                        .cleanup = cleanup;
                })
                .create();
            app.command("oxwire:clean-uploads").await.assert_successful();
            if !cleanup {
                assert!(expired.is_file() && expired_sidecar.is_file());
            }
        }
        assert!(!expired.exists() && !expired_sidecar.exists());
        assert!(recent.is_file() && unrelated.is_file());
        Ok(())
    }
}
