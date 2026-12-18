//! PEP 621 extraction with PEP 508 and PEP 440 semantics.
use super::{MAX_RECORDS, MAX_REQUIREMENT_BYTES, diagnostic};
use pep508_rs::{Requirement, VersionOrUrl};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};
use upkeep_core::{Dependency, DiagnosticCode, Ecosystem, ScanReport};

#[derive(Deserialize)]
struct Project {
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default, rename = "optional-dependencies")]
    optional: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    dynamic: Vec<String>,
}

pub(super) fn parse_manifest(contents: &str, path: &Path, report: &mut ScanReport) {
    let document: toml::Table = match toml::from_str(contents) {
        Ok(document) => document,
        Err(_) => {
            diagnostic(
                report,
                path,
                DiagnosticCode::InvalidManifest,
                "invalid TOML; validate pyproject.toml syntax",
            );
            return;
        }
    };
    report_unsupported_sections(&document, path, report);
    extract_groups(&document, path, report);
    let Some(project) = document.get("project") else {
        return;
    };
    let project: Project = match project.clone().try_into() {
        Ok(project) => project,
        Err(_) => {
            diagnostic(
                report,
                path,
                DiagnosticCode::InvalidManifest,
                "project dependencies/dynamic must be arrays of strings and optional-dependencies a table of string arrays",
            );
            return;
        }
    };
    for key in ["dependencies", "optional-dependencies"] {
        if project.dynamic.iter().any(|field| field == key) {
            diagnostic(
                report,
                path,
                DiagnosticCode::Unsupported,
                &format!("project.{key} is dynamic; static discovery cannot evaluate it"),
            );
        }
    }
    if !project.dynamic.iter().any(|field| field == "dependencies") {
        extract(project.dependencies, "project", path, report);
    }
    if !project
        .dynamic
        .iter()
        .any(|field| field == "optional-dependencies")
    {
        for (extra, dependencies) in project.optional {
            extract(dependencies, &format!("optional:{extra}"), path, report);
        }
    }
}

fn extract_groups(document: &toml::Table, path: &Path, report: &mut ScanReport) {
    match super::python_groups::parse(document) {
        Ok(groups) => {
            for group in groups.declared.into_values() {
                extract(
                    group.requirements,
                    &format!("dependency-group:{}", group.name),
                    path,
                    report,
                );
            }
        }
        Err(message) => diagnostic(report, path, DiagnosticCode::InvalidManifest, message),
    }
}

fn report_unsupported_sections(document: &toml::Table, path: &Path, report: &mut ScanReport) {
    if let Some(tool) = document.get("tool").and_then(toml::Value::as_table) {
        for name in ["poetry", "pdm", "uv"] {
            if let Some(value) = tool.get(name) {
                let has_dependencies = name == "poetry"
                    || value.as_table().is_some_and(|table| {
                        [
                            "dev-dependencies",
                            "sources",
                            "dependency-groups",
                            "override-dependencies",
                            "constraint-dependencies",
                        ]
                        .iter()
                        .any(|key| table.contains_key(*key))
                    });
                if has_dependencies {
                    diagnostic(
                        report,
                        path,
                        DiagnosticCode::Unsupported,
                        &format!(
                            "tool.{name} dependency declarations or source overrides are not supported; only PEP 621 sections are scanned"
                        ),
                    );
                }
            }
        }
    }
}

fn extract(declarations: Vec<String>, group: &str, path: &Path, report: &mut ScanReport) {
    for (index, declaration) in declarations.into_iter().enumerate() {
        if report.dependencies.len() + report.diagnostics.len() >= MAX_RECORDS {
            diagnostic(
                report,
                path,
                DiagnosticCode::Limit,
                "report limit exceeded (10000 records); scan a smaller directory",
            );
            return;
        }
        if declaration.len() > MAX_REQUIREMENT_BYTES
            || declaration
                .chars()
                .filter(|c| matches!(c, '(' | '['))
                .count()
                > 32
        {
            diagnostic(
                report,
                path,
                DiagnosticCode::Limit,
                &format!(
                    "{group} entry {} exceeds requirement limits (4 KiB or 32 opening delimiters)",
                    index + 1
                ),
            );
            continue;
        }
        let requirement: Requirement = match declaration.parse() {
            Ok(requirement) => requirement,
            Err(_) => {
                diagnostic(
                    report,
                    path,
                    DiagnosticCode::InvalidDependency,
                    &format!(
                        "{group} entry {} is not a valid PEP 508 requirement",
                        index + 1
                    ),
                );
                continue;
            }
        };
        let constraint = match requirement.version_or_url {
            Some(VersionOrUrl::Url(_)) => {
                diagnostic(
                    report,
                    path,
                    DiagnosticCode::Unsupported,
                    &format!(
                        "{group} entry {} uses a direct URL/path reference; registry constraints only are supported",
                        index + 1
                    ),
                );
                continue;
            }
            Some(VersionOrUrl::VersionSpecifier(specifier)) => Some(specifier.to_string()),
            None => None,
        };
        report.dependencies.push(Dependency {
            manifest: path.to_owned(),
            group: group.to_owned(),
            name: requirement.name.to_string(),
            ecosystem: Ecosystem::Python,
            requirement: declaration,
            constraint,
        });
    }
}
