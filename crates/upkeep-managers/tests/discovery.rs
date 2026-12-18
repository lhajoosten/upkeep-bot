//! Public discovery behavior.
// Test setup/assertions intentionally fail fast on unexpected errors.
#![allow(clippy::unwrap_used)]
use std::fs;
use upkeep_managers::scan;

#[test]
fn discovers_pep621_requirements_and_optional_groups() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("pyproject.toml"),
        include_str!("../../../tests/fixtures/python/pyproject.toml"),
    )
    .unwrap();
    let report = scan(root.path()).unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_eq!(report.dependencies.len(), 3);
    assert_eq!(report.dependencies[0].name, "pytest");
    assert_eq!(report.dependencies[0].group, "optional:test");
    assert_eq!(report.dependencies[1].name, "requests");
    assert_eq!(
        report.dependencies[1].constraint.as_deref(),
        Some(">=2.31, <3")
    );
    assert_eq!(report.dependencies[2].name, "zope-interface");
    assert_eq!(
        report.dependencies[1].manifest.to_str(),
        Some("pyproject.toml")
    );
}

#[cfg(unix)]
#[test]
fn never_reads_manifests_through_symlinks_outside_the_root() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(
        outside.path().join("pyproject.toml"),
        "[project]\ndependencies=['secret-package']",
    )
    .unwrap();
    symlink(outside.path(), root.path().join("linked-project")).unwrap();
    symlink(
        outside.path().join("pyproject.toml"),
        root.path().join("pyproject.toml"),
    )
    .unwrap();
    let report = scan(root.path()).unwrap();
    assert!(report.dependencies.is_empty());
    assert_eq!(report.diagnostics.len(), 1);
    assert_eq!(
        report.diagnostics[0].code,
        upkeep_core::DiagnosticCode::Unsupported
    );
}

#[test]
fn empty_repository_has_an_empty_complete_report() {
    let root = tempfile::tempdir().unwrap();
    let report = scan(root.path()).unwrap();
    assert!(report.manifests.is_empty());
    assert!(report.dependencies.is_empty());
    assert!(report.diagnostics.is_empty());
}

#[test]
fn nested_discovery_is_sorted_repeatable_and_read_only() {
    let root = tempfile::tempdir().unwrap();
    for directory in ["z/child", "a", ""] {
        let directory = root.path().join(directory);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("pyproject.toml"),
            "[project]\ndependencies=['zebra', 'alpha>=1!2.0rc1']",
        )
        .unwrap();
    }
    let first = scan(root.path()).unwrap();
    assert_eq!(first, scan(root.path()).unwrap());
    assert_eq!(
        first.manifests,
        [
            "a/pyproject.toml",
            "pyproject.toml",
            "z/child/pyproject.toml"
        ]
        .map(std::path::PathBuf::from)
    );
    assert_eq!(first.dependencies.len(), 6);
    assert_eq!(first.dependencies[0].name, "alpha");
    for path in first.manifests {
        assert_eq!(
            fs::read_to_string(root.path().join(path)).unwrap(),
            "[project]\ndependencies=['zebra', 'alpha>=1!2.0rc1']"
        );
    }
}

#[test]
fn excludes_irrelevant_directories_without_gitignore_assumptions() {
    let root = tempfile::tempdir().unwrap();
    for name in [
        ".git",
        ".hg",
        ".svn",
        ".venv",
        "venv",
        "env",
        ".env",
        "node_modules",
        "target",
        "build",
        "dist",
        "__pycache__",
        ".tox",
        ".nox",
        ".mypy_cache",
        ".pytest_cache",
        ".ruff_cache",
        ".cache",
        "site-packages",
    ] {
        let directory = root.path().join(name).join("nested");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("pyproject.toml"), "invalid toml !!!").unwrap();
    }
    let report = scan(root.path()).unwrap();
    assert!(report.manifests.is_empty());
    assert!(report.diagnostics.is_empty());
}

