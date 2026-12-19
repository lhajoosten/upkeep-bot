//! GitLab create-only transport and draft merge request publication.
use super::{Failure, Remote, Target, sha};
use crate::branch_handoff::{self, Handoff};
use crate::review::{Candidate, Review};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

struct Git {
    dir: tempfile::TempDir,
    destination: String,
    token: Option<String>,
}
fn kill_process_group(child: &std::process::Child) {
    #[cfg(not(unix))]
    let _ = child;
    #[cfg(unix)]
    {
        let _ = Command::new("/bin/kill")
            .env_clear()
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn wait_for_git(
    child: &mut std::process::Child,
    deadline: Instant,
) -> Result<std::process::ExitStatus, Failure> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                kill_process_group(child);
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::new(5, "isolated Git deadline exceeded"));
            }
        }
    }
}

impl Git {
    fn new(target: &Target, replay: Option<&Path>, token: Option<String>) -> Result<Self, Failure> {
        let dir = tempfile::tempdir()
            .map_err(|_| Failure::new(5, "cannot create isolated Git repository"))?;
        let destination = match replay {
            Some(p) => p
                .canonicalize()
                .ok()
                .and_then(|p| url::Url::from_file_path(p).ok())
                .map(|url| url.to_string())
                .ok_or_else(|| Failure::new(5, "invalid replay repository"))?,
            None => format!("https://gitlab.com/{}.git", target.project_path),
        };
        let git = Self {
            dir,
            destination,
            token,
        };
        git.run(&["init", "--quiet", "--template="], None)?;
        if git.token.is_some() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let askpass = git.dir.path().join("askpass");
                std::fs::write(&askpass, b"#!/bin/sh\ncase \"$1\" in *Username*) printf '%s\\n' oauth2 ;; *) printf '%s\\n' \"$UPKEEP_GIT_SECRET\" ;; esac\n")
                    .and_then(|()| std::fs::set_permissions(&askpass, std::fs::Permissions::from_mode(0o700)))
                    .map_err(|_| Failure::new(5, "cannot prepare Git authentication"))?;
            }
            #[cfg(not(unix))]
            return Err(Failure::new(5, "GitLab publication requires a Unix runner"));
        }
        Ok(git)
    }
    fn output(&self, args: &[&str], input: Option<&[u8]>) -> Result<std::process::Output, Failure> {
        self.output_with_timeout(args, input, Duration::from_secs(30))
    }
    fn command(&self, args: &[&str], has_input: bool) -> Command {
        let mut command = Command::new("git");
        command
            .current_dir(self.dir.path())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("LC_ALL", "C")
            .env("GIT_AUTHOR_NAME", "Upkeep Bot")
            .env("GIT_AUTHOR_EMAIL", "upkeep@localhost")
            .env("GIT_COMMITTER_NAME", "Upkeep Bot")
            .env("GIT_COMMITTER_EMAIL", "upkeep@localhost")
            .env("GIT_AUTHOR_DATE", "@1700000000 +0000")
            .env("GIT_COMMITTER_DATE", "@1700000000 +0000")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "credential.helper=",
                "-c",
                "http.followRedirects=false",
                "-c",
                "http.proxy=",
                "-c",
                "http.lowSpeedLimit=1",
                "-c",
                "http.lowSpeedTime=15",
                "-c",
                "protocol.allow=never",
                "-c",
                if self.token.is_some() {
                    "protocol.https.allow=always"
                } else {
                    "protocol.file.allow=always"
                },
            ])
            .args(args)
            .stdin(if has_input {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(token) = &self.token {
            command
                .env("GIT_ASKPASS", self.dir.path().join("askpass"))
                .env("UPKEEP_GIT_SECRET", token);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        command
    }

    fn output_with_timeout(
        &self,
        args: &[&str],
        input: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<std::process::Output, Failure> {
        let mut command = self.command(args, input.is_some());
        let mut child = command
            .spawn()
            .map_err(|_| Failure::new(5, "cannot run isolated Git"))?;
        let deadline = Instant::now() + timeout;
        if let Some(input) = input {
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| Failure::new(5, "cannot stage Git input"))?;
            let bytes = input.to_vec();
            std::thread::spawn(move || {
                let _ = stdin.write_all(&bytes);
            });
        }
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Failure::new(5, "cannot read Git output"))?;
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = stdout.take(1024 * 1024 + 1).read_to_end(&mut bytes);
            let _ = sender.send((result, bytes));
        });
        let status = wait_for_git(&mut child, deadline)?;
        let (read, stdout) =
            match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(output) => output,
                Err(_) => {
                    kill_process_group(&child);
                    return Err(Failure::new(5, "isolated Git output deadline exceeded"));
                }
            };
        if read.is_err() || stdout.len() > 1024 * 1024 {
            return Err(Failure::new(5, "invalid isolated Git output"));
        }
        Ok(std::process::Output {
            status,
            stdout,
            stderr: Vec::new(),
        })
    }

    fn run(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, Failure> {
        let out = self.output(args, input)?;
        if !out.status.success() {
            return Err(Failure::new(5, "isolated Git operation failed"));
        }
        Ok(out.stdout)
    }
    fn id(&self, args: &[&str], input: Option<&[u8]>) -> Result<String, Failure> {
        let bytes = self.run(args, input)?;
        let id = std::str::from_utf8(&bytes)
            .map_err(|_| Failure::new(5, "invalid Git object"))?
            .trim();
        if !sha(id) {
            return Err(Failure::new(5, "invalid Git object"));
        }
        Ok(id.to_owned())
    }
    fn stage_change(&self, base: &str, path: &Path, content: &str) -> Result<(), Failure> {
        let path = path
            .to_str()
            .ok_or_else(|| Failure::new(5, "invalid Git path"))?;
        let entry = self.run(&["ls-tree", "-z", base, "--", path], None)?;
        let mode = if entry.starts_with(b"100644 blob ") {
            "100644"
        } else if entry.starts_with(b"100755 blob ") {
            "100755"
        } else {
            return Err(Failure::new(5, "invalid Git base file"));
        };
        let blob = self.id(&["hash-object", "-w", "--stdin"], Some(content.as_bytes()))?;
        let line = format!("{mode} {blob}\t{path}\0");
        self.run(
            &["update-index", "-z", "--index-info"],
            Some(line.as_bytes()),
        )?;
        Ok(())
    }

    fn candidate(
        &self,
        target: &Target,
        base: &str,
        changes: &BTreeMap<PathBuf, String>,
        title: &str,
    ) -> Result<String, Failure> {
        let base_ref = format!("refs/heads/{}", target.branch);
        self.run(
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--depth=1",
                "--no-recurse-submodules",
                "--",
                &self.destination,
                &base_ref,
            ],
            None,
        )?;
        if !self
            .id(&["rev-parse", "FETCH_HEAD^{commit}"], None)?
            .eq_ignore_ascii_case(base)
        {
            return Err(Failure::new(
                5,
                "GitLab base advanced; regenerate the plan and patch",
            ));
        }
        self.run(&["read-tree", base], None)?;
        for (path, content) in changes {
            self.stage_change(base, path, content)?;
        }
        let tree = self.id(&["write-tree"], None)?;
        self.id(&["commit-tree", &tree, "-p", base, "-m", title], None)
    }
    fn push_new(&self, source: &str, commit: &str) -> Result<(), Failure> {
        let reference = format!("refs/heads/{source}");
        let lease = format!("--force-with-lease={reference}:");
        let spec = format!("{commit}:{reference}");
        let out = self.output(
            &[
                "push",
                "--porcelain",
                "--no-verify",
                &lease,
                "--",
                &self.destination,
                &spec,
            ],
            None,
        )?;
        let expected = format!("*\t{spec}\t[new branch]");
        if !out.status.success()
            || !String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|line| line == expected)
        {
            return Err(Failure::new(
                5,
                "GitLab source creation rejected or ambiguous",
            ));
        }
        Ok(())
    }
}

