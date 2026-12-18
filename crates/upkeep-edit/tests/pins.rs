//! Validate minimal edits and stale evidence through the public editing interface.
use upkeep_core::{Dependency, Ecosystem};
use upkeep_edit::{EditError, update_pin};

fn dep(ecosystem: Ecosystem, group: &str, requirement: &str) -> Dependency {
    Dependency {
        manifest: "manifest".into(),
        group: group.into(),
        name: "widget".into(),
        ecosystem,
        requirement: requirement.into(),
        constraint: None,
    }
}

#[test]
fn preserves_npm_key_order_crlf_and_unrelated_mentions() -> Result<(), EditError> {
    let input =
        "{\r\n  \"note\": \"1.0.0\",\r\n  \"devDependencies\": {\"widget\": \"=1.0.0\"}\r\n}\r\n";
    let d = dep(Ecosystem::Npm, "devDependencies", "=1.0.0");
    assert_eq!(
        update_pin(input, &d, "1.0.0", "1.1.0")?,
        input.replace("=1.0.0", "=1.1.0")
    );
    assert_eq!(
        update_pin(input, &d, "0.9.0", "1.1.0"),
        Err(EditError::Version)
    );
    Ok(())
}

#[test]
fn keeps_python_quotes_extras_markers_and_comments_byte_exact() -> Result<(), EditError> {
    let req = "widget[fast] == 1.0.0 ; python_version >= '3.11'";
    let input = format!("# 1.0.0\n[project.optional-dependencies]\ntest = [\"{req}\"]  # 1.0.0\n");
    let d = dep(Ecosystem::Python, "optional:test", req);
    assert_eq!(
        update_pin(&input, &d, "1.0.0", "2!1.0")?,
        input.replace("== 1.0.0", "== 2!1.0")
    );
    Ok(())
}

#[test]
fn duplicate_declarations_and_version_ranges_block_editing() {
    let d = dep(Ecosystem::Npm, "dependencies", "1.0.0");
    assert_eq!(
        update_pin(
            r#"{"dependencies":{"widget":"1.0.0","widget":"1.0.0"}}"#,
            &d,
            "1.0.0",
            "2.0.0"
        ),
        Err(EditError::Invalid)
    );
    let d = dep(Ecosystem::Python, "project", "widget==1");
    assert_eq!(
        update_pin(
            "[project]\ndependencies=['widget==1','widget==1']",
            &d,
            "1",
            "2"
        ),
        Err(EditError::Stale)
    );
    let d = dep(Ecosystem::Python, "project", "widget>=1");
    assert_eq!(
        update_pin("[project]\ndependencies=['widget>=1']", &d, "1", "2"),
        Err(EditError::Version)
    );
}

#[test]
fn npm_path_lookup_distinguishes_missing_groups_from_invalid_objects() {
    let d = dep(Ecosystem::Npm, "dependencies", "1.0.0");
    for (input, failure) in [
        (
            r#"{"devDependencies":{"widget":"1.0.0"}}"#,
            EditError::Stale,
        ),
        (r#"{"dependencies":{"other":"1.0.0"}}"#, EditError::Stale),
        (r#"{"dependencies":[]}"#, EditError::Invalid),
        (
            r#"{"dependencies":{},"dependencies":{"widget":"1.0.0"}}"#,
            EditError::Invalid,
        ),
    ] {
        assert_eq!(update_pin(input, &d, "1.0.0", "1.1.0"), Err(failure));
    }
}

#[test]
fn restores_only_the_root_npm_lockfile_range() -> Result<(), EditError> {
    let d = dep(Ecosystem::Npm, "dependencies", "^1.0.0");
    let input = r#"{"packages":{"":{"dependencies":{"widget":"1.1.0"}},"node_modules/widget":{"version":"1.1.0"}}}"#;
    assert_eq!(
        upkeep_edit::restore_npm_range(input, &d, "1.1.0")?,
        input.replacen("1.1.0", "^1.0.0", 1)
    );
    Ok(())
}

#[test]
fn python_pin_requires_a_matching_baseline_and_strict_pep440_upgrade() -> Result<(), EditError> {
    let d = dep(Ecosystem::Python, "project", "widget==1.0");
    let input = "[project]\ndependencies=['widget==1.0']";
    assert_eq!(
        update_pin(input, &d, "1.0.0", "1.0.post1")?,
        "[project]\ndependencies=['widget==1.0.post1']"
    );
    for (baseline, target) in [("0.9", "2"), ("1", "1.0.0"), ("1", "1.0rc1")] {
        assert_eq!(
            update_pin(input, &d, baseline, target),
            Err(EditError::Version)
        );
    }
    Ok(())
}

#[test]
fn edits_dependency_group_owner_without_rewriting_includes() -> Result<(), EditError> {
    let input = "[dependency-groups]\nTest_Tools=['widget==1.0'] # keep\nall=[{include-group='test-tools'}]\nother=['widget==1.0']";
    let d = dep(
        Ecosystem::Python,
        "dependency-group:Test_Tools",
        "widget==1.0",
    );
    assert_eq!(
        update_pin(input, &d, "1.0", "2.0")?,
        input.replacen("widget==1.0", "widget==2.0", 1)
    );
    let included = dep(Ecosystem::Python, "dependency-group:all", "widget==1.0");
    assert_eq!(
        update_pin(input, &included, "1.0", "2.0"),
        Err(EditError::Stale)
    );
    Ok(())
}
