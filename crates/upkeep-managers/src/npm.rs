//! npm package.json declarations used by TypeScript and JavaScript projects.
use super::{MAX_RECORDS, MAX_REQUIREMENT_BYTES, diagnostic};
use std::path::Path;
use upkeep_core::{Dependency, DiagnosticCode, Ecosystem, ScanReport};

pub(super) fn parse_manifest(contents: &str, path: &Path, report: &mut ScanReport) {
    let document: serde_json::Map<String, serde_json::Value> = match serde_json::from_str(contents)
    {
        Ok(document) => document,
        Err(_) => {
            diagnostic(
                report,
                path,
                DiagnosticCode::InvalidManifest,
                "invalid JSON object; validate package.json syntax",
            );
            return;
        }
    };
    for key in ["overrides", "resolutions"] {
        if document.contains_key(key) {
            diagnostic(
                report,
                path,
                DiagnosticCode::Unsupported,
                &format!(
                    "package.json {key} are not supported; only dependency sections are scanned"
                ),
            );
        }
    }
    for group in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        let Some(value) = document.get(group) else {
            continue;
        };
        let Some(dependencies) = value.as_object() else {
            diagnostic(
                report,
                path,
                DiagnosticCode::InvalidManifest,
                &format!("{group} must be an object mapping package names to npm version strings"),
            );
            continue;
        };
        for (name, value) in dependencies {
            if report.dependencies.len() + report.diagnostics.len() >= MAX_RECORDS {
                diagnostic(
                    report,
                    path,
                    DiagnosticCode::Limit,
                    "report limit exceeded (10000 records); scan a smaller directory",
                );
                return;
            }
            let Some(requirement) = value.as_str() else {
                diagnostic(
                    report,
                    path,
                    DiagnosticCode::InvalidDependency,
                    &format!("{group} contains a non-string dependency value"),
                );
                continue;
            };
            if name.len() + requirement.len() > MAX_REQUIREMENT_BYTES {
                diagnostic(
                    report,
                    path,
                    DiagnosticCode::Limit,
                    "npm dependency exceeds the 4 KiB requirement limit",
                );
                continue;
            }
            if !valid_name(name) {
                diagnostic(
                    report,
                    path,
                    DiagnosticCode::InvalidDependency,
                    &format!("{group} contains an invalid npm package name"),
                );
                continue;
            }
            let range = requirement.trim();
            // npm treats an empty dependency value as unconstrained (equivalent to *).
            if !range.is_empty() && node_semver::Range::parse(range).is_err() {
                // Keep URL credentials and malformed declarations out of diagnostics.
                let unsupported = range.contains([':', '/'])
                    || range.starts_with("git@")
                    || (range.starts_with(|c: char| c.is_ascii_alphabetic())
                        && range
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')));
                let (code, message) = if unsupported {
                    (
                        DiagnosticCode::Unsupported,
                        "tags, aliases, Git/URL/file references and workspace protocols are not supported",
                    )
                } else {
                    (
                        DiagnosticCode::InvalidDependency,
                        "invalid npm version range",
                    )
                };
                diagnostic(
                    report,
                    path,
                    code,
                    &format!("{group} entry for {name}: {message}"),
                );
                continue;
            }
            report.dependencies.push(Dependency {
                manifest: path.to_owned(),
                group: group.to_owned(),
                name: name.clone(),
                ecosystem: Ecosystem::Npm,
                requirement: requirement.to_owned(),
                constraint: if range.is_empty() {
                    None
                } else {
                    Some(range.to_owned())
                },
            });
        }
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && !part.starts_with(['.', '_'])
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    };
    if let Some(scoped) = name.strip_prefix('@') {
        scoped
            .split_once('/')
            .is_some_and(|(scope, package)| part(scope) && part(package))
    } else {
        part(name)
    }
}
