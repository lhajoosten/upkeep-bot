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

#[test]
fn npm_wildcards_qualifiers_and_prerelease_unions_follow_reference() {
    for (range, version, blocked) in [
        (">*.x", "1.0.0", false),
        ("<=*.*", "1.0.0", true),
        ("1.x.x+abc", "1.0.0", true),
        ("* || >=1.2.3-alpha", "1.2.3-alpha", false),
        ("* || >=1.2.3-alpha", "1.0.0", true),
    ] {
        let config = Config::parse(&format!("version: 1\nexceptions:\n  r:\n    ecosystem: npm\n    package: JSONStream\n    reason: Test\n    block: '{range}'\n")).unwrap();
        let rules = config.package_exceptions("npm", "JSONStream", "package.json");
        let parsed = node_semver::Version::parse(version).unwrap();
        assert_eq!(
            rules[0].restricts_npm(&parsed, version),
            blocked,
            "{range} / {version}"
        );
    }
}

#[test]
fn rejects_ambiguous_left_hyphens_invalid_branches_and_oversized_ranges() {
    for range in [
        "~1.2.3 || >= +foo >1.0.0",
        "~1.2.3 || 2.1.5 +build - 2.2",
        "~1.2.3 || >= +foo 2.1.5",
        "1.2 - 2.3 >=2.0.0",
        "1.x.3 - 2.3",
        "v1.*.3-alpha - 2",
        "1.0.0 || 1.X.0 - 2",
        &"1".repeat(257),
    ] {
        let config = format!(
            "version: 1\nexceptions:\n  r:\n    ecosystem: npm\n    package: JSONStream\n    reason: Test\n    block: '{range}'\n"
        );
        assert!(Config::parse(&config).is_err(), "{range}");
    }
    let valid = "1.x.x - 2.3";
    let config = format!(
        "version: 1\nexceptions:\n  r:\n    ecosystem: npm\n    package: JSONStream\n    reason: Test\n    block: '{valid}'\n"
    );
    assert!(Config::parse(&config).is_ok());
}

#[test]
fn rejects_invalid_tilde_operators_and_unicode_hyphen_bypasses() {
    for range in [
        "~= >1.2.3",
        "~= >>1.2.3",
        "~= =>1.2.3",
        "~ +foo >>1.2.3",
        "~> +foo =>1.2.3",
        "~=>1.2.3",
        "~>>1.2.3",
        "~==>1.2.3",
        "~ =>1.2.3",
        "~> =>1.2.3",
        "1.x.3\u{feff}-\u{feff}2",
        "1.x.3\u{feff}- 2",
        "1.x.3 -\u{feff}2",
    ] {
        let config = format!(
            "version: 1\nexceptions:\n  r:\n    ecosystem: npm\n    package: JSONStream\n    reason: Test\n    block: '{range}'\n"
        );
        assert!(Config::parse(&config).is_err(), "{range:?}");
    }
    for range in [
        "~ v=1.2.3",
        "~= v=1.2.3",
        "~>= v=1.2.3",
        "~+foo 1.2.3",
        "~>= 1.2.3",
        "~ +foo 1.2.3",
        "~>=1.2.3",
        "~=1.2.3",
        "~>1.2.3",
        "~> >1.2.3",
        "~> =1.2.3",
        "1.x.x\u{feff}-\u{feff}2",
    ] {
        let config = format!(
            "version: 1\nexceptions:\n  r:\n    ecosystem: npm\n    package: JSONStream\n    reason: Test\n    block: '{range}'\n"
        );
        assert!(Config::parse(&config).is_ok(), "{range:?}");
    }
}

#[test]
fn npm_generated_range_permutations_match_reference() {
    let mut mismatches = Vec::new();
    let versions = [
        "0.0.0",
        "1.0.0",
        "1.2.2",
        "1.2.3-alpha",
        "1.2.3",
        "1.2.9",
        "1.3.0",
        "2.0.0",
    ];
    for line in include_str!("fixtures/npm-tilde-matrix.tsv")
        .lines()
        .chain(include_str!("fixtures/npm-comparator-matrix.tsv").lines())
    {
        let (encoded, expected) = line.split_once('\t').unwrap();
        let range: String = serde_json::from_str(encoded).unwrap();
        let config = format!(
            "version: 1\nexceptions:\n  r:\n    ecosystem: npm\n    package: JSONStream\n    reason: Test\n    block: {}\n",
            serde_json::to_string(&range).unwrap()
        );
        match Config::parse(&config) {
            Ok(config) if expected != "invalid" => {
                let rules = config.package_exceptions("npm", "JSONStream", "package.json");
                for (version, expected) in versions.iter().zip(expected.bytes()) {
                    let parsed = node_semver::Version::parse(version).unwrap();
                    if rules[0].restricts_npm(&parsed, version) != (expected == b'1') {
                        mismatches.push(format!("{range:?} / {version}: npm={}", expected as char));
                    }
                }
            }
            Err(_) if expected == "invalid" => {}
            result => mismatches.push(format!(
                "{range:?}: npm={expected}, accepted={}",
                result.is_ok()
            )),
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn strict_comparators_hyphens_and_compact_unions_follow_npm() {
    for range in [">=v=1.2.3", "vv1.2.3 - 2.1.5", "1.2.3 - =2.1.5"] {
        let config = format!(
            "version: 1\nexceptions:\n  r:\n    ecosystem: npm\n    package: JSONStream\n    reason: Test\n    block: '{range}'\n"
        );
        assert!(Config::parse(&config).is_err(), "{range}");
    }
    for range in [
        "~ v=1.2.3",
        "1.2.3 - vv2.1.5-alpha",
        &("1.2.3||".repeat(30) + "2.1.5"),
        &("1||".repeat(85) + "1"),
    ] {
        let config = format!(
            "version: 1\nexceptions:\n  r:\n    ecosystem: npm\n    package: JSONStream\n    reason: Test\n    block: '{range}'\n"
        );
        assert!(Config::parse(&config).is_ok(), "{range}");
    }
}

#[test]
fn npm_zero_lower_bounds_preserve_prerelease_semantics() {
    let versions = [
        "0.0.0-alpha",
        "0.0.0-beta",
        "0.0.0",
        "1.2.3-alpha",
        "1.2.3",
        "2.0.0-alpha",
        "2.0.0",
    ];
    let mut mismatches = Vec::new();
    for line in include_str!("fixtures/npm-zero-bound-matrix.tsv").lines() {
        let (encoded, expected) = line.split_once('\t').unwrap();
        let range: String = serde_json::from_str(encoded).unwrap();
        let source = format!(
            "version: 1\nexceptions:\n  r:\n    ecosystem: npm\n    package: JSONStream\n    reason: Test\n    block: {}\n",
            serde_json::to_string(&range).unwrap()
        );
        match Config::parse(&source) {
            Ok(config) if expected != "invalid" => {
                let rules = config.package_exceptions("npm", "JSONStream", "package.json");
                for (version, expected) in versions.iter().zip(expected.bytes()) {
                    let parsed = node_semver::Version::parse(version).unwrap();
                    if rules[0].restricts_npm(&parsed, version) != (expected == b'1') {
                        mismatches.push(format!("{range:?} / {version}: npm={}", expected as char));
                    }
                }
            }
            Err(_) if expected == "invalid" => {}
            result => mismatches.push(format!(
                "{range:?}: npm={expected}, accepted={}",
                result.is_ok()
            )),
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
