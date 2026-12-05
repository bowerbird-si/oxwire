use axum::body::Body;
use serde::Deserialize;

use super::*;

/// What the client told us at start. The name is presentation only. The
/// object's length and media type are always determined after the PUT.
#[derive(Deserialize)]
struct Reported {
    name: String,
}

fn staging(settings: &UploadConfig, id: &str) -> String {
    format!("{}/incoming/{id}", settings.directory.trim_end_matches('/'))
}

pub(super) async fn start(
    keys: &SnapshotKeys,
    scope: &Field,
    session: &str,
    settings: &UploadConfig,
    file: &Value,
    expires: u64,
) -> Result<Value> {
    let file: Reported = serde_json::from_value(file.clone()).map_err(|_| forbidden())?;
    if file.name.is_empty()
        || file.name.len() > 255
        || file
            .name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | '/' | '"'))
    {
        return Err(forbidden());
    }
    let disk = settings.disk()?;
    let id = random_name();
    let path = staging(settings, &id);
    let signed = disk.temporary_upload_url(&path, expiration(expires)?).await?;
    // A PUT may start just before its URL expires, then take longer to
    // finish. Keep the finalization ticket valid for the staging TTL.
    let handle = handle(keys, "staging", scope, session, &id, now().saturating_add(DAY))?;
    // Neither the incoming presigned PUT nor its path allows writing this
    // sibling key. It supplies the original filename only.
    disk.put(&sidecar(&path), serde_json::to_vec(&file.name)?).await?;
    let mut headers = serde_json::Map::new();
    for (name, value) in &signed.headers {
        if name != header::HOST {
            headers.insert(
                name.as_str().into(),
                json!(value.to_str().map_err(|_| laravel::abort(500))?),
            );
        }
    }
    Ok(json!({"path": handle, "url": signed.url, "headers": headers}))
}

pub(super) async fn finalize(
    runtime: &Runtime,
    field: &UploadField,
    scope: &Field,
    session: &str,
    token: &str,
) -> Result<String> {
    let settings = &runtime.config.temporary_file_upload;
    let id = verify(runtime.keys()?, "staging", scope, session, token)?;
    let incoming = staging(settings, id);
    let disk = settings.disk()?;
    let name: String = disk.json(&sidecar(&incoming)).await.map_err(upload_missing)?;
    let limit = settings
        .rules
        .iter()
        .chain(field.rules)
        .filter_map(|rule| match rule {
            UploadRule::MaxKilobytes(size) => Some((*size as u64).saturating_mul(1024)),
            _ => None,
        })
        .min()
        .unwrap_or(settings.max_direct_bytes)
        .min(settings.max_direct_bytes);
    let head = disk.metadata(&incoming).await.map_err(upload_missing)?;
    if head.size > limit {
        return Err(laravel::abort(422));
    }
    // Never use the HEAD metadata as proof of the subsequent GET. Read a
    // bounded byte stream, validate that exact body and copy only those
    // bytes to a new private key not covered by the browser's PUT URL.
    let bytes = disk
        .get_with_limit(&incoming, limit)
        .await
        .map_err(upload_missing)?;
    let rules = settings
        .rules
        .iter()
        .chain(field.rules)
        .copied()
        .collect::<Vec<_>>();
    let file = uploaded_file(&name, bytes.as_ref(), rules.clone()).await?;
    let meta = metadata(&file, &rules).await?;
    let id = random_name();
    let key = disk.put_file_as(&settings.directory, &file, &id).await?;
    disk.put(&sidecar(&key), serde_json::to_vec(&meta)?).await?;
    // Revoking the metadata prevents sequential finalization replays, even
    // though the bearer PUT may be reused until its own expiration.
    disk.delete(&sidecar(&incoming)).await?;
    disk.delete(&incoming).await?;
    handle(
        runtime.keys()?,
        "file",
        scope,
        session,
        &id,
        now().saturating_add(DAY),
    )
}

fn upload_missing(error: laravel::Error) -> laravel::Error {
    if error.downcast_ref::<storage::NotFound>().is_some() {
        forbidden()
    } else {
        error
    }
}

async fn uploaded_file(name: &str, bytes: &[u8], rules: Vec<UploadRule>) -> Result<UploadedFile> {
    // The facade has no UploadedFile constructor. Pass the server-read bytes
    // through the same public multipart parser and file validation path used
    // for a local upload. A random boundary cannot be chosen by the browser.
    let boundary = random_name();
    let head = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"files[]\"; filename=\"{name}\"\r\n\r\n"
    );
    let tail = format!("\r\n--{boundary}--\r\n");
    let mut body = Vec::with_capacity(head.len() + bytes.len() + tail.len());
    body.extend_from_slice(head.as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(tail.as_bytes());
    let mut request = Request::from_http(
        axum::http::Request::post("/")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header(header::ACCEPT, "application/json")
            .body(Body::from(body))?,
    );
    request.extensions_mut().insert(IngressRules(rules));
    request.load_input().await?;
    let MultipartFiles { mut files } = match request.validate().await {
        Ok(files) => files,
        Err(laravel::validation::ValidationError::Invalid(_)) => {
            // The original Livewire update is not a form submit. Do not
            // allow Laravel's form error renderer to redirect the update.
            return Err(laravel::abort_with(422, "Temporary upload failed validation"));
        }
        Err(laravel::validation::ValidationError::Failed(error)) => return Err(error),
    };
    files.pop().ok_or_else(forbidden)
}

