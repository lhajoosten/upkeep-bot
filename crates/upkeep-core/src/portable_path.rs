//! Serialization of repository-relative paths with portable separators.
use serde::{
    Serialize, Serializer,
    ser::{Error, SerializeMap},
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

fn portable(path: &Path) -> Result<String, &'static str> {
    let value = path.to_str().ok_or("repository path is not valid UTF-8")?;
    if cfg!(windows) {
        Ok(value.replace('\\', "/"))
    } else {
        Ok(value.to_owned())
    }
}

/// Serialize a repository-relative path using forward slashes.
pub fn path<P: AsRef<Path>, S: Serializer>(value: &P, serializer: S) -> Result<S::Ok, S::Error> {
    portable(value.as_ref())
        .map_err(S::Error::custom)?
        .serialize(serializer)
}

/// Serialize an optional repository-relative path using forward slashes.
pub fn optional_path<S: Serializer>(
    value: &Option<PathBuf>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    value
        .as_deref()
        .map(portable)
        .transpose()
        .map_err(S::Error::custom)?
        .serialize(serializer)
}

/// Serialize a list of repository-relative paths using forward slashes.
pub fn paths<S: Serializer>(values: &[PathBuf], serializer: S) -> Result<S::Ok, S::Error> {
    values
        .iter()
        .map(|p| portable(p))
        .collect::<Result<Vec<_>, _>>()
        .map_err(S::Error::custom)?
        .serialize(serializer)
}

/// Serialize a map keyed by repository-relative paths using forward slashes.
pub fn map<S: Serializer>(
    values: &BTreeMap<PathBuf, String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(Some(values.len()))?;
    for (path, value) in values {
        map.serialize_entry(&portable(path).map_err(S::Error::custom)?, value)?;
    }
    map.end()
}
