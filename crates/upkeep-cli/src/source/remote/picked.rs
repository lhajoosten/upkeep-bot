//! Match the complete picked grant without deriving a delivery route from it.
use std::collections::BTreeSet;

pub(super) fn matches(repos: &[String], target: &str, approved: &str) -> bool {
    let Some((owner, _)) = target.split_once('/') else {
        return false;
    };
    let expected: Vec<_> = approved.split(',').collect();
    if expected.len() > 500 || expected.len() != repos.len() || !expected.contains(&target) {
        return false;
    }
    let mut seen = BTreeSet::new();
    expected.iter().all(|repo| {
        let Some((account, name)) = repo.split_once('/') else {
            return false;
        };
        account == owner
            && !matches!(name, "" | "." | "..")
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && seen.insert(name.to_ascii_lowercase())
            && repos.iter().any(|granted| granted == *repo)
    })
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn exact_picks_ignore_order_but_never_infer_the_target() {
        let repos = ["owner/second".into(), "owner/pilot".into()];
        assert!(matches(&repos, "owner/pilot", "owner/pilot,owner/second"));
        for list in [
            "owner/pilot",
            "owner/second,owner/second",
            "owner/pilot,owner/third",
            "owner/pilot,owner/second,owner/third",
        ] {
            assert!(!matches(&repos, "owner/pilot", list));
        }
        assert!(!matches(
            &repos,
            "owner/missing",
            "owner/pilot,owner/second"
        ));
    }

    #[test]
    fn shared_grants_reject_foreign_duplicate_or_unsafe_names() {
        for other in [
            "other/repo",
            "owner/PILOT",
            "owner/..",
            "owner/path/more",
            "owner/pilot",
        ] {
            let repos = ["owner/pilot".into(), other.into()];
            assert!(!matches(
                &repos,
                "owner/pilot",
                &format!("owner/pilot,{other}")
            ));
        }
    }
}
