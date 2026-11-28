//! Run a locally pinned resolver image with an offline seed cache and private work directory.
use super::Failure;
use std::{
    path::Path,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};
use upkeep_core::Ecosystem;

fn docker() -> Command {
    let mut cmd = Command::new("docker");
    cmd.args(["--host", "unix:///var/run/docker.sock"]);
    cmd
}

// Docker subcommands return only a container ID or exit status. Discard daemon logs.
fn bounded(command: &mut Command, deadline: Instant) -> Result<Output, Failure> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Failure::new(5, "cannot launch local Docker resolver"))?;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                return child
                    .wait_with_output()
                    .map_err(|_| Failure::new(5, "cannot read resolver status"));
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::new(
                    5,
                    if result.is_err() {
                        "cannot observe resolver"
                    } else {
                        "resolver deadline exceeded"
                    },
                ));
            }
        }
    }
}

struct Container(String);
impl Drop for Container {
    fn drop(&mut self) {
        let _ = bounded(
            docker().args(["rm", "--force", &self.0]),
            Instant::now() + Duration::from_secs(10),
        );
    }
}

fn mount(path: &Path, destination: &str, readonly: bool) -> Result<String, Failure> {
    let path = path
        .canonicalize()
        .map_err(|_| Failure::new(5, "resolver mount missing"))?;
    let path = path
        .to_str()
        .filter(|s| !s.contains([',', '\n', '\r', '"']))
        .ok_or_else(|| Failure::new(5, "unsupported mount path"))?;
    Ok(format!(
        "type=bind,src={path},dst={destination}{}",
        if readonly { ",readonly" } else { "" }
    ))
}

fn isolated(work: &Path, image: &str, readonly: bool) -> Result<Command, Failure> {
    let fail = |msg| Failure::new(5, msg);
    if !cfg!(target_os = "linux") {
        return Err(fail(
            "isolated resolution currently requires a local Linux Docker daemon",
        ));
    }
    if !image
        .strip_prefix("sha256:")
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(fail(
            "tool image must be a locally installed immutable sha256 image ID",
        ));
    }
    let mut create = docker();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let owner = work
            .metadata()
            .map_err(|_| fail("cannot identify isolated directory owner"))?;
        if owner.uid() == 0 {
            return Err(fail("run preparation as an unprivileged host user"));
        }
        create.args([
            "create",
            "--user",
            &format!("{}:{}", owner.uid(), owner.gid()),
        ]);
    }
    #[cfg(not(unix))]
    create.arg("create");
    create.args([
        "--log-driver=none",
        "--pull=never",
        "--network=none",
        "--read-only",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--cpus=1",
        "--memory=512m",
        "--memory-swap=512m",
        "--pids-limit=64",
        "--ulimit",
        "fsize=33554432:33554432",
        "--tmpfs",
        "/tmp:rw,nosuid,nodev,size=256m",
        "--workdir",
        "/work",
        "--env",
        "HOME=/tmp",
        "--mount",
        &mount(work, "/work", readonly)?,
    ]);
    Ok(create)
}

pub(super) fn resolve(
    work: &Path,
    cache: &Path,
    image: &str,
    ecosystem: Ecosystem,
    npm_config: Option<&Path>,
) -> Result<(), Failure> {
    let mut create = isolated(work, image, false)?;
    if let Some(config) = npm_config {
        create.args([
            "--mount",
            &mount(config, "/etc/upkeep-npmrc", true)?,
            "--env",
            "NPM_CONFIG_USERCONFIG=/etc/upkeep-npmrc",
        ]);
    }
    create.args([
        "--mount",
        &mount(cache, "/seed", true)?,
        "--entrypoint",
        "/bin/sh",
        image,
        "-ec",
    ]);
    match ecosystem {
        Ecosystem::Npm => {
            create.arg("mkdir -p /tmp/cache && cp -R /seed/. /tmp/cache/ && exec npm install --offline --ignore-scripts --no-audit --no-fund --package-lock-only --cache /tmp/cache --no-update-notifier");
        }
        Ecosystem::Python => {
            create.arg("mkdir -p /tmp/cache && cp -R /seed/. /tmp/cache/ && exec uv lock --offline --no-build --no-config --no-python-downloads --cache-dir /tmp/cache");
        }
    }
    execute(
        create,
        "isolated resolution failed; check the pinned tool and offline cache",
    )
}

pub(super) fn scan(work: &Path, image: &str, report: &Path) -> Result<(), Failure> {
    let mut create = isolated(work, image, true)?;
    create.args([
        "--mount",
        &mount(report, "/report.json", false)?,
        "--entrypoint",
        "/usr/local/bin/trivy",
        image,
        "fs",
        "--cache-dir",
        "/cache",
        "--skip-db-update",
        "--offline-scan",
        "--disable-telemetry",
        "--skip-version-check",
        "--config=",
        "--ignorefile=",
        "--scanners",
        "vuln",
        "--list-all-pkgs",
        "--format",
        "json",
        "--output",
        "/report.json",
        ".",
    ]);
    execute(
        create,
        "isolated Trivy scan failed; check the pinned scanner and embedded database",
    )
}

fn execute(mut create: Command, failure: &'static str) -> Result<(), Failure> {
    let fail = |msg| Failure::new(5, msg);
    let deadline = Instant::now() + Duration::from_secs(90);
    let output = bounded(&mut create, deadline)?;
    let id = std::str::from_utf8(&output.stdout).unwrap_or("").trim();
    if !output.status.success() || id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(fail(
            "cannot create isolated container; verify the local image and mounts",
        ));
    }
    let container = Container(id.to_owned());
    let started = bounded(docker().args(["start", &container.0]), deadline)?;
    if !started.status.success() {
        return Err(fail("cannot start resolver"));
    }
    let output = bounded(docker().args(["wait", &container.0]), deadline)?;
    if !output.status.success() || output.stdout != b"0\n" {
        return Err(fail(failure));
    }
    Ok(())
}
