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
        .create()
        .run()
}
