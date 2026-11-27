//! Public classification of npm and Python updates.
use upkeep_core::planning::{UpdateKind::*, npm_update, python_update};

#[test]
fn npm_precedence_excludes_build_metadata() -> Result<(), Box<dyn std::error::Error>> {
    for (from, to, kind) in [
        ("1.0.0", "2.0.0", Some(Major)),
        ("0.1.9", "0.2.0", Some(Minor)),
        ("1.0.0", "1.0.1", Some(Patch)),
        ("1.0.0-rc.1", "1.0.0-rc.2", Some(Prerelease)),
        ("1.0.0-rc.1", "1.0.0", Some(Stable)),
        ("1.0.0+a", "1.0.0+b", None),
        ("2.0.0", "1.0.0", None),
    ] {
        assert_eq!(npm_update(&from.parse()?, &to.parse()?), kind);
    }
    Ok(())
}

#[test]
fn python_release_segments_and_special_versions() -> Result<(), Box<dyn std::error::Error>> {
    for (from, to, kind) in [
        ("1", "1.0.0", None),
        ("1.0", "1.0.1", Some(Patch)),
        ("1.0", "1.1", Some(Minor)),
        ("1.1", "2", Some(Major)),
        ("10", "1!1", Some(PythonEpoch)),
        ("1.0", "1.0.post1", Some(PythonPost)),
        ("1a1", "1a2", Some(PythonPre)),
        ("1.dev1", "1.dev2", Some(PythonDev)),
        ("1rc1", "1", Some(PythonFinal)),
        ("1", "1+local", Some(PythonLocal)),
        ("1.0.0.1", "1.0.0.2", Some(Unclassified)),
    ] {
        assert_eq!(
            python_update(&from.parse()?, &to.parse()?),
            kind,
            "{from} -> {to}"
        );
    }
    Ok(())
}
