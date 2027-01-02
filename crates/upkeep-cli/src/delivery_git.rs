//! Isolated Git plumbing and create-only ref transport for draft delivery.
use crate::Failure;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
fn sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) struct Git {
    dir: tempfile::TempDir,
    destination: String,
    token: Option<String>,
    username: String,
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
    pub(crate) fn new(
        destination: String,
        token: Option<String>,
        username: &str,
    ) -> Result<Self, Failure> {
        let dir = tempfile::tempdir()
            .map_err(|_| Failure::new(5, "cannot create isolated Git repository"))?;
        let git = Self {
            dir,
            destination,
            token,
            username: username.to_owned(),
        };
        git.run(&["init", "--quiet", "--template="], None)?;
        if git.token.is_some() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let askpass = git.dir.path().join("askpass");
                std::fs::write(&askpass, b"#!/bin/sh\ncase \"$1\" in *Username*) printf '%s\\n' \"$UPKEEP_GIT_USER\" ;; *) printf '%s\\n' \"$UPKEEP_GIT_SECRET\" ;; esac\n")
                    .and_then(|()| std::fs::set_permissions(&askpass, std::fs::Permissions::from_mode(0o700)))
                    .map_err(|_| Failure::new(5, "cannot prepare Git authentication"))?;
            }
            #[cfg(not(unix))]
            return Err(Failure::new(5, "Git publication requires a Unix runner"));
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
                .env("UPKEEP_GIT_SECRET", token)
                .env("UPKEEP_GIT_USER", &self.username);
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

    pub(crate) fn candidate(
        &self,
        branch: &str,
        base: &str,
        changes: &BTreeMap<PathBuf, String>,
        title: &str,
    ) -> Result<String, Failure> {
        let base_ref = format!("refs/heads/{branch}");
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
                "remote base advanced; regenerate the plan and patch",
            ));
        }
        self.run(&["read-tree", base], None)?;
        for (path, content) in changes {
            self.stage_change(base, path, content)?;
        }
        let tree = self.id(&["write-tree"], None)?;
        self.id(&["commit-tree", &tree, "-p", base, "-m", title], None)
    }
    pub(crate) fn ref_head(&self, branch: &str) -> Result<Option<String>, Failure> {
        let reference = format!("refs/heads/{branch}");
        let output = self.run(
            &["ls-remote", "--refs", "--", &self.destination, &reference],
            None,
        )?;
        let raw =
            std::str::from_utf8(&output).map_err(|_| Failure::new(5, "invalid remote ref"))?;
        if raw.is_empty() {
            return Ok(None);
        }
        let value = raw
            .strip_suffix('\n')
            .and_then(|line| line.split_once('\t'))
            .filter(|(head, name)| sha(head) && *name == reference)
            .ok_or_else(|| Failure::new(5, "invalid or ambiguous remote ref"))?;
        Ok(Some(value.0.to_owned()))
    }
    pub(crate) fn push_new(&self, source: &str, commit: &str) -> Result<(), Failure> {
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
            return Err(Failure::new(5, "Git source creation rejected or ambiguous"));
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn stalled_git_process_is_stopped_at_deadline() {
        let temp = tempfile::tempdir().unwrap();
        let destination = url::Url::from_file_path(temp.path()).unwrap().to_string();
        let git = Git::new(destination, None, "oauth2").ok().unwrap();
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
