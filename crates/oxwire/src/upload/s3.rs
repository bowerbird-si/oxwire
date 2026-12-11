use axum::body::Body;
use serde::Deserialize;

use super::*;

// The name is presentation only. The claimed length constrains the PUT,
// but finalization still checks the actual length and detected file type.
#[derive(Deserialize, Serialize)]
struct Reported {
    name: String,
    size: u64,
}

fn size_limit(settings: &UploadConfig, field: &UploadField) -> u64 {
    settings
        .rules
        .iter()
        .chain(field.rules)
        .filter_map(|rule| match rule {
            UploadRule::MaxKilobytes(size) => Some((*size as u64).saturating_mul(1024)),
            _ => None,
        })
        .min()
        .unwrap_or(settings.max_direct_bytes)
        .min(settings.max_direct_bytes)
}

fn declared_file(settings: &UploadConfig, field: &UploadField, value: &Value) -> Result<Reported> {
    let file = Reported::deserialize(value).map_err(|_| forbidden())?;
    if !valid_client_name(&file.name) {
        return Err(forbidden());
    }
    if file.size > size_limit(settings, field) {
        return Err(laravel::abort_with(
            422,
            "Temporary upload exceeds the size limit",
        ));
    }
    if settings.rules.iter().chain(field.rules).any(|rule| {
        matches!(rule, UploadRule::MinKilobytes(size) if file.size < (*size as u64).saturating_mul(1024))
    }) {
        return Err(laravel::abort_with(
            422,
            "Temporary upload is below the minimum size",
        ));
    }
    Ok(file)
}

fn staging(settings: &UploadConfig, id: &str) -> String {
    format!("{}/incoming/{id}", settings.directory.trim_end_matches('/'))
}

pub(super) async fn start(
    runtime: &Runtime,
    field: &UploadField,
    scope: &Field,
    session: &str,
    file: &Value,
    expires: u64,
) -> Result<Value> {
    let settings = &runtime.config.temporary_file_upload;
    let file = declared_file(settings, field, file)?;
    rate_limit::attempt(
        &format!("oxwire:s3-upload:{session}"),
        Limit::per(settings.requests_per_minute, Duration::from_secs(60)),
    )
    .await??;

    let s3 = self::disk(settings).ok_or_else(forbidden)?;
    let disk = settings.disk()?;
    let id = random_name();
    let path = staging(settings, &id);
    let client = runtime.upload_s3.get_or_init(|| s3_client(&s3)).await;
    let duration = Duration::from_secs(expires.saturating_sub(now()));
    let config = aws_sdk_s3::presigning::PresigningConfig::expires_in(duration)
        .map_err(|error| laravel::Error::new(500, error))?;
    let length = i64::try_from(file.size).map_err(|_| laravel::abort(422))?;
    let signed = client
        .put_object()
        .bucket(&s3.bucket)
        .key(&path)
        .content_length(length)
        .presigned(config)
        .await
        .map_err(|error| laravel::Error::new(500, error))?;

    // Fail closed if the signer stops covering the length. The browser
    // supplies Content-Length for the File body automatically.
    let uri: axum::http::Uri = signed
        .uri()
        .parse()
        .map_err(|error| laravel::Error::new(500, error))?;
    let query = crate::url::query(&uri);
    if !query
        .get("X-Amz-SignedHeaders")
        .and_then(Value::as_str)
        .is_some_and(|headers| headers.split(';').any(|header| header == "content-length"))
    {
        return Err(laravel::abort_with(
            500,
            "S3 upload signer omitted Content-Length",
        ));
    }
    // A PUT may start just before its URL expires, then take longer to
    // finish. Keep the finalization ticket valid for the staging TTL.
    let handle = handle(
        runtime.keys()?,
        "staging",
        scope,
        session,
        &id,
        now().saturating_add(DAY),
    )?;
    // The PUT grants access only to the object, not this sibling.
    disk.put(&sidecar(&path), serde_json::to_vec(&file)?).await?;
    let headers: serde_json::Map<String, Value> = signed
        .headers()
        .filter(|(name, _)| {
            !name.eq_ignore_ascii_case("host") && !name.eq_ignore_ascii_case("content-length")
        })
        .map(|(name, value)| (name.to_owned(), json!(value)))
        .collect();
    Ok(json!({"path": handle, "url": signed.uri(), "headers": headers}))
}

pub(super) async fn finalize(
    runtime: &Runtime,
    field: &UploadField,
    scope: &Field,
    sessions: &UploadSessions,
    token: &str,
) -> Result<String> {
    let settings = &runtime.config.temporary_file_upload;
    let id = verify_sessions(runtime.keys()?, "staging", scope, sessions, token)?;
    let incoming = staging(settings, id);
    let disk = settings.disk()?;
    let file: Reported = disk.json(&sidecar(&incoming)).await.map_err(upload_missing)?;
    let limit = size_limit(settings, field);
    let head = disk.metadata(&incoming).await.map_err(upload_missing)?;
    if head.size != file.size || head.size > limit {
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
    if bytes.len() as u64 != file.size {
        return Err(laravel::abort(422));
    }
    let file = uploaded_file(&file.name, bytes.as_ref(), rules.clone()).await?;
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
        &sessions.current,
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
    let head = multipart_head(&boundary, name);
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
        let client = s3_client(&s3).await;
        configure_cleanup(&client, &s3.bucket, &format!("{prefix}/")).await?;
        console.info("Temporary S3 uploads now expire after one day.");
        Ok(())
    }
}

async fn s3_client(disk: &laravel::config::filesystems::S3Disk) -> aws_sdk_s3::Client {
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
    let id = format!(
        "oxwire-uploads-{}",
        hex::encode(sha2::Sha256::digest(prefix.as_bytes()))
    );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_upload_size_uses_the_strictest_inclusive_minimum() -> Result<()> {
        let global = UploadConfig {
            rules: vec![UploadRule::MinKilobytes(2)],
            ..Default::default()
        };
        let field = UploadField::new::<Option<TemporaryUpload>>("photo", &[UploadRule::MinKilobytes(1)]);
        for (settings, minimum) in [(&global, 2048), (&UploadConfig::default(), 1024)] {
            let file = |size| json!({"name": "photo.png", "size": size});
            let Err(error) = declared_file(settings, &field, &file(minimum - 1)) else {
                panic!("accepted a declaration below the minimum");
            };
            assert_eq!(error.status().as_u16(), 422);
            assert_eq!(declared_file(settings, &field, &file(minimum))?.size, minimum);
        }
        Ok(())
    }

    #[test]
    fn declared_upload_size_uses_the_strictest_cap() -> Result<()> {
        let settings = UploadConfig {
            max_direct_bytes: 4096,
            ..Default::default()
        };
        let field = UploadField::new::<Option<TemporaryUpload>>("photo", &[UploadRule::MaxKilobytes(1)]);
        assert_eq!(
            declared_file(&settings, &field, &json!({"name": "photo.png", "size": 1024}))?.size,
            1024
        );
        let Err(error) = declared_file(&settings, &field, &json!({"name": "photo.png", "size": 1025})) else {
            panic!("accepted a declaration above the field's limit");
        };
        assert_eq!(error.status().as_u16(), 422);
        let stricter = UploadConfig {
            max_direct_bytes: 512,
            ..settings
        };
        assert_eq!(size_limit(&stricter, &field), 512);
        Ok(())
    }
}
