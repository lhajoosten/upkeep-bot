//! Append-only replacement of routine grouped drafts on one immutable target.
//! The PR text is invariant. Each commit identifies its own preparation evidence.
use super::{Failure, Page, Remote, commit_id};
use crate::azure::{Changes, Retained, digest_bytes, pr_context::Prepared};
use serde_json::Value;

pub(super) const MAX_COMMITS: usize = 32;

fn invalid() -> Failure {
    Failure::new(5, "invalid refreshable group commit or ownership history")
}

pub(in crate::azure) fn marker(report: &Prepared) -> Result<String, Failure> {
    let digest = digest_bytes(&serde_json::to_vec(report).map_err(|_| invalid())?);
    Ok(format!(
        "Upkeep group: {} updates\n\nBase: {}\nPatch-SHA256: {}\nReport-SHA256: {digest}",
        report.updates.len(),
        report.base_revision,
        report.patch_sha256
    ))
}

fn sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub(super) fn parse(commit: &Value) -> Result<(&str, &str, &str), Failure> {
    let comment = commit["comment"]
        .as_str()
        .filter(|_| commit["commentTruncated"] != true)
        .ok_or_else(invalid)?
        .trim_end();
    let (count, rest) = comment
        .strip_prefix("Upkeep group: ")
        .and_then(|s| s.split_once(" updates\n\nBase: "))
        .ok_or_else(invalid)?;
    let (base, rest) = rest.split_once("\nPatch-SHA256: ").ok_or_else(invalid)?;
    let (patch, report) = rest.split_once("\nReport-SHA256: ").ok_or_else(invalid)?;
    if count.parse::<usize>().unwrap_or_default() == 0
        || base.len() != 40
        || !base.bytes().all(|c| c.is_ascii_hexdigit())
        || !sha256(patch)
        || !sha256(report)
    {
        return Err(invalid());
    }
    Ok((base, comment, patch))
}

fn parent<'a>(commit: &'a Value, head: &str, base: &str) -> Result<&'a str, Failure> {
    if commit["commitId"] != head
        || parse(commit)?.0 != base
        || !commit["parents"].as_array().is_some_and(|p| p.len() == 1)
    {
        return Err(invalid());
    }
    commit_id(commit.pointer("/parents/0"))
}

fn previous<'a>(push: &'a Value, bot: &str, source: &str, head: &str) -> Result<&'a str, Failure> {
    if !push
        .pointer("/pushedBy/id")
        .and_then(Value::as_str)
        .is_some_and(|id| id.eq_ignore_ascii_case(bot))
    {
        return Err(invalid());
    }
    let [update] = push["refUpdates"]
        .as_array()
        .ok_or_else(invalid)?
        .as_slice()
    else {
        return Err(invalid());
    };
    if update["name"] != source || update["newObjectId"] != head {
        return Err(invalid());
    }
    commit_id(update.get("oldObjectId"))
}

impl Remote {
    pub(super) fn marker(&self, report: &Prepared) -> Result<String, Failure> {
        if self.refreshable_groups {
            marker(report)
        } else {
            Ok(format!(
                "Upkeep dependency update\n\nBase: {}\nPatch-SHA256: {}",
                report.base_revision, report.patch_sha256
            ))
        }
    }

    // Every source-ref update must be a one-parent fast-forward by the bot.
    // The creation of the branch at the base is outside the proposal chain.
    pub(super) fn group_history(
        &self,
        source: &str,
        head: &str,
        marker: &str,
        bot: &str,
        base: &str,
    ) -> Result<usize, Failure> {
        let pushes: Page<Value> = self.get(
            "pushes",
            &[
                ("searchCriteria.refName", source),
                ("searchCriteria.includeRefUpdates", "true"),
                ("$top", "33"),
            ],
        )?;
        let mut current = head.to_owned();
        for (i, push) in pushes.value.iter().take(MAX_COMMITS).enumerate() {
            let commit: Value = self.get(&format!("commits/{current}"), &[])?;
            let prior = parent(&commit, &current, base)?;
            if i == 0 && parse(&commit)?.1 != marker {
                return Err(invalid());
            }
            if previous(push, bot, source, &current)? != prior {
                return Err(invalid());
            }
            if prior == base {
                return Ok(i + 1);
            }
            current = prior.to_owned();
        }
        Err(invalid())
    }

    // Completed PRs may have no source ref. Traverse immutable parent commits
    // and require their original bot pushes, even after branch deletion.
    pub(super) fn completed_group(&self, head: &str, base: &str, bot: &str) -> Result<(), Failure> {
        let mut current = head.to_owned();
        for _ in 0..MAX_COMMITS {
            let commit: Value = self.get(&format!("commits/{current}"), &[])?;
            if !commit
                .pointer("/push/pushedBy/id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.eq_ignore_ascii_case(bot))
            {
                return Err(invalid());
            }
            let prior = parent(&commit, &current, base)?;
            if prior == base {
                return Ok(());
            }
            current = prior.to_owned();
        }
        Err(invalid())
    }

    // Parent-relative changes differ from the final PR diff. Restore removed
    // paths from verified base bytes and omit already-identical files.
    pub(super) fn transition(&self, old: &Retained, new: &Changes) -> Result<Changes, Failure> {
        let mut delta = new.clone();
        let mut size = 0usize;
        self.verify_files_with(&old.report, None, |path, bytes| {
            if let Some(content) = old.changes.get(path) {
                match new.get(path) {
                    Some(next) if next == content => {
                        delta.remove(path);
                    }
                    None if size <= 32 * 1024 * 1024 => {
                        size += bytes.len();
                        delta.insert(path.to_owned(), bytes.to_owned());
                    }
                    _ => {}
                }
            }
        })?;
        if delta.is_empty() || size > 32 * 1024 * 1024 || delta.len() > 512 {
            return Err(Failure::new(5, "empty or oversized group transition"));
        }
        Ok(delta)
    }

    pub(super) fn staged_group(
        &self,
        identity: &super::ActivePull<'_>,
        head: &str,
        expected: &str,
        new: &crate::azure::Delivery,
        delta: &Changes,
    ) -> Result<(), Failure> {
        self.verify_push(identity.source, head, identity.bot, Some(expected))?;
        let commit: Value = self.get(&format!("commits/{head}"), &[])?;
        if parent(&commit, head, &new.report.base_revision)? != expected
            || parse(&commit)?.1 != marker(&new.report)?
        {
            return Err(invalid());
        }
        self.verify_commit_changes(head, delta)?;
        self.verify_active_files(&new.report, head, &commit, &new.changes)?;
        Ok(())
    }
}