#[test]
fn malformed_and_unsupported_declarations_are_explicit_and_do_not_leak_urls() {
    use upkeep_core::DiagnosticCode::*;
    let cases = [
        ("[project", InvalidManifest),
        ("[project]\ndependencies = 'requests'", InvalidManifest),
        ("[project]\ndependencies = [42]", InvalidManifest),
        (
            "[project]\ndependencies = ['requests^2']",
            InvalidDependency,
        ),
        ("[project]\ndynamic = ['dependencies']", Unsupported),
        (
            "[project]\ndynamic = ['optional-dependencies']",
            Unsupported,
        ),
        (
            "[project]\ndependencies = ['secret @ https://user:password@example.org/a.whl']",
            Unsupported,
        ),
        ("[tool.poetry.dependencies]\npython='^3.12'", Unsupported),
        ("[tool.uv.sources]\nfoo={path='../foo'}", Unsupported),
        ("[tool.pdm.dev-dependencies]\ntest=['pytest']", Unsupported),
        (
            "[dependency-groups]\ndev=[{include-group='missing'}]",
            InvalidManifest,
        ),
    ];
    for (contents, code) in cases {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("pyproject.toml"), contents).unwrap();
        let report = scan(root.path()).unwrap();
        assert_eq!(report.diagnostics.len(), 1, "{contents}");
        assert_eq!(report.diagnostics[0].code, code, "{contents}");
        assert!(report.dependencies.is_empty());
        assert!(!format!("{report:?}").contains("password"));
    }
}

#[test]
fn partial_results_keep_valid_entries_but_skip_dynamic_sections() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("pyproject.toml"), "[project]\ndependencies=['requests', 'bad^2']\n[project.optional-dependencies]\ntest=['pytest']").unwrap();
    let report = scan(root.path()).unwrap();
    assert_eq!(report.dependencies.len(), 2);
    assert_eq!(report.diagnostics.len(), 1);
    fs::write(
        root.path().join("pyproject.toml"),
        "[project]\ndynamic=['dependencies']\ndependencies=['requests']",
    )
    .unwrap();
    let report = scan(root.path()).unwrap();
    assert!(report.dependencies.is_empty());
    assert_eq!(report.diagnostics.len(), 1);
}

#[test]
fn manifest_size_and_traversal_depth_are_bounded() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("pyproject.toml"),
        " ".repeat(upkeep_managers::MAX_MANIFEST_BYTES as usize + 1),
    )
    .unwrap();
    let report = scan(root.path()).unwrap();
    assert_eq!(report.diagnostics.len(), 1);
    assert!(report.diagnostics[0].message.contains("1 MiB"));
    assert_eq!(
        report.diagnostics[0].code,
        upkeep_core::DiagnosticCode::Limit
    );
    fs::remove_file(root.path().join("pyproject.toml")).unwrap();
    let mut path = root.path().to_owned();
    for _ in 0..upkeep_managers::MAX_DEPTH {
        path.push("nested");
    }
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("pyproject.toml"),
        "[project]\ndependencies=['hidden']",
    )
    .unwrap();
    let report = scan(root.path()).unwrap();
    assert!(report.dependencies.is_empty());
    assert_eq!(
        report.diagnostics[0].code,
        upkeep_core::DiagnosticCode::Limit
    );
}

#[test]
fn missing_roots_and_files_are_not_directory_scans() {
    let root = tempfile::tempdir().unwrap();
    assert!(scan(&root.path().join("missing")).is_err());
    fs::write(root.path().join("file"), "").unwrap();
    assert!(scan(&root.path().join("file")).is_err());
}

#[test]
fn build_only_projects_have_no_application_dependencies() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("pyproject.toml"),
        "[build-system]\nrequires=['setuptools>=70']\nbuild-backend='setuptools.build_meta'",
    )
    .unwrap();
    let report = scan(root.path()).unwrap();
    assert_eq!(report.manifests.len(), 1);
    assert!(report.dependencies.is_empty());
    assert!(report.diagnostics.is_empty());
}

#[test]
fn python_versions_are_not_semver_and_unconstrained_requirements_remain_distinct() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("pyproject.toml"),
        include_str!("../../../tests/fixtures/python/nested/pyproject.toml"),
    )
    .unwrap();
    let report = scan(root.path()).unwrap();
    assert!(report.diagnostics.is_empty());
    assert_eq!(report.dependencies[0].name, "numpy");
    assert_eq!(
        report.dependencies[0].constraint.as_deref(),
        Some(">=2.0rc1, !=2.0.post1")
    );
    assert_eq!(report.dependencies[1].name, "packaging");
    assert_eq!(report.dependencies[1].constraint, None);
}

#[test]
fn requirement_complexity_is_bounded_before_parsing() {
    let root = tempfile::tempdir().unwrap();
    for declaration in [
        "a".repeat(upkeep_managers::MAX_REQUIREMENT_BYTES + 1),
        format!(
            "requests; {}python_version > '3'{}",
            "(".repeat(100),
            ")".repeat(100)
        ),
    ] {
        // Escape with a TOML literal multiline string; the generated text contains no '''.
        fs::write(
            root.path().join("pyproject.toml"),
            format!("[project]\ndependencies = ['''{declaration}''']"),
        )
        .unwrap();
        let report = scan(root.path()).unwrap();
        assert!(report.dependencies.is_empty());
        assert_eq!(
            report.diagnostics[0].code,
            upkeep_core::DiagnosticCode::Limit
        );
    }
}

