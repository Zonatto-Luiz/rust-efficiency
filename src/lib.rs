//! Token-saving toolkit for AI coding agents working on Rust repositories.

pub mod audit;
pub mod bench;
pub mod build_info;
pub mod diag;
pub mod doctor;
pub mod feedback;
pub mod guide;
pub mod hook;
pub mod init;
pub mod log;
pub mod map;
pub mod outline;
pub mod rtk;
pub mod symbol;
pub mod verify;

/// This build's version: `0.2.1 (97a6435)` from a git checkout, the plain package version otherwise (see `build.rs`).
pub const VERSION: &str = env!("RUST_EFFICIENCY_VERSION");
/// The short commit this binary was built from, or empty when the build had no git checkout.
pub const COMMIT: &str = env!("RUST_EFFICIENCY_COMMIT");
