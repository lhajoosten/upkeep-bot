//! Minimal Cargo exact-pin edits, retaining surrounding TOML formatting.
use crate::EditError;
use serde::Deserialize;
use serde::de::{DeserializeSeed, Error, IgnoredAny, MapAccess, Visitor};
use std::fmt;

struct Locate<'a>(&'a [String]);

impl<'de> DeserializeSeed<'de> for Locate<'_> {
    type Value = toml::Spanned<String>;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        if self.0.is_empty() {
            return toml::Spanned::<String>::deserialize(deserializer);
        }
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Locate<'_> {
    type Value = toml::Spanned<String>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a unique Cargo dependency table")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let (key, remaining) = self
            .0
            .split_first()
            .ok_or_else(|| M::Error::custom("empty TOML path"))?;
        let mut result = None;
        while let Some(found) = map.next_key::<String>()? {
            if found == *key {
                if result.is_some() {
                    return Err(M::Error::custom("ambiguous TOML path"));
                }
                result = Some(map.next_value_seed(Locate(remaining))?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        result.ok_or_else(|| M::Error::custom("missing TOML path"))
    }
}

/// Update one exact `=version` Cargo dependency, preserving literal quote style and all other bytes.
pub fn update_cargo_pin(
    contents: &str,
    group: &[String],
    name: &str,
    old: &str,
    target: &str,
) -> Result<String, EditError> {
    let from = semver::Version::parse(old).map_err(|_| EditError::Version)?;
    let to = semver::Version::parse(target).map_err(|_| EditError::Version)?;
    if to <= from || contents.len() > 1024 * 1024 {
        return Err(EditError::Version);
    }
    let span = locate_span(contents, group, name)?;
    let expected = format!("={old}");
    if span.get_ref() != &expected {
        return Err(EditError::Stale);
    }
    let range = span.span();
    let raw = contents.get(range.clone()).ok_or(EditError::Invalid)?;
    if raw != format!("\"{expected}\"") && raw != format!("'{expected}'") {
        return Err(EditError::Invalid);
    }
    let mut edited = contents.to_owned();
    edited.replace_range(range.start + 1..range.end - 1, &format!("={target}"));
    Ok(edited)
}

fn locate_span(
    contents: &str,
    group: &[String],
    name: &str,
) -> Result<toml::Spanned<String>, EditError> {
    let doc: toml::Value = toml::from_str(contents).map_err(|_| EditError::Invalid)?;
    let mut keys = group.to_vec();
    keys.push(name.to_owned());
    let value = keys
        .iter()
        .try_fold(&doc, |table, key| table.get(key).ok_or(EditError::Stale))?;
    if value.is_table() {
        keys.push("version".into());
    }
    Locate(&keys)
        .deserialize(toml::de::Deserializer::parse(contents).map_err(|_| EditError::Invalid)?)
        .map_err(|_| EditError::Stale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_only_the_exact_target_alias_version() -> Result<(), EditError> {
        let doc = "[dependencies]\nthing = '=1.0.0'\n[target.'cfg(windows)'.dependencies]\nthing = {package = \"other\", version = '=1.0.0', features = ['one']} # keep\n";
        let section = [
            "target".into(),
            "cfg(windows)".into(),
            "dependencies".into(),
        ];
        let edited = update_cargo_pin(doc, &section, "thing", "1.0.0", "1.0.1")?;
        assert_eq!(
            edited,
            doc.replace("version = '=1.0.0'", "version = '=1.0.1'")
        );
        assert!(update_cargo_pin(doc, &section, "thing", "1.0.2", "1.0.3").is_err());
        Ok(())
    }
}