impl Remote {
    fn post_merge_request(&self, body: &Value) -> Result<(), Failure> {
        let mut request = self
            .agent
            .post(format!("{}/merge_requests", self.project))
            .header("User-Agent", "upkeep-bot")
            .header("Content-Type", "application/json");
        if let Some(token) = &self.token {
            request = request.header("PRIVATE-TOKEN", token);
        }
        let response = request
            .send(body.to_string().as_bytes())
            .map_err(|_| Failure::new(5, "GitLab merge request creation outcome is ambiguous"))?;
        if !(200..300).contains(&response.status().as_u16()) {
            return Err(Failure::new(
                5,
                "GitLab merge request creation rejected or ambiguous",
            ));
        }
        Ok(())
    }
    fn user(&self) -> Result<u64, Failure> {
        let origin = self
            .project
            .split("/api/v4/projects/")
            .next()
            .ok_or_else(|| Failure::new(5, "invalid GitLab origin"))?;
        let mut request = self
            .agent
            .get(format!("{origin}/api/v4/user"))
            .header("User-Agent", "upkeep-bot");
        if let Some(token) = &self.token {
            request = request.header("PRIVATE-TOKEN", token);
        }
        let mut response = request
            .call()
            .map_err(|_| Failure::new(5, "cannot verify GitLab bot"))?;
        if response.status().as_u16() != 200 {
            return Err(Failure::new(5, "cannot verify GitLab bot"));
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(65536)
            .read_to_vec()
            .map_err(|_| Failure::new(5, "cannot verify GitLab bot"))?;
        let user: Value = serde_json::from_slice(&bytes)
            .map_err(|_| Failure::new(5, "cannot verify GitLab bot"))?;
        user["id"]
            .as_u64()
            .ok_or_else(|| Failure::new(5, "cannot verify GitLab bot"))
    }
}

pub(super) struct Publication<'a> {
    pub base: &'a str,
    pub changes: &'a BTreeMap<PathBuf, String>,
    pub title: &'a str,
    pub body: &'a str,
}