pub(super) fn disk(settings: &UploadConfig) -> Option<laravel::config::filesystems::S3Disk> {
    let config = laravel::config();
    let name = settings.disk.as_deref().unwrap_or(&config.filesystems.default);
    match config.filesystems.disks.get(name) {
        Some(DiskConfig::S3(disk)) => Some(disk.clone()),
        _ => None,
    }
}

/// Configure cleanup for this application's temporary-upload prefix.
#[derive(clap::Parser)]
#[command(name = "oxwire:configure-s3-upload-cleanup")]
pub(crate) struct ConfigureCleanup;

#[laravel::console::command]
impl ConfigureCleanup {
    async fn handle(self, console: &mut Console) -> Result<()> {
        let config = laravel::config();
        let settings = &config.section::<crate::OxwireConfig>().temporary_file_upload;
        let s3 =
            disk(settings).ok_or_else(|| laravel::Error::msg("select an S3 temporary upload disk first"))?;
        let prefix = settings.directory.trim_matches('/');
        if prefix.is_empty() || prefix.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return Err(laravel::Error::msg("use a dedicated temporary upload prefix"));
        }
        let client = admin_client(&s3).await;
        configure_cleanup(&client, &s3.bucket, &format!("{prefix}/")).await?;
        console.info("Temporary S3 uploads now expire after one day.");
        Ok(())
    }
}

async fn admin_client(disk: &laravel::config::filesystems::S3Disk) -> aws_sdk_s3::Client {
    use aws_sdk_s3::config::{Credentials, Region};
    use aws_smithy_http_client::tls::{Provider, rustls_provider::CryptoMode};

    let mut config = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .region(Region::new(disk.region.clone()))
        .http_client(
            aws_smithy_http_client::Builder::new()
                .tls_provider(Provider::Rustls(CryptoMode::Ring))
                .build_https(),
        );
    if let Some(keys) = &disk.credentials {
        config = config.credentials_provider(Credentials::new(
            &keys.access_key,
            &keys.secret_key,
            keys.session_token.clone(),
            None,
            "upload-disk",
        ));
    }
    let sdk = config.load().await;
    let mut config = aws_sdk_s3::config::Builder::from(&sdk).force_path_style(disk.path_style);
    if let Some(endpoint) = &disk.endpoint {
        config = config.endpoint_url(endpoint);
    }
    aws_sdk_s3::Client::from_conf(config.build())
}

async fn configure_cleanup(client: &aws_sdk_s3::Client, bucket: &str, prefix: &str) -> Result<()> {
    use aws_sdk_s3::types::{
        AbortIncompleteMultipartUpload, BucketLifecycleConfiguration, ExpirationStatus, LifecycleExpiration,
        LifecycleRule, LifecycleRuleFilter, NoncurrentVersionExpiration,
    };
    use sha2::Digest as _;
    let id = format!("oxwire-uploads-{:x}", sha2::Sha256::digest(prefix.as_bytes()));
    let mut rules = match client
        .get_bucket_lifecycle_configuration()
        .bucket(bucket)
        .send()
        .await
    {
        Ok(config) => config.rules.unwrap_or_default(),
        Err(error)
            if error.as_service_error().and_then(|error| error.meta().code())
                == Some("NoSuchLifecycleConfiguration") =>
        {
            Vec::new()
        }
        Err(error) => return Err(laravel::Error::new(500, error)),
    };
    rules.retain(|rule| rule.id() != Some(&id));
    rules.push(
        LifecycleRule::builder()
            .id(id)
            .status(ExpirationStatus::Enabled)
            .filter(LifecycleRuleFilter::builder().prefix(prefix).build())
            .expiration(LifecycleExpiration::builder().days(1).build())
            .noncurrent_version_expiration(NoncurrentVersionExpiration::builder().noncurrent_days(1).build())
            .abort_incomplete_multipart_upload(
                AbortIncompleteMultipartUpload::builder()
                    .days_after_initiation(1)
                    .build(),
            )
            .build()
            .map_err(|error| laravel::Error::new(500, error))?,
    );
    let config = BucketLifecycleConfiguration::builder()
        .set_rules(Some(rules))
        .build()
        .map_err(|error| laravel::Error::new(500, error))?;
    client
        .put_bucket_lifecycle_configuration()
        .bucket(bucket)
        .lifecycle_configuration(config)
        .send()
        .await
        .map_err(|error| laravel::Error::new(500, error))?;
    Ok(())
}
