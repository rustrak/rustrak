//! End-to-end tests module
//!
//! Contains tests that use the real Sentry SDK to send events to Rustrak.

#[cfg(all(feature = "sqlite", unix))]
mod bootstrap_file_test;
#[cfg(all(feature = "sqlite", unix))]
mod crash_test;
mod performance_test;
#[cfg(all(feature = "sqlite", unix))]
mod sentry_cli_test;
mod sentry_sdk_test;
