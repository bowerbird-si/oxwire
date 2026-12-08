//! Application overrides for Oxwire. Unspecified fields keep their package defaults.

use oxwire::{MakeFormat, OxwireConfig};

/// Apply application overrides from this file.
pub fn configure(config: &mut laravel::config::Config, env: &laravel::config::Env) {
    config.set(OxwireConfig::from_env(env).with(|wire| {
        wire.make_command.kind = MakeFormat::Sfc;
        wire.make_command.emoji = true;
        wire.make_command.with.js = false;
        wire.make_command.with.css = false;
        wire.make_command.with.test = false;
    }));
}