pub(super) fn create(
    options: &branch_handoff::Args,
    target: &Target,
    (port, replay): (Option<u16>, Option<&Path>),
    candidate: &Candidate,
    publication: Publication<'_>,
) -> Result<Value, Failure> {
    let Publication {
        base,
        changes,
        title,
        body,
    } = publication;
    let source = candidate.source.as_str();
    authorize_runner(target)?;
    let remote = verified_remote(target, port)?;
    let git = Git::new(target, replay, remote.token.clone())?;
    let commit = git.candidate(target, base, changes, title)?;
    let draft = Draft {
        candidate,
        target,
        base,
        source,
        title,
        body,
        commit: &commit,
    };
    if let Some(result) = draft.prior_decision(&remote)? {
        return Ok(result);
    }
    draft.deliver(&remote, &git, options, port)
}

impl Draft<'_> {
    fn deliver(
        &self,
        remote: &Remote,
        git: &Git,
        options: &branch_handoff::Args,
        port: Option<u16>,
    ) -> Result<Value, Failure> {
        let Self {
            source,
            target,
            candidate,
            title,
            body,
            base,
            ..
        } = *self;
        let handoff = options.prepare(
            candidate.prior.as_ref(),
            (
                "gitlab-v1",
                port.is_some(),
                target,
                source,
                base,
                title,
                body,
            ),
        )?;
        if let Some(id) = self.reconcile(remote, handoff.head())? {
            return self.published("existing", id);
        }
        if handoff.head().is_some() {
            self.check_branch(remote)?;
            handoff.claim()?;
            return self.submit(remote);
        }
        self.publish(remote, git, &handoff)
    }

    fn published(&self, outcome: &str, id: u64) -> Result<Value, Failure> {
        self.candidate.published(
            ("merge_request", outcome),
            id,
            self.commit,
            (self.title, self.body),
        )
    }

    fn prior_decision(&self, remote: &Remote) -> Result<Option<Value>, Failure> {
        let Some(old) = &self.candidate.prior else {
            return Ok(None);
        };
        self.check_base(remote)?;
        let detail: Value = remote.required(&format!("/merge_requests/{}", old.id), &[])?;
        old.check_text(&detail["title"], &detail["description"])?;
        let active = self.check_prior(&detail, old)?;
        if active
            && old.source == self.source
            && self.reconcile(remote, Some(&old.head))? != Some(old.id)
        {
            return Err(Failure::new(
                5,
                "prior GitLab merge request history changed",
            ));
        }
        let head = remote.branch(&old.source)?.map(|b| b.commit.id);
        self.candidate.decision(
            old,
            (active, head.as_deref()),
            "merge_request",
            (self.title, self.body),
        )
    }

    fn check_prior(&self, m: &Value, old: &Review) -> Result<bool, Failure> {
        if m["iid"] != old.id
            || m["author"]["id"] != self.target.bot_id
            || m["source_project_id"] != self.target.project_id
            || m["target_project_id"] != self.target.project_id
            || m["source_branch"] != old.source
            || m["sha"] != old.head
            || m["target_branch"] != self.target.branch
        {
            return Err(Failure::new(
                5,
                "prior GitLab merge request identity changed",
            ));
        }

        match m["state"].as_str() {
            Some("opened") if m["draft"] == true => Ok(true),
            Some("closed" | "merged") => Ok(false),
            _ => Err(Failure::new(
                5,
                "prior GitLab merge request state requires review",
            )),
        }
    }
}