#[test]
fn report_size_is_bounded_for_many_declarations() {
    let root = tempfile::tempdir().unwrap();
    let content = format!(
        "[project]\ndependencies=[{}]",
        "'requests',".repeat(upkeep_managers::MAX_RECORDS + 2)
    );
    fs::write(root.path().join("pyproject.toml"), content).unwrap();
    let report = scan(root.path()).unwrap();
    assert_eq!(report.dependencies.len(), upkeep_managers::MAX_RECORDS);
    assert_eq!(report.diagnostics.len(), 1);
    assert_eq!(
        report.diagnostics[0].code,
        upkeep_core::DiagnosticCode::Limit
    );
}

#[cfg(unix)]
#[test]
fn non_utf8_paths_are_reported_without_breaking_serializable_paths() {
    use std::os::unix::ffi::OsStringExt;
    let root = tempfile::tempdir().unwrap();
    let invalid_name = std::ffi::OsString::from_vec(vec![0xff]);
    fs::create_dir(root.path().join(invalid_name)).unwrap();
    let report = scan(root.path()).unwrap();
    assert_eq!(report.diagnostics.len(), 1);
    assert_eq!(report.diagnostics[0].manifest.to_str(), Some("."));
}

#[test]
fn non_utf8_manifest_contents_are_a_manifest_error() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("pyproject.toml"), [0xff, 0xfe]).unwrap();
    let report = scan(root.path()).unwrap();
    assert!(report.dependencies.is_empty());
    assert_eq!(
        report.diagnostics[0].code,
        upkeep_core::DiagnosticCode::InvalidManifest
    );
}

#[test]
fn typescript_package_json_preserves_all_dependency_sections_and_ranges() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("package.json"),
        include_str!("../../../tests/fixtures/typescript/package.json"),
    )
    .unwrap();
    let report = scan(root.path()).unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_eq!(report.manifests.len(), 1);
    assert_eq!(report.dependencies.len(), 6);
    let typescript = report
        .dependencies
        .iter()
        .find(|d| d.name == "typescript")
        .unwrap();
    assert_eq!(typescript.ecosystem, upkeep_core::Ecosystem::Npm);
    assert_eq!(typescript.group, "devDependencies");
    assert_eq!(typescript.requirement, "^5.7.0");
    assert_eq!(typescript.constraint.as_deref(), Some("^5.7.0"));
    assert_eq!(typescript.manifest.to_str(), Some("package.json"));
    assert_eq!(
        report
            .dependencies
            .iter()
            .filter(|d| d.name == "react")
            .count(),
        2
    );
}

