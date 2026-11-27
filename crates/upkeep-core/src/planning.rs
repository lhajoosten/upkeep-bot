//! Classify proposed changes from a known declaration baseline.
use node_semver::Version as NpmVersion;
use pep508_rs::pep440_rs::Version as PythonVersion;
use serde::Serialize;

/// Ecosystem-specific reason a concrete version advances.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateKind {
    /// First numeric release component advances.
    Major,
    /// Second numeric release component advances.
    Minor,
    /// Third numeric release component advances.
    Patch,
    /// npm prerelease advances within one release tuple.
    Prerelease,
    /// npm prerelease becomes stable within one release tuple.
    Stable,
    /// Python epoch advances.
    PythonEpoch,
    /// Python release does not admit a three-component policy classification.
    Unclassified,
    /// Python development version changes.
    PythonDev,
    /// Python alpha, beta or release candidate advances.
    PythonPre,
    /// Python post-release advances.
    PythonPost,
    /// Python public release becomes final.
    PythonFinal,
    /// Python local identifier advances.
    PythonLocal,
}

/// Classify strictly ascending npm precedence. Build metadata has no precedence.
pub fn npm_update(from: &NpmVersion, to: &NpmVersion) -> Option<UpdateKind> {
    if to <= from {
        return None;
    }
    Some(if to.major != from.major {
        UpdateKind::Major
    } else if to.minor != from.minor {
        UpdateKind::Minor
    } else if to.patch != from.patch {
        UpdateKind::Patch
    } else if to.is_prerelease() {
        UpdateKind::Prerelease
    } else {
        UpdateKind::Stable
    })
}

/// Classify a PEP 440 advance, including epochs and implicit trailing zeroes.
pub fn python_update(from: &PythonVersion, to: &PythonVersion) -> Option<UpdateKind> {
    if to <= from {
        return None;
    }
    if from.epoch() != to.epoch() {
        return Some(UpdateKind::PythonEpoch);
    }
    if from.release().len() > 3 || to.release().len() > 3 {
        return Some(UpdateKind::Unclassified);
    }
    for (index, category) in [UpdateKind::Major, UpdateKind::Minor, UpdateKind::Patch]
        .into_iter()
        .enumerate()
    {
        if from.release().get(index).copied().unwrap_or(0)
            != to.release().get(index).copied().unwrap_or(0)
        {
            return Some(category);
        }
    }
    Some(if from.post() != to.post() && to.is_post() {
        UpdateKind::PythonPost
    } else if to.is_dev() && from.dev() != to.dev() {
        UpdateKind::PythonDev
    } else if to.is_pre() && (from.pre() != to.pre() || from.is_dev() && !to.is_dev()) {
        UpdateKind::PythonPre
    } else if from.any_prerelease() && to.is_stable() {
        UpdateKind::PythonFinal
    } else if from.local() != to.local() {
        UpdateKind::PythonLocal
    } else {
        UpdateKind::Unclassified
    })
}