fn authorize_runner(target: &Target) -> Result<(), Failure> {
    let authorized = |key: &str, value: &str| std::env::var(key).is_ok_and(|v| v == value);
    if !authorized("UPKEEP_GITLAB_PROJECT_ID", &target.project_id.to_string())
        || !authorized(
            "UPKEEP_GITLAB_TARGET_REF",
            &format!("refs/heads/{}", target.branch),
        )
        || !authorized("UPKEEP_GITLAB_BOT_ID", &target.bot_id.to_string())
        || !authorized(
            "UPKEEP_GITLAB_TOKEN_PROJECT_ID",
            &target.project_id.to_string(),
        )
        || !authorized("UPKEEP_GITLAB_TOKEN_KIND", "project")
    {
        return Err(Failure::new(
            5,
            "runner must authorize GitLab project, base ref, bot and project-scoped token",
        ));
    }
    Ok(())
}

fn verified_remote(target: &Target, port: Option<u16>) -> Result<Remote, Failure> {
    let remote = Remote::new(target, port)?;
    let project: Value = remote.required("", &[])?;
    if project["id"].as_u64() != Some(target.project_id)
        || project["path_with_namespace"] != target.project_path
        || remote.user()? != target.bot_id
    {
        return Err(Failure::new(
            5,
            "GitLab project or bot identity differs from target",
        ));
    }
    Ok(remote)
}

struct Draft<'a> {
    candidate: &'a Candidate,
    target: &'a Target,
    base: &'a str,
    source: &'a str,
    title: &'a str,
    body: &'a str,
    commit: &'a str,
}

