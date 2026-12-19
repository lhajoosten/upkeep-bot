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

pub(super) fn valid_image_id(image: &str) -> bool {
    image
        .strip_prefix("sha256:")
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

struct ResourceLimits {
    memory: &'static str,
    file_size: &'static str,
    tmpfs: &'static str,
}

const DEFAULT_LIMITS: ResourceLimits = ResourceLimits {
    memory: "512m",
    file_size: "fsize=33554432:33554432",
    tmpfs: "/tmp:rw,nosuid,nodev,size=256m",
};

// Native workspace resolvers materialize registry metadata and artifacts that
// can exceed the ordinary resolver bounds even for modest projects.
const WORKSPACE_LIMITS: ResourceLimits = ResourceLimits {
    memory: "2g",
    file_size: "fsize=134217728:134217728",
    tmpfs: "/tmp:rw,nosuid,nodev,size=1g",
};

fn isolated(
    work: &Path,
    image: &str,
    readonly: bool,
    limits: ResourceLimits,
) -> Result<Command, Failure> {
    let fail = |msg| Failure::new(5, msg);
    if !cfg!(target_os = "linux") {
        return Err(fail(
            "isolated resolution currently requires a local Linux Docker daemon",
        ));
    }
    if !valid_image_id(image) {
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
        "--memory",
        limits.memory,
        "--memory-swap",
        limits.memory,
        "--pids-limit=64",
        "--ulimit",
        limits.file_size,
        "--tmpfs",
        limits.tmpfs,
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
    (cache, image): (&Path, &str),
    ecosystem: Ecosystem,
    npm_config: Option<&Path>,
    python_index: Option<&str>,
) -> Result<(), Failure> {
    let mut create = isolated(work, image, false, DEFAULT_LIMITS)?;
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
        Ecosystem::Cargo => return Err(Failure::new(5, "use dedicated Cargo preparation")),
        Ecosystem::Npm => {
            create.arg("mkdir -p /tmp/cache && cp -R /seed/. /tmp/cache/ && exec npm install --offline --ignore-scripts --no-audit --no-fund --package-lock-only --cache /tmp/cache --no-update-notifier");
        }
        Ecosystem::Python if python_index.is_some() => {
            // The approved index is a positional argument, never shell syntax. Clear
            // image defaults so secondary indexes cannot influence offline lookups.
            create.arg(r#"mkdir -p /tmp/cache && cp -R /seed/. /tmp/cache/ && exec env -i HOME=/tmp PATH="$PATH" uv lock --offline --no-build --no-config --no-python-downloads --cache-dir /tmp/cache --default-index "$1""#)
                .arg("upkeep-uv").args(python_index);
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
    let mut create = isolated(work, image, true, DEFAULT_LIMITS)?;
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
        "--include-dev-deps",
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

/// Run the same isolated scanner used during preparation over bounded inventory inputs.
#[derive(clap::Args)]
pub(super) struct ScanArgs {
    /// Repository root.
    #[arg(long, default_value = ".")]
    path: std::path::PathBuf,
    /// Locally installed immutable scanner image ID.
    #[arg(long)]
    scanner_image: String,
    /// New report file outside the checkout.
    #[arg(long)]
    output: std::path::PathBuf,
}

pub(super) fn scan_inventory(
    args: ScanArgs,
    config: Option<std::path::PathBuf>,
) -> Result<(), Failure> {
    use cap_std::{ambient_authority, fs::Dir};

    let fail = |message| Failure::new(5, message);
    let checkout = args
        .path
        .canonicalize()
        .map_err(|_| fail("cannot access checkout"))?;
    let (parent, output) = scanner_output(&args, &checkout)?;
    let (_, inventory) = super::local_inventory(&checkout, config.as_deref())?;
    let root = Dir::open_ambient_dir(&checkout, ambient_authority())
        .map_err(|_| fail("cannot open checkout"))?;
    let staged = tempfile::tempdir().map_err(|_| fail("cannot stage scanner inputs"))?;
    stage_scanner_inputs(&root, &inventory, staged.path())?;
    let report = tempfile::NamedTempFile::new_in(&parent)
        .map_err(|_| fail("cannot stage scanner report"))?;
    scan(staged.path(), &args.scanner_image, report.path())?;
    // Validate the same bounded schema as monitoring, retaining incomplete coverage evidence.
    super::advisories::assess(report.path(), &inventory)?;
    super::prepare::verify_inputs(&root, &inventory.input_sha256)?;
    report
        .persist_noclobber(output)
        .map_err(|_| fail("cannot publish scanner report"))?;
    Ok(())
}

fn scanner_output(
    args: &ScanArgs,
    checkout: &Path,
) -> Result<(std::path::PathBuf, std::path::PathBuf), Failure> {
    let fail = |message| Failure::new(5, message);
    let parent = args
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .map_err(|_| fail("report parent must exist"))?;
    if parent.starts_with(checkout) || args.output.exists() {
        return Err(fail("choose a new report outside the checkout"));
    }
    let output = parent.join(
        args.output
            .file_name()
            .ok_or_else(|| fail("expected report filename"))?,
    );
    Ok((parent, output))
}

fn stage_scanner_inputs(
    root: &cap_std::fs::Dir,
    inventory: &upkeep_core::Inventory,
    staged: &Path,
) -> Result<(), Failure> {
    use std::{fs, path::Component};
    let fail = |message| Failure::new(5, message);
    let mut total = 0usize;
    for (path, hash) in &inventory.input_sha256 {
        if !path.components().all(|c| matches!(c, Component::Normal(_))) {
            return Err(fail("invalid scanner input path"));
        }
        let data = super::prepare::read(root, path)?;
        total += data.len();
        if total > 64 * 1024 * 1024 {
            return Err(fail("scanner inputs exceed 64 MiB"));
        }
        if super::digest(&data) != *hash {
            return Err(fail("scanner input changed"));
        }
        let destination = staged.join(path);
        fs::create_dir_all(
            destination
                .parent()
                .ok_or_else(|| fail("invalid scanner input path"))?,
        )
        .map_err(|_| fail("cannot stage scanner input"))?;
        fs::write(destination, data).map_err(|_| fail("cannot stage scanner input"))?;
    }
    Ok(())
}

/// Only the regenerated lock may leave the disposable filesystem.
pub(super) fn pnpm(
    work: &Path,
    (cache, image): (&Path, &str),
    lock: &Path,
    version: &str,
    range_update: Option<(&str, &[String])>,
) -> Result<(), Failure> {
    let mut create = isolated(work, image, true, WORKSPACE_LIMITS)?;
    if crate::pnpm::supports_skill_control(version) {
        create.args(["--env", "PNPM_CONFIG_SKILLS_DIRS=[]"]);
    }
    create.args([
        "--mount",
        &mount(cache, "/seed", true)?,
        "--mount",
        &mount(lock, "/result.lock", false)?,
        "--entrypoint",
        "/bin/sh",
        image,
        "-ec",
        include_str!("pnpm/resolve.sh"),
        "resolve",
        version,
    ]);
    if let Some((directory, selectors)) = range_update {
        create.arg(directory).args(selectors);
    }
    execute(
        create,
        "isolated pnpm resolution failed; check the pinned image and offline seed",
    )
}

/// Run Cargo resolution without executing build scripts or consumer source code.
pub(super) fn cargo(
    work: &Path,
    cache: &Path,
    image: &str,
    lock: &Path,
    selection: [&str; 5],
) -> Result<(), Failure> {
    let mut create = isolated(work, image, true, WORKSPACE_LIMITS)?;
    create.args([
        "--mount",
        &mount(cache, "/seed", true)?,
        "--mount",
        &mount(lock, "/result.lock", false)?,
        "--entrypoint",
        "/bin/sh",
        image,
        "-ec",
        include_str!("cargo_resolve.sh"),
        "resolve",
    ]);
    create.args(selection);
    execute(
        create,
        "isolated Cargo resolution failed; check the pinned image and offline seed",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use cap_std::{ambient_authority, fs::Dir};
    use std::fs;

    #[test]
    fn scanner_stages_only_unchanged_inventory_inputs() -> std::io::Result<()> {
        let checkout = tempfile::tempdir()?;
        let staged = tempfile::tempdir()?;
        let root = Dir::open_ambient_dir(checkout.path(), ambient_authority())?;
        let manifest = Path::new("pkg/package.json");
        root.create_dir("pkg")?;
        root.write(manifest, b"{}")?;
        root.write("unrelated", b"unrelated")?;
        let mut inventory = upkeep_core::Inventory::default();
        inventory
            .input_sha256
            .insert(manifest.into(), crate::digest("old"));
        assert!(
            matches!(stage_scanner_inputs(&root,&inventory,staged.path()),Err(error) if error.message=="scanner input changed")
        );
        assert!(!staged.path().join(manifest).exists());
        inventory
            .input_sha256
            .insert(manifest.into(), crate::digest("{}"));
        assert!(stage_scanner_inputs(&root, &inventory, staged.path()).is_ok());
        assert_eq!(fs::read(staged.path().join(manifest))?, b"{}");
        assert!(!staged.path().join("unrelated").exists());
        Ok(())
    }
}
