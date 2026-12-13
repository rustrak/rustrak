//! Plugins: WebAssembly components installed at runtime, each with its own
//! SQLite file, HTTP routes and permissions. The contract is `wit/plugin.wit`;
//! the design is in the plugin spec (`docs/plugins/spec-v0.1.md`).

pub mod core_api;
pub mod events;
pub mod fetch;
pub mod host;
pub mod inspect;
pub mod integrations;
pub mod manifest;
pub mod package;
pub mod registry;
pub mod runtime;
pub mod settings;
pub mod store;

/// The versions of the `rustrak:plugin` world this host implements.
/// 0.1.1 adds scheduled tasks and jobs, 0.1.2 Rustrak's events, 0.1.3 its
/// issues and projects, 0.1.4 its integrations; a plugin built for an older
/// one has none.
pub const WORLDS: &[&str] = &["0.1.0", "0.1.1", "0.1.2", "0.1.3", "0.1.4"];

/// This Rustrak's version: what a plugin's `rustrak` range is checked against.
pub fn host_version() -> semver::Version {
    env!("CARGO_PKG_VERSION")
        .parse()
        .expect("the crate version is semver")
}
