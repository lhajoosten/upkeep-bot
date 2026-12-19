//! Repository-controlled publication scope for a delivery target.
use serde::{Deserialize, Deserializer, de::Error};
use std::collections::BTreeSet;

#[derive(Debug, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    #[default]
    ReportOnly,
    Publish,
}

/// Write opt-in for an operator-selected target. Absent settings default to report-only.
#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Rollout {
    mode: Mode,
    #[serde(default, deserialize_with = "capacity")]
    max_active_prs: Option<u32>,
    #[serde(default, deserialize_with = "ecosystems")]
    ecosystems: Option<BTreeSet<String>>,
    #[serde(default, deserialize_with = "groups")]
    groups: Option<BTreeSet<String>>,
}

fn capacity<'de, D: Deserializer<'de>>(input: D) -> Result<Option<u32>, D::Error> {
    let value = u32::deserialize(input)?;
    if value > 100 {
        return Err(D::Error::custom("max_active_prs must be between 0 and 100"));
    }
    Ok(Some(value))
}

fn scope<'de, D: Deserializer<'de>>(
    input: D,
    valid: impl Fn(&str) -> bool,
) -> Result<Option<BTreeSet<String>>, D::Error> {
    let mut names = BTreeSet::new();
    for name in Vec::<String>::deserialize(input)? {
        if !valid(&name) || !names.insert(name) {
            return Err(D::Error::custom("invalid or repeated rollout scope"));
        }
    }
    Ok(Some(names))
}

fn ecosystems<'de, D: Deserializer<'de>>(input: D) -> Result<Option<BTreeSet<String>>, D::Error> {
    scope(input, |s| {
        matches!(s, "python" | "npm" | "cargo" | "dockerfile")
    })
}

fn groups<'de, D: Deserializer<'de>>(input: D) -> Result<Option<BTreeSet<String>>, D::Error> {
    scope(input, super::valid_group_name)
}

impl Rollout {
    /// Optional maximum number of active bot-owned update pull requests.
    pub fn max_active_prs(&self) -> Option<u32> {
        self.max_active_prs
    }

    /// Synchronization of an existing opaque receipt requires unrestricted publication.
    /// A restricted ecosystem or group cannot be verified without its preparation evidence.
    pub fn deferral_without_scope(&self) -> Option<&'static str> {
        if self.mode == Mode::ReportOnly {
            Some("report_only")
        } else if self.groups.is_some() || self.ecosystems.is_some() {
            Some("scope_unverified")
        } else {
            None
        }
    }

    /// Reason to defer the entire candidate, or None if every member is eligible for publication.
    pub fn deferral<'a>(
        &self,
        group: Option<&str>,
        mut members: impl Iterator<Item = &'a str>,
    ) -> Option<&'static str> {
        if self.mode == Mode::ReportOnly {
            return Some("report_only");
        }
        if let Some(scope) = &self.groups
            && !group.is_some_and(|g| scope.contains(g))
        {
            return Some("group_excluded");
        }
        if let Some(scope) = &self.ecosystems
            && members.any(|name| !scope.contains(name))
        {
            return Some("ecosystem_excluded");
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::Rollout;

    #[test]
    fn capacity_accepts_zero_and_rejects_out_of_range_or_null() {
        for value in ["0", "1", "100"] {
            let input = format!("mode: publish\nmax_active_prs: {value}");
            assert!(serde_saphyr::from_str::<Rollout>(&input).is_ok());
        }
        for value in ["101", "-1", "null"] {
            let input = format!("mode: publish\nmax_active_prs: {value}");
            assert!(serde_saphyr::from_str::<Rollout>(&input).is_err());
        }
    }

    #[test]
    fn unverified_scope_requires_unrestricted_publication() -> Result<(), serde_saphyr::Error> {
        for (input, reason) in [
            ("mode: publish", None),
            ("mode: report_only", Some("report_only")),
            ("mode: publish\necosystems: [npm]", Some("scope_unverified")),
            ("mode: publish\ngroups: [tools]", Some("scope_unverified")),
        ] {
            let scope: Rollout = serde_saphyr::from_str(input)?;
            assert_eq!(scope.deferral_without_scope(), reason);
        }
        Ok(())
    }

    #[test]
    fn every_group_member_must_be_in_an_enabled_ecosystem() -> Result<(), serde_saphyr::Error> {
        let scope: Rollout =
            serde_saphyr::from_str("mode: publish\necosystems: [npm]\ngroups: [tools]")?;
        assert_eq!(
            scope.deferral(Some("tools"), ["npm", "python"].into_iter()),
            Some("ecosystem_excluded")
        );
        assert_eq!(
            scope.deferral(None, ["npm"].into_iter()),
            Some("group_excluded")
        );
        assert_eq!(
            scope.deferral(Some("tools"), ["npm", "npm"].into_iter()),
            None
        );
        Ok(())
    }
}
