//! Seed a single proven leaf in an isolated npm lock, then require the offline
//! resolver to preserve that exact graph without overrides or manifest edits.
use super::{Change, Failure, NpmProvenance, fail};
use crate::advisories::leaf;
use serde_json::Value;

pub(super) fn seed(
    manifest: &str,
    original: &str,
    changes: &[Change],
    provenance: Option<&NpmProvenance>,
) -> Result<Option<Value>, Failure> {
    if !changes.iter().any(|change| leaf::selected(change.dep)) {
        return Ok(None);
    }
    let [change] = changes else {
        return Err(fail("prepare a transitive npm update separately"));
    };
    let dep = change.dep;
    if !change.lock_only
        || change.advisories.is_empty()
        || leaf::declarations(&dep.manifest, manifest, original)
            .as_ref()
            .and_then(|deps| deps.get(&dep.name))
            != Some(dep)
    {
        return Err(fail("unverified transitive npm path"));
    }
    let provenance = provenance.ok_or_else(|| fail("missing npm publication evidence"))?;
    let lock = provenance.with_metadata(&dep.name, |body| update(original, change, body))?;
    // Check the selected publication, including child edges and the parent's
    // original range, before exposing even a provisional lock to npm.
    provenance.verify_lock(manifest, &lock.to_string())?;
    Ok(Some(lock))
}

// Offline npm can trust a seeded lock entry without consulting the new
// package manifest. Only accept publications whose install metadata can be
// represented by our three-field edit. Never copy a stale lifecycle flag.
fn simple_publication(package: &Value) -> bool {
    const UNSUPPORTED: &[&str] = &[
        "bin",
        "engines",
        "os",
        "cpu",
        "libc",
        "funding",
        "deprecated",
        "workspaces",
        "acceptDependencies",
        "peerDependenciesMeta",
        "hasInstallScript",
        "hasShrinkwrap",
        "gypfile",
        "_integrity",
    ];
    let install_hooks = ["preinstall", "install", "postinstall", "prepare"];
    let scripts_safe = package.get("scripts").is_none_or(|scripts| {
        scripts.is_object() && install_hooks.iter().all(|hook| scripts.get(hook).is_none())
    });
    package.is_object()
        && scripts_safe
        && UNSUPPORTED.iter().all(|field| package.get(field).is_none())
        && package
            .get("_hasShrinkwrap")
            .is_none_or(|flag| flag == false)
        && package
            .get("directories")
            .is_none_or(|dirs| dirs.is_object() && dirs.get("bin").is_none())
}

fn check_metadata(entry: &Value, before: &Value, after: &Value) -> Result<(), Failure> {
    let simple_lock = entry.as_object().is_some_and(|fields| {
        fields.keys().all(|key| {
            matches!(
                key.as_str(),
                "name" | "version" | "resolved" | "integrity" | "dev" | "license"
            )
        })
    });
    if !simple_lock
        || !simple_publication(before)
        || !simple_publication(after)
        || before.get("license") != after.get("license")
        || entry
            .get("license")
            .is_some_and(|value| Some(value) != after.get("license"))
    {
        return Err(fail("unsupported transitive npm metadata"));
    }
    Ok(())
}

fn update(original: &str, change: &Change, body: &[u8]) -> Result<Value, Failure> {
    let invalid = || fail("invalid transitive npm publication");
    let mut lock: Value = serde_json::from_str(original).map_err(|_| invalid())?;
    let publication: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
    let before = &publication["versions"][change.baseline];
    let after = &publication["versions"][change.target];
    let dist = &after["dist"];
    let path = format!("node_modules/{}", change.dep.name);
    let entry = lock["packages"].get_mut(&path).ok_or_else(invalid)?;
    if entry["version"] != change.baseline {
        return Err(fail("transitive npm baseline differs from plan"));
    }
    check_metadata(entry, before, after)?;
    entry["version"] = Value::String(change.target.to_owned());
    entry["resolved"] = dist["tarball"].clone();
    entry["integrity"] = dist["integrity"].clone();
    Ok(lock)
}

pub(super) fn verify(seed: Option<Value>, lock: &str) -> Result<(), Failure> {
    if let Some(expected) = seed {
        let final_tree: Value =
            serde_json::from_str(lock).map_err(|_| fail("invalid resolved lock"))?;
        if expected != final_tree {
            return Err(fail("resolver changed the verified transitive npm graph"));
        }
    }
    Ok(())
}
