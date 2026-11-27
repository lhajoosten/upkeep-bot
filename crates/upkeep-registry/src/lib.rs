//! Registry metadata decoding for dependency inspection.

pub mod age;
pub mod npm;
pub mod pypi;

/// Maximum decoded metadata body accepted from either registry.
pub const MAX_METADATA_BYTES: usize = 8 * 1024 * 1024;

pub mod fetch;
