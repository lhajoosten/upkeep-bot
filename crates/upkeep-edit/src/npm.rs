use crate::EditError;
use node_semver::Version;
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use serde_json::value::RawValue;
use std::{collections::BTreeMap, fmt, ops::Range};
use upkeep_core::Dependency;

struct Object<'a>(BTreeMap<String, &'a RawValue>);
impl<'de> Deserialize<'de> for Object<'de> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ObjectVisitor;
        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = Object<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object with unique keys")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut items = BTreeMap::new();
                while let Some((key, value)) = map.next_entry()? {
                    if items.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("duplicate field"));
                    }
                }
                Ok(Object(items))
            }
        }
        d.deserialize_map(ObjectVisitor)
    }
}
pub(super) fn replacement(
    contents: &str,
    dep: &Dependency,
    baseline: &str,
    target: &str,
) -> Result<(Range<usize>, String), EditError> {
    if !matches!(
        dep.group.as_str(),
        "dependencies" | "devDependencies" | "optionalDependencies" | "peerDependencies"
    ) {
        return Err(EditError::Invalid);
    }
    let root: Object = serde_json::from_str(contents).map_err(|_| EditError::Invalid)?;
    let group = root.0.get(&dep.group).ok_or(EditError::Stale)?;
    let packages: Object = serde_json::from_str(group.get()).map_err(|_| EditError::Invalid)?;
    let raw = packages.0.get(&dep.name).ok_or(EditError::Stale)?.get();
    let old: String = serde_json::from_str(raw).map_err(|_| EditError::Invalid)?;
    if old != dep.requirement {
        return Err(EditError::Stale);
    }
    let spelling = old.trim().strip_prefix('=').unwrap_or(old.trim()).trim();
    let current = Version::parse(spelling).map_err(|_| EditError::Version)?;
    if Version::parse(baseline).map_err(|_| EditError::Version)? != current
        || Version::parse(target).map_err(|_| EditError::Version)? <= current
    {
        return Err(EditError::Version);
    }
    // RawValue borrows the exact token from the original JSON input.
    let start = raw.as_ptr() as usize - contents.as_ptr() as usize;
    let offset = raw.find(spelling).ok_or(EditError::Invalid)?;
    Ok((
        start + offset..start + offset + spelling.len(),
        target.into(),
    ))
}

/// Replace an exact JSON string at a known object path.
pub(super) fn replace_at(
    contents: &str,
    path: &[&str],
    old: &str,
    new: &str,
) -> Result<String, EditError> {
    let mut raw = contents;
    for key in path {
        let map: Object = serde_json::from_str(raw).map_err(|_| EditError::Invalid)?;
        raw = map.0.get(*key).ok_or(EditError::Stale)?.get();
    }
    if serde_json::from_str::<String>(raw).ok().as_deref() != Some(old) {
        return Err(EditError::Stale);
    }
    let start = raw.as_ptr() as usize - contents.as_ptr() as usize;
    let mut edited = contents.to_owned();
    edited.replace_range(
        start..start + raw.len(),
        &serde_json::to_string(new).map_err(|_| EditError::Invalid)?,
    );
    Ok(edited)
}
