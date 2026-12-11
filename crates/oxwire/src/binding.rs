use futures_util::future::BoxFuture;
use laravel::{auth::Authenticatable, http::Request};
use serde_json::Value;

use crate::{BindMode, Error, Result, component::protocol, guard::GuardSource, provider::Runtime};

const SECRET: &str = "_oxwire_bind";
pub(crate) type User = for<'a> fn(&'a Request) -> BoxFuture<'a, Result<Option<Value>>>;
pub(crate) type Tenant = fn(&Request) -> Result<Option<String>>;

// Laravel does not expose a type-erased principal through its facade yet:
// https://github.com/laravel/rust-framework/issues/920
pub(crate) fn user<U: Authenticatable>(request: &Request) -> BoxFuture<'_, Result<Option<Value>>> {
    Box::pin(async move {
        if !crate::runtime::user_callback_async(async { request.authenticated().await }).await?? {
            return Ok(None);
        }
        let user = crate::runtime::user_callback_async(async { request.user::<U>().await })
            .await??
            .ok_or_else(|| {
                laravel::abort_with(500, "Oxwire strict binding user type does not match the request")
            })?;
        let id = crate::runtime::user_callback(|| user.auth_id())?;
        let value =
            crate::runtime::user_callback(|| serde_json::to_value((std::any::type_name::<U>(), id)))??;
        Ok(Some(value))
    })
}

impl Runtime {
    async fn binding_scope(&self, request: &Request, mount: bool) -> Result<Vec<u8>> {
        let session = request.session()?;
        // Resolve auth before reading or writing: remember-me may migrate the
        // session, and a password change may invalidate it.
        let strict = if self.config.bind == BindMode::Strict {
            let resolve = self.binding_user.ok_or_else(|| laravel::abort(500))?;
            let user = crate::runtime::user_callback_async(async { resolve(request).await }).await??;
            let tenant = self
                .binding_tenant
                .map(|resolve| crate::runtime::user_callback(|| resolve(request))?)
                .transpose()?
                .flatten();
            Some((user, tenant))
        } else {
            None
        };
        let secret = match session.get::<String>(SECRET) {
            Some(secret) => secret,
            None if mount => {
                // Both values already exist when concurrent requests start
                // with the same session cookie. Include the CSRF token so a
                // destroyed store-backed ID cannot recreate an older secret.
                let seed = format!("{}:{}", session.id(), session.token());
                let secret = self.keys()?.binding_secret(seed.as_bytes()).map_err(protocol)?;
                session.put(SECRET, &secret);
                secret
            }
            None => return Err(protocol(Error::Snapshot)),
        };
        match strict {
            None => Ok(secret.into_bytes()),
            Some((user, tenant)) => Ok(serde_json::to_vec(&(secret, user, tenant))?),
        }
    }

    pub(crate) async fn bind_mount(&self, source: GuardSource<'_>) -> Result<Option<String>> {
        if self.config.bind == BindMode::Off {
            return Ok(None);
        }
        let request = source.request()?;
        let scope = self.binding_scope(&request, true).await?;
        Ok(Some(self.keys()?.sign_binding(&scope).map_err(protocol)?))
    }

    pub(crate) async fn check_binding(&self, request: &Request, tag: Option<&str>) -> Result<Option<String>> {
        let tag = tag.ok_or_else(|| protocol(Error::Snapshot))?;
        let scope = self.binding_scope(request, false).await?;
        let keys = self.keys()?;
        if !keys.verify_binding(&scope, tag) {
            return Err(protocol(Error::Snapshot));
        }
        // Rotate the binding along with the snapshot checksum.
        Ok(Some(keys.sign_binding(&scope).map_err(protocol)?))
    }

    /// Stable, key-independent scope binding temporary upload tickets, handles,
    /// previews, and S3 rate limits to the active session.
    ///
    /// Under [`crate::UploadSessionBinding::SessionId`] (the default in 0.2.x),
    /// this returns Laravel's storage `session.id()`, preserving wire
    /// compatibility with 0.2.1 across rolling deployments.
    ///
    /// Under [`crate::UploadSessionBinding::SessionBinding`], this hashes the
    /// persisted `_oxwire_bind` secret and current CSRF token (plus the
    /// authenticated principal in `BindMode::Strict`), supporting cookie-free
    /// `SessionSeed` hosts while keeping raw secrets out of rate-limit keys and
    /// revoking Oxwire-verified tickets, handles, and previews on session
    /// invalidation, CSRF rotation, binding rotation, or user switches.
    ///
    /// Standalone `/upload` and `/preview/{filename}` routes do not run
    /// `update_middleware` or carry parameterized `update_uri` segments, so
    /// `binding_tenant` is not included here; tenant switches still block all
    /// component upload actions via strict snapshot verification, and already
    /// issued S3 PUT or provider preview URLs remain bearer URLs until expiry.
    pub(crate) async fn upload_session(&self, request: &Request) -> Result<String> {
        use sha2::Digest as _;

        let session = request.session().map_err(|_| laravel::abort(403))?;
        if self.config.temporary_file_upload.session_binding == crate::UploadSessionBinding::SessionId {
            return Ok(session.id());
        }
        if self.config.bind == BindMode::Off {
            return Err(laravel::abort_with(
                500,
                "Oxwire UploadSessionBinding::SessionBinding requires BindMode::Session or BindMode::Strict",
            ));
        }
        let user = if self.config.bind == BindMode::Strict {
            let resolve = self.binding_user.ok_or_else(|| laravel::abort(500))?;
            Some(crate::runtime::user_callback_async(async { resolve(request).await }).await??)
        } else {
            None
        };
        let secret = session.get::<String>(SECRET).ok_or_else(|| laravel::abort(403))?;
        let token = session.token();
        let encoded = match user {
            None => serde_json::to_vec(&(secret, token))?,
            Some(user) => serde_json::to_vec(&(secret, token, user))?,
        };
        let mut digest = sha2::Sha256::new();
        digest.update(b"oxwire:upload-session:v1\0");
        digest.update(&encoded);
        Ok(hex::encode(digest.finalize()))
    }
}
