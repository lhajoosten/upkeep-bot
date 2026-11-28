//! Exercise npm exception behavior through the public configuration API.
#![allow(clippy::unwrap_used)]
use upkeep_config::Config;

#[test]
fn npm_union_hyphen_and_prerelease_constraints_follow_npm() {
    let config = Config::parse("version: 1\nexceptions:\n  r:\n    ecosystem: npm\n    package: JSONStream\n    reason: Regression\n    block: '1.2 - 1.3 || >=2.0.0-beta.1 <2.0.0'\n").unwrap();
    let rules = config.package_exceptions("npm", "JSONStream", "package.json");
    for (version, blocked) in [
        ("1.3.9", true),
        ("1.4.0", false),
        ("2.0.0-beta.2", true),
        ("2.1.0-beta.2", false),
        ("2.0.0", false),
    ] {
        let parsed = node_semver::Version::parse(version).unwrap();
        assert_eq!(
            rules[0].restricts_npm(&parsed, version),
            blocked,
            "{version}"
        );
    }
}
