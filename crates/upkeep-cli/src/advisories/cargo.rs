//! A single root dependency, with a frozen crates.io graph and trusted archive seed.
use super::{BTreeMap, BTreeSet, Ecosystem, Failure, Path, read_scanner_report, reported_fixes};
use crate::{
    digest_bytes,
    pr_context::{Member, Prepared, Remediation, SecurityEvidence, read},
    resolver,
};
use serde::Deserialize;

fn fail(message: &str) -> Failure {
    Failure::new(5, message)
}

#[derive(Deserialize)]
struct Lock {
    package: Vec<Crate>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Crate {
    name: String,
    version: String,
    source: Option<String>,
    checksum: Option<String>,
    #[serde(default)]
    dependencies: Vec<String>,
}
type Graph = BTreeMap<String, Crate>;

fn verify_lock_entry(item: &Crate, cache: &Path, member: &Member) -> Result<(), Failure> {
    if !item
        .name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        || item.name.is_empty()
        || semver::Version::parse(&item.version).is_err()
    {
        return Err(fail("invalid crate identity"));
    }
    if item.source.is_some() {
        return verify_archive(item, cache);
    }
    if item.checksum.is_some()
        || item.dependencies.as_slice() != std::slice::from_ref(&member.declaration.name)
    {
        return Err(fail("require one direct Cargo dependency"));
    }
    Ok(())
}

fn verify_archive(item: &Crate, cache: &Path) -> Result<(), Failure> {
    if item.source.as_deref() != Some("registry+https://github.com/rust-lang/crates.io-index") {
        return Err(fail("require crates.io sources"));
    }
    let file = cache
        .join("registry/cache/index.crates.io-1949cf8c6b5b557f")
        .join(format!("{}-{}.crate", item.name, item.version));
    let hash = digest_bytes(&read(&file, 32 * 1024 * 1024)?);
    if item.checksum.as_ref() != Some(&hash) {
        return Err(fail("Cargo archive checksum mismatch"));
    }
    Ok(())
}

fn graph(dir: &Path, cache: &Path, member: &Member, version: &str) -> Result<Graph, Failure> {
    let data = read(&dir.join("Cargo.lock"), 16 * 1024 * 1024)?;
    let lock: Lock = toml::from_str(
        std::str::from_utf8(&data).map_err(|_| fail("invalid Cargo lock encoding"))?,
    )
    .map_err(|_| fail("unsupported Cargo advisory graph"))?;
    let mut graph = Graph::new();
    let mut roots = 0;
    for item in lock.package {
        verify_lock_entry(&item, cache, member)?;
        roots += usize::from(item.source.is_none());
        if graph.insert(item.name.clone(), item).is_some() {
            return Err(fail("ambiguous Cargo advisory inventory"));
        }
    }
    if roots != 1
        || graph
            .get(&member.declaration.name)
            .is_none_or(|p| p.version != version || p.source.is_none())
        || graph
            .values()
            .flat_map(|p| &p.dependencies)
            .any(|d| !graph.contains_key(d))
    {
        return Err(fail("incomplete Cargo advisory graph"));
    }
    Ok(graph)
}

fn verify_scan_coverage(
    r: &super::ScanResult,
    graph: &Graph,
    member: &Member,
) -> Result<(), Failure> {
    let packages = r.packages.as_deref().unwrap_or_default();
    let names: BTreeSet<_> = packages.iter().map(|p| &p.name).collect();
    if r.target != member.lockfile
        || r.kind != "cargo"
        || r.class != "lang-pkgs"
        || packages.len() != graph.len()
        || names.len() != graph.len()
        || packages
            .iter()
            .any(|p| graph.get(&p.name).is_none_or(|c| c.version != p.version))
    {
        return Err(fail("incomplete or stale Cargo scanner coverage"));
    }
    Ok(())
}

fn verified_finding(v: &super::Vulnerability, member: &Member) -> bool {
    let (fixes, status) = reported_fixes(Ecosystem::Cargo, &v.fixed_version);
    v.pkg_name == member.declaration.name
        && v.installed_version == member.baseline
        && status == "reported"
        && fixes.contains(&member.target)
        && valid_advisory_id(&v.id)
}

fn valid_advisory_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

fn assess(
    path: &Path,
    graph: &Graph,
    m: &Member,
    after: bool,
) -> Result<(BTreeSet<String>, String), Failure> {
    let (results, _, hash) = read_scanner_report(path)?;
    let [r] = results.as_slice() else {
        return Err(fail("expected one Cargo scan target"));
    };
    verify_scan_coverage(r, graph, m)?;
    if after && !r.vulnerabilities.is_empty() {
        return Err(fail("unexpected, unresolved or incompatible Cargo finding"));
    }
    let mut ids = BTreeSet::new();
    for v in &r.vulnerabilities {
        if !verified_finding(v, m) || !ids.insert(v.id.clone()) {
            return Err(fail("unexpected, unresolved or incompatible Cargo finding"));
        }
    }
    if !after && ids.is_empty() {
        return Err(fail("missing direct Cargo advisory"));
    }
    Ok((ids, hash))
}

fn verify_patch_member(m: &Member) -> Result<(), Failure> {
    if m.lockfile != Path::new("Cargo.lock")
        || m.declaration.manifest != Path::new("Cargo.toml")
        || m.declaration.group != format!("dependencies/{}", m.declaration.name)
        || m.category != "patch"
    {
        return Err(fail("require a direct root Cargo patch update"));
    }
    Ok(())
}

fn verify_graph_change(mut old: Graph, new: &Graph, m: &Member) -> Result<(), Failure> {
    let target = new
        .get(&m.declaration.name)
        .ok_or_else(|| fail("missing updated crate"))?;
    let previous = old
        .get_mut(&m.declaration.name)
        .ok_or_else(|| fail("missing baseline crate"))?;
    previous.version.clone_from(&target.version);
    previous.checksum.clone_from(&target.checksum);
    if old != *new {
        return Err(fail("Cargo advisory update changed the dependency graph"));
    }
    Ok(())
}

pub(crate) fn verify(
    report: &Prepared,
    scratch: &Path,
    cache: &Path,
    plan: &Path,
    scanner: String,
) -> Result<SecurityEvidence, Failure> {
    let [m] = report.updates.as_slice() else {
        return Err(fail("require one Cargo candidate"));
    };
    verify_patch_member(m)?;
    let old = graph(&scratch.join("a"), cache, m, &m.baseline)?;
    let new = graph(&scratch.join("b"), cache, m, &m.target)?;
    let (expected, planning_report_sha256) = assess(plan, &old, m, false)?;
    let scan = |side: &str, graph: &Graph| {
        let file = tempfile::NamedTempFile::new().map_err(|_| fail("cannot stage Cargo rescan"))?;
        resolver::scan(&scratch.join(side), &scanner, file.path())?;
        assess(file.path(), graph, m, side == "b")
    };
    let (cleared, before_sha256) = scan("a", &old)?;
    if cleared != expected {
        return Err(fail("Cargo advisory set changed since planning"));
    }
    verify_graph_change(old, &new, m)?;
    let (remaining, after_sha256) = scan("b", &new)?;
    Ok(SecurityEvidence {
        scanner_image: scanner,
        planning_report_sha256,
        before_sha256,
        after_sha256,
        unresolved_findings: Some(vec![]),
        checks: vec![Remediation {
            package: m.declaration.name.clone(),
            lockfile: m.lockfile.clone(),
            baseline: m.baseline.clone(),
            target: m.target.clone(),
            cleared,
            remaining,
        }],
    })
}

/// Selection is provisional until inventory, archives and both scans agree.
pub(crate) fn candidate(plan: &Path, from: &str) -> Result<String, Failure> {
    let (results, _, _) = read_scanner_report(plan)?;
    let [result] = results.as_slice() else {
        return Err(fail("require one Cargo advisory target"));
    };
    let old = semver::Version::parse(from).map_err(|_| fail("invalid Cargo baseline"))?;
    let mut common = None::<BTreeSet<semver::Version>>;
    for finding in &result.vulnerabilities {
        let (fixes, status) = reported_fixes(Ecosystem::Cargo, &finding.fixed_version);
        if status != "reported" {
            return Err(fail("incomplete Cargo fix evidence"));
        }
        let patches = fixes
            .iter()
            .filter_map(|s| semver::Version::parse(s).ok())
            .filter(|v| {
                v.major == old.major
                    && v.minor == old.minor
                    && v.patch > old.patch
                    && v.pre.is_empty()
                    && v.build.is_empty()
            })
            .collect::<BTreeSet<_>>();
        common = Some(match common {
            None => patches,
            Some(prev) => prev.intersection(&patches).cloned().collect(),
        });
    }
    common
        .and_then(|mut versions| versions.pop_first())
        .map(|v| v.to_string())
        .ok_or_else(|| fail("no shared stable Cargo patch fix"))
}

#[cfg(test)]
mod tests;
