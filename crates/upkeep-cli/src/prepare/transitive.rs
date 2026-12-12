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

fn update(original: &str, change: &Change, body: &[u8]) -> Result<Value, Failure> {
    let invalid = || fail("invalid transitive npm publication");
    let mut lock: Value = serde_json::from_str(original).map_err(|_| invalid())?;
    let publication: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
    let dist = &publication["versions"][change.target]["dist"];
    let path = format!("node_modules/{}", change.dep.name);
    let entry = lock["packages"].get_mut(&path).ok_or_else(invalid)?;
    if entry["version"] != change.baseline {
        return Err(fail("transitive npm baseline differs from plan"));
    }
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
