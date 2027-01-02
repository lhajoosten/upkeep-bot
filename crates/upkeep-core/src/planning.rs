//! Classify proposed changes from a known declaration baseline.
use crate::{Dependency, Ecosystem};
use node_semver::Version as NpmVersion;
use pep508_rs::pep440_rs::Version as PythonVersion;
use serde::Serialize;
use std::cmp::Ordering;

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
    Some(python_suffix_update(from, to))
}

// Equal public release segments can still advance through several PEP 440 phases.
fn python_suffix_update(from: &PythonVersion, to: &PythonVersion) -> UpdateKind {
    if from.post() != to.post() && to.is_post() {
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
    }
}

/// Compare release precedence, returning None when either version is invalid.
/// npm build metadata distinguishes artifacts but does not affect precedence.
pub fn compare_versions(ecosystem: Ecosystem, left: &str, right: &str) -> Option<Ordering> {
    fn compare<V: Ord + std::str::FromStr>(a: &str, b: &str) -> Option<Ordering> {
        Some(a.parse::<V>().ok()?.cmp(&b.parse::<V>().ok()?))
    }
    match ecosystem {
        Ecosystem::Npm => compare::<NpmVersion>(left, right),
        Ecosystem::Python => compare::<PythonVersion>(left, right),
        Ecosystem::Cargo => Some(
            semver::Version::parse(left)
                .ok()?
                .cmp_precedence(&semver::Version::parse(right).ok()?),
        ),
    }
}

/// Match a declaration across a version edit within an already selected project.
/// Callers scope by manifest or lockfile. Python markers and extras distinguish
/// declarations of the same package in one group.
pub fn same_declaration(candidate: &Dependency, planned: &Dependency) -> bool {
    if candidate.group != planned.group
        || candidate.name != planned.name
        || candidate.ecosystem != planned.ecosystem
    {
        return false;
    }
    if planned.ecosystem != Ecosystem::Python || candidate.requirement == planned.requirement {
        return true;
    }
    let parse = |dep: &Dependency| dep.requirement.parse::<pep508_rs::Requirement>().ok();
    matches!((parse(candidate), parse(planned)), (Some(a), Some(b)) if a.marker == b.marker && a.extras == b.extras)
}

/// Recurring workspace updates stay within the major, or minor for a zero major.
/// Age, feed routing and the declaration's own constraints are checked separately.
pub fn compatible_workspace_update(base: &semver::Version, target: &semver::Version) -> bool {
    [base, target]
        .iter()
        .all(|v| v.pre.is_empty() && v.build.is_empty())
        && target > base
        && base.major == target.major
        && (base.major != 0 || base.minor == target.minor)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partitioned_python_declarations_retain_their_identity_after_editing() {
        let dep = |requirement: &str| Dependency {
            manifest: "pyproject.toml".into(),
            group: "project".into(),
            name: "widget".into(),
            ecosystem: Ecosystem::Python,
            requirement: requirement.into(),
            constraint: None,
        };
        let original = dep("widget[cli]==1.0; python_version < '3.12'");
        assert!(same_declaration(
            &original,
            &dep("widget[cli]==1.1; python_version < '3.12'")
        ));
        assert!(!same_declaration(
            &original,
            &dep("widget[cli]==1.1; python_version >= '3.12'")
        ));
        assert!(!same_declaration(
            &original,
            &dep("widget==1.1; python_version < '3.12'")
        ));
    }

    #[test]
    fn release_precedence_uses_the_selected_ecosystem() {
        use Ecosystem::{Npm, Python};
        use Ordering::{Equal, Greater, Less};
        for (ecosystem, a, b, order) in [
            (Npm, "1.2.3+one", "1.2.3+two", Equal),
            (Npm, "1.2.3-rc.2", "1.2.3-rc.10", Less),
            (Npm, "1.2.3", "1.2.3-rc.1", Greater),
            (Python, "1!1.0", "999.0", Greater),
            (Python, "1.0", "1.0.0", Equal),
            (Python, "1.0rc1", "1.0", Less),
        ] {
            assert_eq!(compare_versions(ecosystem, a, b), Some(order));
            assert_eq!(compare_versions(ecosystem, b, a), Some(order.reverse()));
        }
        for ecosystem in [Npm, Python] {
            assert_eq!(compare_versions(ecosystem, "bad", "1.0.0"), None);
            assert_eq!(compare_versions(ecosystem, "1.0.0", "bad"), None);
        }
    }

    #[test]
    fn npm_range_edits_preserve_package_and_section_identity() {
        let mut dep = Dependency {
            manifest: "package.json".into(),
            group: "dependencies".into(),
            name: "widget".into(),
            ecosystem: Ecosystem::Npm,
            requirement: "^1.0.0".into(),
            constraint: None,
        };
        let original = dep.clone();
        dep.requirement = "^2.0.0".into();
        assert!(same_declaration(&original, &dep));
        dep.group = "devDependencies".into();
        assert!(!same_declaration(&original, &dep));
        dep.group.clone_from(&original.group);
        dep.name = "another".into();
        assert!(!same_declaration(&original, &dep));
    }
}