impl Draft<'_> {
    fn check_base(&self, remote: &Remote) -> Result<(), Failure> {
        if !remote
            .branch(&self.target.branch)?
            .is_some_and(|b| b.commit.id.eq_ignore_ascii_case(self.base))
        {
            return Err(Failure::new(
                5,
                "GitLab base advanced; regenerate the plan and patch",
            ));
        }
        Ok(())
    }

    fn matches(&self, m: &Value) -> bool {
        let Self {
            target,
            source,
            title,
            body,
            commit,
            ..
        } = *self;
        m["iid"].as_u64().is_some_and(|id| id > 0)
            && m["state"] == "opened"
            && m["draft"] == true
            && m["title"] == title
            && m["description"] == body
            && m["author"]["id"].as_u64() == Some(target.bot_id)
            && m["source_project_id"].as_u64() == Some(target.project_id)
            && m["target_project_id"].as_u64() == Some(target.project_id)
            && m["source_branch"] == source
            && m["target_branch"] == target.branch
            && m["sha"] == commit
    }

    fn vacant_or_staged(
        &self,
        expected: Option<&str>,
        observed: Option<&str>,
    ) -> Result<bool, Failure> {
        if let Some(head) = expected
            && (head != self.commit || observed != Some(head))
        {
            return Err(Failure::new(5, "GitLab source differs from staged head"));
        }
        Ok(observed.is_none() || expected.is_some())
    }

    fn reconcile(&self, remote: &Remote, resume: Option<&str>) -> Result<Option<u64>, Failure> {
        let Self { source, commit, .. } = *self;
        self.check_base(remote)?;
        let head = remote.branch(source)?;
        let requests: Vec<Value> = remote.required(
            "/merge_requests",
            &[
                ("state", "all"),
                ("source_branch", source),
                ("per_page", "100"),
            ],
        )?;
        let ready = self.vacant_or_staged(resume, head.as_ref().map(|b| b.commit.id.as_str()))?;
        if requests.is_empty() {
            return if ready {
                Ok(None)
            } else {
                Err(Failure::new(
                    5,
                    "occupied GitLab source has no trusted merge request",
                ))
            };
        }
        if requests.len() != 1 {
            return Err(Failure::new(5, "conflicting GitLab merge requests"));
        }
        let mr = &requests[0];
        if !self.matches(mr)
            || !head
                .as_ref()
                .is_some_and(|b| b.commit.id.eq_ignore_ascii_case(commit))
        {
            return Err(Failure::new(
                5,
                "conflicting or foreign GitLab merge request",
            ));
        }
        let id = mr["iid"]
            .as_u64()
            .ok_or_else(|| Failure::new(5, "invalid GitLab merge request"))?;
        self.verify_readback(remote, id)?;
        Ok(Some(id))
    }

    fn verify_readback(&self, remote: &Remote, id: u64) -> Result<(), Failure> {
        let current: Value = remote.required(&format!("/merge_requests/{id}"), &[])?;
        if current["iid"].as_u64() != Some(id) || !self.matches(&current) {
            return Err(Failure::new(5, "GitLab merge request moved"));
        }
        self.check_base(remote)?;
        if !remote
            .branch(self.source)?
            .is_some_and(|b| b.commit.id.eq_ignore_ascii_case(self.commit))
        {
            return Err(Failure::new(5, "GitLab source moved"));
        }
        Ok(())
    }

    fn publish(&self, remote: &Remote, git: &Git, handoff: &Handoff) -> Result<Value, Failure> {
        let Self { source, commit, .. } = *self;
        self.check_base(remote)?;
        if git.push_new(source, commit).is_err() {
            return match self.reconcile(remote, None)? {
                Some(id) => self.published("reconciled", id),
                None => Err(Failure::new(
                    5,
                    "GitLab source creation outcome is ambiguous",
                )),
            };
        }
        self.check_branch(remote)?;
        if let Some(result) = handoff.record(commit)? {
            return Ok(result);
        }
        self.submit(remote)
    }

    fn check_branch(&self, remote: &Remote) -> Result<(), Failure> {
        if !remote
            .branch(self.source)?
            .is_some_and(|b| b.commit.id.eq_ignore_ascii_case(self.commit))
        {
            return Err(Failure::new(5, "GitLab source moved during creation"));
        }
        self.check_base(remote)
    }

    fn submit(&self, remote: &Remote) -> Result<Value, Failure> {
        let Self {
            target,
            source,
            title,
            body,
            ..
        } = *self;
        // A maintainer can reactivate an older review during staging.
        if let Some(result) = self.prior_decision(remote)? {
            return Ok(result);
        }
        let posted = remote.post_merge_request(&json!({"source_branch":source,"target_branch":target.branch,"title":title,"description":body}));
        match self.reconcile(remote, None)? {
            Some(id) => self.published(
                if posted.is_ok() {
                    "created"
                } else {
                    "reconciled"
                },
                id,
            ),
            None => Err(Failure::new(
                5,
                "GitLab merge request creation outcome is ambiguous",
            )),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn stalled_git_process_is_stopped_at_deadline() {
        let temp = tempfile::tempdir().unwrap();
        let target = Target {
            project_id: 1,
            project_path: "group/project".into(),
            bot_id: 1,
            branch: "main".into(),
            rollout: upkeep_config::Rollout::default(),
        };
        let git = Git::new(&target, Some(temp.path()), None).ok().unwrap();
        let start = Instant::now();
        let result = git.output_with_timeout(
            &["-c", "alias.stall=!sleep 10", "stall"],
            Some(&vec![b'x'; 1024 * 1024]),
            Duration::from_millis(250),
        );
        assert!(result.is_err());
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
