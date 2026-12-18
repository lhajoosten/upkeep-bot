//! Prepare minimal edits to a single verified, exact manifest declaration.
use std::ops::Range;
use thiserror::Error;
use upkeep_core::{Dependency, Ecosystem};

mod cargo;
pub use cargo::update_cargo_pin;
mod dockerfile;
pub use dockerfile::update_dockerfile;
mod npm;
mod python;
pub use python::constrain_python;

/// Failure to locate or safely edit the planned declaration.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum EditError {
    /// Malformed manifest or unsupported syntax.
    #[error("invalid or unsupported manifest")]
    Invalid,
    /// Declaration changed or has multiple possible edit locations.
    #[error("planned declaration is missing, stale or ambiguous")]
    Stale,
    /// Downgrade, invalid target or unsupported pin.
    #[error("expected an exact pin and a strictly newer registry version")]
    Version,
}

/// Return a new manifest string containing only the selected version change.
/// The caller owns filesystem isolation, lockfile resolution and validation.
pub fn update_pin(
    contents: &str,
    dep: &Dependency,
    baseline: &str,
    target: &str,
) -> Result<String, EditError> {
    if contents.len() > 1024 * 1024
        || target.len() > 256
        || !target
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".!+-_".contains(&b))
    {
        return Err(EditError::Invalid);
    }
    let (span, replacement): (Range<usize>, String) = match dep.ecosystem {
        Ecosystem::Npm => npm::replacement(contents, dep, baseline, target)?,
        Ecosystem::Python => python::replacement(contents, dep, baseline, target)?,
        Ecosystem::Cargo => return Err(EditError::Invalid),
    };
    let mut result = contents.to_owned();
    result.replace_range(span, &replacement);
    Ok(result)
}

/// Temporarily pin a selected npm range in the isolated resolver copy.
pub fn constrain_npm(contents: &str, dep: &Dependency, target: &str) -> Result<String, EditError> {
    let version = node_semver::Version::parse(target).map_err(|_| EditError::Version)?;
    let range = node_semver::Range::parse(dep.constraint.as_deref().unwrap_or("*"))
        .map_err(|_| EditError::Version)?;
    if !version.satisfies(&range) {
        return Err(EditError::Version);
    }
    npm::replace_at(contents, &[&dep.group, &dep.name], &dep.requirement, target)
}

/// Restore the declared range in the root package-lock record after exact resolution.
pub fn restore_npm_range(
    contents: &str,
    dep: &Dependency,
    target: &str,
) -> Result<String, EditError> {
    npm::replace_at(
        contents,
        &["packages", "", &dep.group, &dep.name],
        target,
        &dep.requirement,
    )
}

mod pnpm;
pub use pnpm::update_catalog_pin;

mod workflow;
pub use workflow::{WorkflowEdit, workflow_edit};
