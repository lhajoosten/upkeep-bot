//! Change only a pinned catalog scalar. Never reserialize workspace YAML.
use crate::EditError;
use node_semver::Version;
use serde::Deserialize;
use serde_saphyr::Spanned;
use std::collections::BTreeMap;

type Catalog = BTreeMap<String, Spanned<String>>;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Workspace {
    catalog: Catalog,
    catalogs: BTreeMap<String, Catalog>,
}

fn read<T: serde::de::DeserializeOwned>(input: &str) -> Result<T, EditError> {
    let options = serde_saphyr::options! {
        with_snippet: false,
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::Error,
        reject_unsupported_tags: true,
        budget: serde_saphyr::budget! {
            max_depth: 32,
            max_events: 65536,
            max_total_scalar_bytes: 1024 * 1024,
        },
    };
    serde_saphyr::from_str_with_options(input, options).map_err(|_| EditError::Invalid)
}

fn exact(value: &str) -> Result<Version, EditError> {
    if value.len() > 256 {
        return Err(EditError::Version);
    }
    let version = Version::parse(value).map_err(|_| EditError::Version)?;
    if version.to_string() != value {
        return Err(EditError::Version);
    }
    Ok(version)
}

fn scalar_offset(source: &str, value: &Spanned<String>) -> Result<usize, EditError> {
    let mut lines = source.split_inclusive('\n');
    let row = value
        .defined
        .line()
        .checked_sub(1)
        .ok_or(EditError::Invalid)?;
    let col = value
        .defined
        .column()
        .checked_sub(1)
        .ok_or(EditError::Invalid)?;
    let prefix: usize = lines.by_ref().take(row as usize).map(str::len).sum();
    let line = lines.next().ok_or(EditError::Invalid)?;
    let (offset, start) = line
        .char_indices()
        .nth(col as usize)
        .ok_or(EditError::Invalid)?;
    let index = prefix + offset + usize::from(matches!(start, '\'' | '"'));
    if !source[index..].starts_with(&value.value) {
        return Err(EditError::Invalid);
    }
    Ok(index)
}

fn catalog_section<'a>(
    workspace: &'a Workspace,
    expected: &'a mut serde_json::Value,
    catalog: &str,
) -> Result<(&'a Catalog, &'a mut serde_json::Value), EditError> {
    let (entries, section) = if catalog == "default" && expected.get("catalog").is_some() {
        if workspace.catalogs.contains_key("default") {
            return Err(EditError::Invalid);
        }
        (&workspace.catalog, &mut expected["catalog"])
    } else {
        (
            workspace.catalogs.get(catalog).ok_or(EditError::Stale)?,
            &mut expected["catalogs"][catalog],
        )
    };
    Ok((entries, section))
}

/// Rewrite an exact pnpm catalog pin, preserving references and all other bytes.
/// Use `default` for the top-level catalog. The caller must regenerate the lock.
pub fn update_catalog_pin(
    source: &str,
    catalog: &str,
    package: &str,
    from: &str,
    to: &str,
) -> Result<String, EditError> {
    validate_versions(source, from, to)?;
    let workspace: Workspace = read(source)?;
    let mut expected: serde_json::Value = read(source)?;
    let (entries, section) = catalog_section(&workspace, &mut expected, catalog)?;
    let value = entries.get(package).ok_or(EditError::Stale)?;
    if value.value != from {
        return Err(EditError::Stale);
    }
    let start = scalar_offset(source, value)?;
    let mut updated = source.to_owned();
    updated.replace_range(start..start + from.len(), to);
    section[package] = to.into();
    // Reject aliases or any edit that would modify an additional setting.
    if read::<serde_json::Value>(&updated)? != expected {
        return Err(EditError::Invalid);
    }
    Ok(updated)
}

fn validate_versions(source: &str, from: &str, to: &str) -> Result<(), EditError> {
    if source.len() > 1024 * 1024 {
        return Err(EditError::Invalid);
    }
    if exact(to)? <= exact(from)? {
        return Err(EditError::Version);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_scalar_only() -> Result<(), EditError> {
        let input = "# ü\r\ncatalog:\r\n  a: '1.0.0' # pin\r\ncatalogs:\r\n  tools: {a: 1.0.0}\r\n";
        let result = update_catalog_pin(input, "default", "a", "1.0.0", "1.0.1")?;
        assert_eq!(result, input.replacen("1.0.0", "1.0.1", 1));
        assert_eq!(
            update_catalog_pin(input, "tools", "a", "1.0.0", "1.0.2")?,
            input.replace("a: 1.0.0", "a: 1.0.2")
        );
        Ok(())
    }

    #[test]
    fn nested_default_catalog() -> Result<(), EditError> {
        let input = "catalogs: {default: {semver: '7.7.1'}}";
        assert_eq!(
            update_catalog_pin(input, "default", "semver", "7.7.1", "7.7.2")?,
            input.replace("7.7.1", "7.7.2")
        );
        let ambiguous = format!("catalog: {{semver: '7.7.1'}}\n{input}");
        assert!(update_catalog_pin(&ambiguous, "default", "semver", "7.7.1", "7.7.2").is_err());
        Ok(())
    }

    #[test]
    fn reject_unsafe_or_stale_edits() {
        for input in [
            "catalog: {a: 1.0.0, a: 1.0.0}",
            "catalog: {a: ^1.0.0}",
            "catalog: {a: &v 1.0.0, b: *v}",
            "catalog: {a: 1.0.1}",
        ] {
            assert!(update_catalog_pin(input, "default", "a", "1.0.0", "1.0.2").is_err());
        }
    }
}
