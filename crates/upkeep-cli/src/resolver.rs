//! Run a locally pinned resolver image with an offline seed cache and private work directory.
use super::Failure;
use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use upkeep_core::Ecosystem;

fn docker() -> Command {
    let mut cmd = Command::new("docker");
    cmd.args(["--host", "unix:///var/run/docker.sock"]);
    cmd
}

struct Container(String);
impl Drop for Container {
    fn drop(&mut self) {
        let _ = docker()
            .args(["rm", "--force", &self.0])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

pub(super) fn resolve(
    work: &Path,
    cache: &Path,
    image: &str,
    ecosystem: Ecosystem,
    targets: &[(String, String)],
) -> Result<(), Failure> {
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
            "resolver image must be a locally installed immutable sha256 image ID",
        ));
    }
    let mount = |path: &Path, destination: &str, readonly: bool| -> Result<String, Failure> {
        let path = path
            .canonicalize()
            .map_err(|_| fail("resolver mount missing"))?;
        let path = path
            .to_str()
            .filter(|s| !s.contains([',', '\n', '\r', '"']))
            .ok_or_else(|| fail("unsupported mount path"))?;
        Ok(format!(
            "type=bind,src={path},dst={destination}{}",
            if readonly { ",readonly" } else { "" }
        ))
    };
    let mut create = docker();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let owner = work
            .metadata()
            .map_err(|_| fail("cannot identify isolated directory owner"))?;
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
        &mount(work, "/work", false)?,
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
            create.arg("mkdir -p /tmp/cache && cp -R /seed/. /tmp/cache/ && exec uv lock --offline --no-build --no-config --no-python-downloads --cache-dir /tmp/cache \"$@\"")
                .arg("upkeep-uv");
            for (name, target) in targets {
                create
                    .arg("--upgrade-package")
                    .arg(format!("{name}=={target}"));
            }
        }
    }
    let output = create
        .stderr(Stdio::null())
        .output()
        .map_err(|_| fail("cannot launch local Docker resolver"))?;
    let id = std::str::from_utf8(&output.stdout).unwrap_or("").trim();
    if !output.status.success() || id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(fail(
            "cannot create isolated resolver; verify the local image and seed cache",
        ));
    }
    let container = Container(id.to_owned());
    let started = docker()
        .args(["start", &container.0])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| fail("cannot start resolver"))?;
    if !started.success() {
        return Err(fail("cannot start resolver"));
    }
    let mut wait = docker()
        .args(["wait", &container.0])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| fail("cannot observe resolver"))?;
    let deadline = Instant::now() + Duration::from_secs(90);
    while wait
        .try_wait()
        .map_err(|_| fail("cannot observe resolver"))?
        .is_none()
    {
        if Instant::now() >= deadline {
            let _ = wait.kill();
            let _ = wait.wait();
            return Err(fail("resolver exceeded 90 second deadline"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let output = wait
        .wait_with_output()
        .map_err(|_| fail("cannot read resolver status"))?;
    if !output.status.success() || output.stdout != b"0\n" {
        return Err(fail(
            "isolated resolution failed; check the pinned tool and offline cache",
        ));
    }
    Ok(())
}
