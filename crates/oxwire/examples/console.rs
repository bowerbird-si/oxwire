//! Loopback fixture for exercising the real Laravel console command registrations.

use laravel::{Application, config::Env};
use oxwire::OxwireServiceProvider;

fn main() -> std::process::ExitCode {
    Application::configure()
        .replace_env(Env::default())
        .with_env("APP_ENV", "testing")
        // Public fixture key. Never reuse it in an application.
        .with_env("APP_KEY", "0123456789abcdef0123456789abcdef")
        .with_providers(|providers| {
            providers.add(OxwireServiceProvider::default());
        })
        .with_config(|_config, _| {
            #[cfg(feature = "s3")]
            if let (Ok(endpoint), Ok(bucket), Ok(key), Ok(secret)) = (
                std::env::var("OXWIRE_FIXTURE_S3_ENDPOINT"),
                std::env::var("OXWIRE_FIXTURE_S3_BUCKET"),
                std::env::var("OXWIRE_FIXTURE_S3_KEY"),
                std::env::var("OXWIRE_FIXTURE_S3_SECRET"),
            ) {
                _config.filesystems.add_disk(
                    "fixture-s3",
                    laravel::config::filesystems::S3Disk::new(bucket, "us-east-1")
                        .endpoint(endpoint)
                        .path_style()
                        .credentials(key, secret),
                );
                _config
                    .section_mut::<oxwire::OxwireConfig>()
                    .temporary_file_upload
                    .disk = Some("fixture-s3".into());
            }
        })
        .create()
        .run()
}
