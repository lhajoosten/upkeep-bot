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
    #[serde(default, deserialize_with = "ecosystems")]
    ecosystems: Option<BTreeSet<String>>,
    #[serde(default, deserialize_with = "groups")]
    groups: Option<BTreeSet<String>>,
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
    scope(input, |s| matches!(s, "python" | "npm"))
}

fn groups<'de, D: Deserializer<'de>>(input: D) -> Result<Option<BTreeSet<String>>, D::Error> {
    scope(input, super::valid_group_name)
}

impl Rollout {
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
