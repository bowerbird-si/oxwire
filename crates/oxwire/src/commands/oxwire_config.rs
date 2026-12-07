//! Application overrides for Oxwire. Unspecified fields keep their package defaults.

use oxwire::{MakeCommand, MakeFormat, MakeWith, OxwireConfig};

/// Apply application overrides from this file.
pub fn configure(config: &mut laravel::config::Config, env: &laravel::config::Env) {
    config.set(OxwireConfig {
        make_command: MakeCommand {
            kind: MakeFormat::Sfc,
            emoji: true,
            with: MakeWith {
                js: false,
                css: false,
                test: false,
            },
        },
        ..OxwireConfig::from_env(env)
    });
}
