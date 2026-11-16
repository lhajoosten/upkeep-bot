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
        ("[dependency-groups]\ndev=['pytest']", Unsupported),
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
