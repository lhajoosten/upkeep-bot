//! A byte-exact workflow pin edit without reserializing YAML.
use super::EditError;
use serde::Serialize;

/// A single replacement, relative to the exact input YAML bytes.
#[derive(Debug, Serialize)]
pub struct WorkflowEdit {
    /// Zero-based offset of the commit.
    pub offset: usize,
    /// Expected original bytes including an adjacent release annotation if present.
    pub before: String,
    /// Replacement bytes. Unrelated comments and whitespace are preserved.
    pub after: String,
}

/// Replace a previously verified literal full commit and any adjacent version annotation.
/// Returns a compact edit so unrelated workflow secrets never enter the dry-run report.
pub fn workflow_edit(
    text: &str,
    offset: usize,
    old: &str,
    new: &str,
    current: &str,
    target: &str,
) -> Result<WorkflowEdit, EditError> {
    if ![old, new]
        .iter()
        .all(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
        || old == new
        || ![current, target].iter().all(|v| valid_version(v))
    {
        return Err(EditError::Invalid);
    }
    let tail = text
        .get(offset..)
        .and_then(|part| part.strip_prefix(old))
        .ok_or(EditError::Stale)?;
    let mut edit = WorkflowEdit {
        offset,
        before: old.into(),
        after: new.into(),
    };
    if let Some(prefix) = annotation(tail, current)? {
        edit.before.push_str(prefix);
        edit.before.push_str(current);
        edit.after.push_str(prefix);
        edit.after.push_str(target);
    }
    Ok(edit)
}

fn valid_version(v: &str) -> bool {
    v.len() <= 64
        && v.split('.').count() == 3
        && v.split('.')
            .all(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

fn annotation<'a>(tail: &'a str, current: &str) -> Result<Option<&'a str>, EditError> {
    let line = tail.lines().next().unwrap_or_default();
    let rest = line
        .strip_prefix(['"', '\''])
        .unwrap_or(line)
        .trim_start_matches([' ', '\t']);
    let Some(version) = rest
        .strip_prefix('#')
        .map(str::trim_start)
        .and_then(|s| s.strip_prefix('v'))
    else {
        return Ok(None);
    };
    if !version.starts_with(|c: char| c.is_ascii_digit()) {
        return Ok(None);
    }
    if !version
        .strip_prefix(current)
        .is_some_and(|s| s.is_empty() || s.starts_with(char::is_whitespace))
    {
        return Err(EditError::Stale);
    }
    let prefix = &line[..line.len() - version.len()];
    if prefix.len() > 128 {
        return Err(EditError::Invalid);
    }
    Ok(Some(prefix))
}