#[test]
fn mixed_nested_projects_are_discovered_without_modification_or_script_execution() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("packages/ui")).unwrap();
    let manifests = [
        (
            "pyproject.toml",
            include_str!("../../../tests/fixtures/python/pyproject.toml"),
        ),
        (
            "package.json",
            include_str!("../../../tests/fixtures/typescript/package.json"),
        ),
        (
            "packages/ui/package.json",
            include_str!("../../../tests/fixtures/typescript/packages/ui/package.json"),
        ),
    ];
    for (path, text) in manifests {
        fs::write(root.path().join(path), text).unwrap();
    }
    let first = scan(root.path()).unwrap();
    assert!(first.diagnostics.is_empty());
    assert_eq!(first.dependencies.len(), 11);
    assert_eq!(first.manifests.len(), 3);
    assert_eq!(first, scan(root.path()).unwrap());
    for (path, text) in manifests {
        assert_eq!(fs::read_to_string(root.path().join(path)).unwrap(), text);
    }
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 3);
    assert_eq!(
        fs::read_dir(root.path().join("packages/ui"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn npm_ranges_include_hyphens_comparators_wildcards_and_prereleases() {
    let root = tempfile::tempdir().unwrap();
    let contents = r#"{"dependencies":{"hyphen":"1.2.3 - 2.0.0","wildcard":"*","empty":"","prerelease":"^2.0.0-beta.1","comparators":">=1 <3","union":"^1 || ~2","partial":"1.2"}}"#;
    fs::write(root.path().join("package.json"), contents).unwrap();
    let report = scan(root.path()).unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_eq!(report.dependencies.len(), 7);
    assert_eq!(
        report
            .dependencies
            .iter()
            .find(|d| d.name == "empty")
            .unwrap()
            .constraint,
        None
    );
    assert_eq!(
        report
            .dependencies
            .iter()
            .find(|d| d.name == "wildcard")
            .unwrap()
            .constraint
            .as_deref(),
        Some("*")
    );
}

#[test]
fn unsupported_npm_sources_are_explicit_without_echoing_credentials() {
    let root = tempfile::tempdir().unwrap();
    for value in [
        "latest",
        "next",
        "workspace:*",
        "file:../local",
        "link:../local",
        "npm:other@^1",
        "https://user:secret@example.com/pkg.tgz",
        "git+ssh://git@example.com/repo",
        "owner/repository",
    ] {
        fs::write(
            root.path().join("package.json"),
            format!(r#"{{"dependencies":{{"example":"{value}"}}}}"#),
        )
        .unwrap();
        let report = scan(root.path()).unwrap();
        assert!(report.dependencies.is_empty());
        assert_eq!(report.diagnostics.len(), 1, "{value}");
        assert_eq!(
            report.diagnostics[0].code,
            upkeep_core::DiagnosticCode::Unsupported,
            "{value}"
        );
        assert!(!format!("{report:?}").contains("secret"));
    }
}

#[test]
fn invalid_npm_manifests_and_entries_are_reported_while_retaining_valid_entries() {
    use upkeep_core::DiagnosticCode::{InvalidDependency, InvalidManifest, Unsupported};
    let root = tempfile::tempdir().unwrap();
    for (contents, code) in [
        ("{", InvalidManifest),
        ("[]", InvalidManifest),
        (r#"{"dependencies":[]}"#, InvalidManifest),
        (r#"{"dependencies":{"bad":42}}"#, InvalidDependency),
        (r#"{"dependencies":{"bad/name":"^1"}}"#, InvalidDependency),
        (r#"{"dependencies":{"bad":"^wat"}}"#, InvalidDependency),
        (r#"{"overrides":{"react":"^19"}}"#, Unsupported),
        (r#"{"resolutions":{"react":"^19"}}"#, Unsupported),
    ] {
        fs::write(root.path().join("package.json"), contents).unwrap();
        let report = scan(root.path()).unwrap();
        assert_eq!(report.diagnostics.len(), 1, "{contents}");
        assert_eq!(report.diagnostics[0].code, code, "{contents}");
    }
    fs::write(
        root.path().join("package.json"),
        r#"{"dependencies":{"valid":"^1","invalid":"^wat"}}"#,
    )
    .unwrap();
    let report = scan(root.path()).unwrap();
    assert_eq!(report.dependencies.len(), 1);
    assert_eq!(report.dependencies[0].name, "valid");
    assert_eq!(report.diagnostics.len(), 1);
}

#[test]
fn disabled_managers_do_not_parse_their_manifests() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("pyproject.toml"),
        "[project]\ndependencies=['requests']",
    )
    .unwrap();
    fs::write(root.path().join("package.json"), "invalid JSON").unwrap();
    let python_only = upkeep_managers::scan_with_options(
        root.path(),
        upkeep_managers::ScanOptions {
            python: true,
            npm: false,
        },
    )
    .unwrap();
    assert!(python_only.diagnostics.is_empty());
    assert_eq!(python_only.dependencies.len(), 1);
    fs::write(root.path().join("pyproject.toml"), "invalid TOML").unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"devDependencies":{"typescript":"^5"}}"#,
    )
    .unwrap();
    let npm_only = upkeep_managers::scan_with_options(
        root.path(),
        upkeep_managers::ScanOptions {
            python: false,
            npm: true,
        },
    )
    .unwrap();
    assert!(npm_only.diagnostics.is_empty());
    assert_eq!(npm_only.dependencies.len(), 1);
    assert_eq!(npm_only.dependencies[0].name, "typescript");
    assert!(
        upkeep_managers::scan_with_options(
            root.path(),
            upkeep_managers::ScanOptions {
                python: false,
                npm: false
            }
        )
        .unwrap()
        .manifests
        .is_empty()
    );
}

#[test]
fn npm_manifests_in_ignored_directories_are_not_parsed() {
    let root = tempfile::tempdir().unwrap();
    for name in ["node_modules", "dist", "build", "target", ".git", ".venv"] {
        fs::create_dir(root.path().join(name)).unwrap();
        fs::write(root.path().join(name).join("package.json"), "invalid JSON").unwrap();
    }
    let report = scan(root.path()).unwrap();
    assert!(report.manifests.is_empty());
    assert!(report.diagnostics.is_empty());
}

#[test]
fn npm_requirements_share_the_report_and_size_budgets() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("package.json"),
        format!(
            r#"{{"dependencies":{{"large":"{}"}}}}"#,
            "a".repeat(upkeep_managers::MAX_REQUIREMENT_BYTES + 1)
        ),
    )
    .unwrap();
    let report = scan(root.path()).unwrap();
    assert!(report.dependencies.is_empty());
    assert_eq!(
        report.diagnostics[0].code,
        upkeep_core::DiagnosticCode::Limit
    );
}

#[test]
fn inventory_serializes_excluded_paths_with_portable_separators() {
    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    std::fs::write(nested.join("package.json"), "{}").unwrap();
    let report = upkeep_managers::inventory(
        root.path(),
        upkeep_managers::ScanOptions {
            python: true,
            npm: false,
        },
    )
    .unwrap();
    let serialized = serde_json::to_value(report).unwrap();
    assert_eq!(
        serialized["excluded_manifests"],
        serde_json::json!(["nested/package.json"])
    );
}

#[test]
fn duplicate_uv_edges_share_one_declaration_but_ambiguous_versions_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("pyproject.toml"),
        include_str!("../../../tests/fixtures/inventory/uv/pyproject.toml"),
    )
    .unwrap();
    let lock = include_str!("../../../tests/fixtures/inventory/uv/uv.lock").replace(
        r#"{ name = "widget" },"#,
        r#"{ name = "widget" }, { name = "widget" },"#,
    );
    let path = root.path().join("uv.lock");
    fs::write(&path, &lock).unwrap();
    let read = || upkeep_managers::inventory(root.path(), Default::default()).unwrap();
    let report = read();
    assert!(report.diagnostics.is_empty());
    assert_eq!(report.resolved.len(), 1);
    assert_eq!(
        report.resolved[0].declarations,
        report.discovery.dependencies
    );

    let second = r#"
[[package]]
name = "widget"
version = "1.3.0"
source = { registry = "../fixture-index" }
"#;
    fs::write(path, lock + second).unwrap();
    let report = read();
    assert!(report.resolved.is_empty());
    assert_eq!(report.diagnostics.len(), 1);
    assert_eq!(
        report.diagnostics[0].diagnostic.code,
        upkeep_core::DiagnosticCode::Unsupported
    );
    assert!(
        report.diagnostics[0]
            .diagnostic
            .message
            .contains("ambiguous version")
    );
}

#[test]
fn optional_peer_must_match_its_declaration_when_installed() {
    let root = tempfile::tempdir().unwrap();
    let manifest = serde_json::json!({
        "peerDependencies": {"@scope/widget": "^1"},
        "peerDependenciesMeta": {"@scope/widget": {"optional": true}}
    });
    fs::write(root.path().join("package.json"), manifest.to_string()).unwrap();
    let mut lock = serde_json::json!({
        "lockfileVersion": 3,
        "packages": {"": manifest, "node_modules/@scope/widget": {"version": "1.2.3"}}
    });
    let read = |lock: &serde_json::Value| {
        fs::write(root.path().join("package-lock.json"), lock.to_string()).unwrap();
        upkeep_managers::inventory(root.path(), Default::default()).unwrap()
    };
    let report = read(&lock);
    assert!(report.diagnostics.is_empty());
    assert_eq!(report.resolved.len(), 1);
    assert_eq!(
        report.resolved[0].declarations,
        report.discovery.dependencies
    );
    lock["packages"]["node_modules/@scope/widget"]["version"] = "2.0.0".into();
    let report = read(&lock);
    assert!(report.resolved.is_empty());
    assert_eq!(report.diagnostics.len(), 1);
    assert_eq!(
        report.diagnostics[0].diagnostic.code,
        upkeep_core::DiagnosticCode::InvalidManifest
    );
}

#[test]
fn dependency_groups_preserve_source_declarations_and_validate_includes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("pyproject.toml");
    fs::write(&path, "[dependency-groups]\nTest_Tools=['pytest>=8']\nall=[{include-group='test-tools'}, 'coverage']").unwrap();
    let report = scan(root.path()).unwrap();
    assert!(report.diagnostics.is_empty());
    assert_eq!(report.dependencies.len(), 2);
    assert_eq!(report.dependencies[0].group, "dependency-group:Test_Tools");
    assert_eq!(report.dependencies[1].group, "dependency-group:all");
    for invalid in [
        "a=[{include-group='b'}]\nb=[{include-group='a'}]",
        "a=[]\nA=[]",
        "a=[{include-group='missing'}]",
        "a=[{include-group='a', other='bad'}]",
    ] {
        fs::write(&path, format!("[dependency-groups]\n{invalid}")).unwrap();
        let report = scan(root.path()).unwrap();
        assert_eq!(report.diagnostics.len(), 1);
        assert!(report.dependencies.is_empty());
    }
}
