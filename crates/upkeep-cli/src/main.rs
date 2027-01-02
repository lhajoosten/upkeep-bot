//! CLI composition, diagnostics, output formatting, and process exit status.
mod advisories;
mod azure;
mod branch_handoff;
mod cargo_workspace;
mod delivery_files;
mod delivery_git;
mod feeds;
mod foundry;
mod github;
mod gitlab;
mod inspect;
mod monitor;
mod plan;
mod pnpm;
mod pr_context;
mod prepare;
mod release_evidence;
mod resolver;
mod review;
mod runtime;
mod source;
mod tls;
mod workflow_pins;
use clap::{ArgAction, Parser, Subcommand, ValueEnum};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use upkeep_config::{Config, DEFAULT_CONFIG, MAX_CONFIG_BYTES};
use upkeep_core::ScanReport;

#[derive(Parser)]
#[command(
    name = "upkeep",
    version,
    about = "Read-only local dependency discovery for Upkeep"
)]
struct Cli {
    /// Enable debug diagnostics on stderr; repeat for trace logging.
    #[arg(short, long, global = true, action = ArgAction::Count)]
    verbose: u8,
    /// Explicit configuration path (otherwise upkeep.yaml at the scan root/current directory).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Discover reusable workflow and Azure template pins or preview one verified edit.
    WorkflowPins(workflow_pins::Args),
    #[command(flatten)]
    Workspace(WorkspaceCommand),
    /// Read a Dockerfile on stdin and write one explicit pin change to stdout.
    DockerfileEdit {
        /// Exact existing image reference or package override.
        #[arg(long)]
        from: String,
        /// Approved replacement for the same image or package.
        #[arg(long)]
        to: String,
    },
    /// Match a Trivy filesystem vulnerability report to installed dependencies.
    Advisories(advisories::Args),
    /// Run an offline vulnerability scan using a locally installed immutable image.
    AdvisoryScan(resolver::ScanArgs),
    /// Preview the title and description of a verified dependency update PR.
    RenderPr(pr_context::Args),
    /// Request an optional review question from Microsoft Foundry using Entra.
    SuggestPr(foundry::Args),
    #[command(flatten)]
    Delivery(DeliveryCommand),
    #[command(flatten)]
    Local(LocalCommand),
}

#[derive(Subcommand)]
enum DeliveryCommand {
    /// Preview Azure Repos delivery for a verified patch using an explicit target.
    AzurePreview(azure::PreviewArgs),
    /// Publish a verified draft PR through Azure Repos with an explicit runner identity.
    AzurePublish(azure::Args),
    /// Reconcile one active bot draft against retained and replacement preparation evidence.
    AzureRefresh(azure::RefreshArgs),
    /// Deliver a fixed, budgeted set of prepared Azure candidates.
    AzureRun(azure::RunArgs),
    /// Prepare a bounded fixed Azure run from a trusted plan.
    AzurePrepareRun(prepare::RunArgs),
    #[command(flatten)]
    Git(GitDeliveryCommand),
}

#[derive(Subcommand)]
enum GitDeliveryCommand {
    /// Preview a verified dependency proposal for TanStack Source offline.
    SourcePreview(source::Args),
    /// Create or reuse a separately approved private Source draft. Changed heads cannot be refreshed.
    SourcePublish(source::Args),
    /// Preview and optionally inspect GitHub delivery for a verified patch.
    GithubPreview(github::Args),
    /// Create a verified GitHub draft pull request.
    GithubPublish(github::Args),
    /// Synchronize a receipt-bound GitHub proposal with its current protected base.
    GithubSync(github::SyncArgs),
    /// Preview and optionally inspect GitLab.com delivery for a verified patch.
    GitlabPreview(gitlab::Args),
    /// Publish a verified GitLab.com draft merge request.
    GitlabPublish(gitlab::Args),
}

#[derive(Subcommand)]
enum LocalCommand {
    /// Print AWS-LC and Fiat Crypto notices included with the TLS provider.
    TlsNotices,
    #[command(flatten)]
    Cargo(cargo_workspace::Command),
    /// Verify a trusted Dockerfile patch, runtime scans and risk policy offline.
    PrepareRuntime(runtime::Args),
    /// Collect public GitHub releases and changelog headings from approved sources.
    CollectReleases(release_evidence::Args),
    /// Resolve one proposed change or named update group and emit a verified Git patch.
    Prepare(prepare::Args),
    #[command(flatten)]
    Planning(PlanningCommand),
    /// Inventory declared and locked dependencies with resolution diagnostics in JSON.
    Inventory {
        /// Local repository root.
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Report registry releases and age eligibility as JSON.
    Inspect(inspect::Args),
    /// Create upkeep.yaml in the current directory.
    Init {
        /// Atomically replace an existing regular configuration file.
        #[arg(long)]
        force: bool,
    },
    /// Validate configuration; a missing file is an error.
    Check,
    /// Discover Python and TypeScript/JavaScript dependencies without modifying the repository.
    Scan {
        /// Local directory to scan. Symlinks inside it are not followed.
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Output representation; diagnostics never pollute JSON stdout.
        #[arg(long, value_enum, default_value = "human")]
        format: Format,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Human,
    Json,
}

struct Failure {
    code: u8,
    message: String,
}
impl Failure {
    fn new(code: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let level = match cli.verbose {
        _ if matches!(cli.command, Command::SuggestPr(_)) => tracing::Level::WARN,
        0 => tracing::Level::WARN,
        1 => tracing::Level::DEBUG,
        _ => tracing::Level::TRACE,
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_writer(io::stderr)
        .with_ansi(false)
        .without_time()
        .init();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "error: {}", error.message);
            ExitCode::from(error.code)
        }
    }
}

fn run(cli: Cli) -> Result<(), Failure> {
    match cli.command {
        Command::WorkflowPins(args) => workflow_pins::run(args),
        Command::Workspace(command) => run_workspace(command, cli.config.as_deref()),
        Command::DockerfileEdit { from, to } => dockerfile_edit(&from, &to),
        Command::Advisories(args) => advisories::run(args, cli.config),
        Command::AdvisoryScan(args) => resolver::scan_inventory(args, cli.config),
        Command::RenderPr(args) => pr_context::run(args),
        Command::SuggestPr(args) => foundry::run(args),
        Command::Delivery(command) => run_delivery(command, cli.config),
        Command::Local(command) => run_local(command, cli.config),
    }
}

fn dockerfile_edit(from: &str, to: &str) -> Result<(), Failure> {
    const LIMIT: u64 = 1024 * 1024;
    let mut source = String::new();
    let bytes = io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_to_string(&mut source)
        .map_err(|_| Failure::new(5, "expected a UTF-8 Dockerfile on stdin"))?;
    if bytes as u64 > LIMIT {
        return Err(Failure::new(5, "Dockerfile exceeds 1 MiB"));
    }
    let edited = upkeep_edit::update_dockerfile(&source, from, to)
        .map_err(|error| Failure::new(5, error.to_string()))?;
    io::stdout()
        .lock()
        .write_all(edited.as_bytes())
        .map_err(|_| Failure::new(5, "could not write edited Dockerfile"))
}

fn run_delivery(command: DeliveryCommand, config: Option<PathBuf>) -> Result<(), Failure> {
    match command {
        DeliveryCommand::AzurePreview(args) => azure::run(
            args.delivery,
            if let Some(id) = args.verify_active {
                azure::Operation::VerifyActive(id)
            } else if args.inspect {
                azure::Operation::Inspect
            } else {
                azure::Operation::OfflinePreview
            },
        ),
        DeliveryCommand::AzurePublish(args) => azure::run(args, azure::Operation::Publish),
        DeliveryCommand::AzureRefresh(args) => azure::refresh(args),
        DeliveryCommand::AzureRun(args) => azure::run_once(args),
        DeliveryCommand::AzurePrepareRun(args) => prepare::prepare_run(args, config),
        DeliveryCommand::Git(command) => run_git_delivery(command),
    }
}

fn run_git_delivery(command: GitDeliveryCommand) -> Result<(), Failure> {
    match command {
        GitDeliveryCommand::SourcePreview(args) => source::run(args, false),
        GitDeliveryCommand::SourcePublish(args) => source::run(args, true),
        GitDeliveryCommand::GithubPreview(args) => github::run(args, false),
        GitDeliveryCommand::GithubPublish(args) => github::run(args, true),
        GitDeliveryCommand::GithubSync(args) => github::synchronize(args),
        GitDeliveryCommand::GitlabPreview(args) => gitlab::run(args, false),
        GitDeliveryCommand::GitlabPublish(args) => gitlab::run(args, true),
    }
}

#[derive(Subcommand)]
enum PlanningCommand {
    /// Print validated group rules for one ecosystem without any registry routing or update policies.
    GroupPolicy {
        /// Consumer repository root.
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Package ecosystem whose group rules should be returned.
        #[arg(long, value_parser = ["python", "npm"])]
        ecosystem: String,
    },
    /// Select eligible candidates from a complete bound plan.
    PrepareSelect(prepare::SelectArgs),
    /// Produce a reviewable JSON update plan for a discovered repository.
    Plan(plan::Args),
    /// Monitor one repository and emit a report-only run summary.
    Monitor(monitor::Args),
}

fn run_planning(command: PlanningCommand, config: Option<PathBuf>) -> Result<(), Failure> {
    match command {
        PlanningCommand::GroupPolicy { path, ecosystem } => {
            let default = path.join("upkeep.yaml");
            let policy = read_config(config.as_deref().unwrap_or(&default), config.is_none())?;
            output_line(
                &serde_json::to_string(&policy.group_policy(&ecosystem))
                    .map_err(|_| Failure::new(1, "cannot encode update-group policy"))?,
            )
        }
        PlanningCommand::PrepareSelect(args) => prepare::select_candidates(args, config),
        PlanningCommand::Monitor(args) => monitor::run(args, config),
        PlanningCommand::Plan(args) => plan::run(args, config),
    }
}

fn run_local(command: LocalCommand, config: Option<PathBuf>) -> Result<(), Failure> {
    match command {
        LocalCommand::TlsNotices => output_line(concat!(
            "aws-lc-rs-1.20.0/LICENSE\n",
            include_str!("../licenses/aws-lc-rs-1.20.0/LICENSE"),
            "\naws-lc-sys-0.48.0/LICENSE\n",
            include_str!("../licenses/aws-lc-sys-0.48.0/LICENSE"),
            "\naws-lc-sys-0.48.0/aws-lc/third_party/fiat/LICENSE\n",
            include_str!("../licenses/aws-lc-sys-0.48.0/aws-lc/third_party/fiat/LICENSE"),
        )),
        LocalCommand::Cargo(command) => cargo_workspace::run(command),
        LocalCommand::PrepareRuntime(args) => runtime::run(args),
        LocalCommand::CollectReleases(args) => release_evidence::run(args),
        LocalCommand::Prepare(args) => prepare::run(args, config),
        LocalCommand::Planning(command) => run_planning(command, config),
        LocalCommand::Inventory { path } => inventory(&path, config.as_deref()),
        LocalCommand::Inspect(args) => inspect::run(args, config),
        LocalCommand::Init { force } => init(force, config.as_deref()),
        LocalCommand::Check => check_config(config),
        LocalCommand::Scan { path, format } => scan(&path, format, config.as_deref()),
    }
}

fn inventory(path: &Path, config: Option<&Path>) -> Result<(), Failure> {
    let (config, inventory) = local_inventory(path, config)?;
    let mut out = io::stdout().lock();
    #[derive(serde::Serialize)]
    struct Summary {
        declarations: usize,
        diagnostics: usize,
        lockfiles: usize,
        manifests: usize,
        resolutions: usize,
    }
    #[derive(serde::Serialize)]
    struct Report<'a> {
        complete: bool,
        diagnostics: &'a [upkeep_core::InventoryDiagnostic],
        discovery: &'a upkeep_core::ScanReport,
        excluded_ecosystems: &'a [upkeep_core::Ecosystem],
        #[serde(
            skip_serializing_if = "<[PathBuf]>::is_empty",
            serialize_with = "upkeep_core::portable_path::paths"
        )]
        exclude_paths: &'a [PathBuf],
        excluded_manifests_omitted: usize,
        project_coverage: std::collections::BTreeMap<String, upkeep_core::CoverageStatus>,
        declaration_only: Vec<&'a upkeep_core::Dependency>,
        #[serde(serialize_with = "upkeep_core::portable_path::paths")]
        lockfiles: &'a [PathBuf],
        resolved: &'a [upkeep_core::ResolvedPackage],
        summary: Summary,
    }
    let report = Report {
        complete: inventory.complete(),
        diagnostics: &inventory.diagnostics,
        discovery: &inventory.discovery,
        excluded_ecosystems: &inventory.excluded_ecosystems,
        exclude_paths: config.exclude_paths(),
        excluded_manifests_omitted: inventory.excluded_manifests_omitted,
        project_coverage: inventory.project_coverage(),
        declaration_only: inventory.declaration_only(),
        lockfiles: &inventory.lockfiles,
        resolved: &inventory.resolved,
        summary: Summary {
            declarations: inventory.discovery.dependencies.len(),
            diagnostics: inventory.diagnostics.len() + inventory.discovery.diagnostics.len(),
            lockfiles: inventory.lockfiles.len(),
            manifests: inventory.discovery.manifests.len(),
            resolutions: inventory.resolved.len(),
        },
    };
    serde_json::to_writer_pretty(&mut out, &report)
        .map_err(|_| Failure::new(1, "cannot write inventory"))?;
    writeln!(out).map_err(|_| Failure::new(1, "cannot write inventory"))?;
    if inventory.complete() {
        Ok(())
    } else {
        Err(Failure::new(4, "inventory is incomplete; see diagnostics"))
    }
}

fn scan(path: &Path, format: Format, explicit: Option<&Path>) -> Result<(), Failure> {
    let config_path = explicit
        .map(Path::to_owned)
        .unwrap_or_else(|| path.join("upkeep.yaml"));
    let config = read_config(&config_path, explicit.is_none())?;
    let options = upkeep_managers::ScanOptions {
        python: config.python_enabled(),
        npm: config.npm_enabled(),
    };
    let report = upkeep_managers::scan_with_exclusions(path, options, config.exclude_paths())
        .map_err(|error| Failure::new(4, error.to_string()))?;
    write_report(&report, format, config.exclude_paths())
        .map_err(|error| Failure::new(1, format!("cannot write output: {error}")))?;
    if report.diagnostics.is_empty() {
        Ok(())
    } else {
        Err(Failure::new(
            4,
            "discovery is incomplete; see report diagnostics",
        ))
    }
}
fn local_inventory(
    path: &Path,
    explicit: Option<&Path>,
) -> Result<(Config, upkeep_core::Inventory), Failure> {
    let config_path = explicit
        .map(Path::to_owned)
        .unwrap_or_else(|| path.join("upkeep.yaml"));
    let config = read_config(&config_path, explicit.is_none())?;
    let inventory = upkeep_managers::inventory_with_exclusions(
        path,
        upkeep_managers::ScanOptions {
            python: config.python_enabled(),
            npm: config.npm_enabled(),
        },
        config.exclude_paths(),
    )
    .map_err(|e| Failure::new(4, e.to_string()))?;
    Ok((config, inventory))
}

fn check_config(config: Option<PathBuf>) -> Result<(), Failure> {
    let path = config.unwrap_or_else(|| PathBuf::from("upkeep.yaml"));
    read_config(&path, false)?;
    output_line(&format!("Configuration is valid: {}", path.display()))
}

fn read_config(path: &Path, allow_missing: bool) -> Result<Config, Failure> {
    config_snapshot(path, allow_missing).map(|(config, _)| config)
}

fn digest(data: &str) -> String {
    digest_bytes(data.as_bytes())
}

fn digest_bytes(data: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, data)
        .as_ref()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect()
}

fn config_snapshot(path: &Path, allow_missing: bool) -> Result<(Config, String), Failure> {
    let fail =
        |message: String| Failure::new(3, format!("configuration {}: {message}", path.display()));
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if allow_missing && error.kind() == io::ErrorKind::NotFound => {
            return Ok((Config::default(), "built_in_defaults".to_owned()));
        }
        Err(error) => {
            return Err(fail(format!(
                "{error}; run `upkeep init` to create configuration"
            )));
        }
    };
    if !metadata.is_file() {
        return Err(fail(
            "must be a regular file (symlinks are not followed)".into(),
        ));
    }
    let file = fs::File::open(path).map_err(|error| fail(error.to_string()))?;
    let mut input = String::new();
    file.take(MAX_CONFIG_BYTES as u64 + 1)
        .read_to_string(&mut input)
        .map_err(|error| fail(error.to_string()))?;
    Ok((
        Config::parse(&input).map_err(|error| fail(error.to_string()))?,
        digest(&input),
    ))
}

fn init(force: bool, config: Option<&Path>) -> Result<(), Failure> {
    if config.is_some() {
        return Err(Failure::new(
            2,
            "init writes ./upkeep.yaml; --config is supported by check and scan",
        ));
    }

    write_default_config(force)
}

fn write_default_config(force: bool) -> Result<(), Failure> {
    let path = Path::new("upkeep.yaml");
    let fail = |error: io::Error| {
        Failure::new(
            3,
            format!(
                "cannot create upkeep.yaml: {error}; use --force to replace an existing regular file"
            ),
        )
    };
    if force {
        match fs::symlink_metadata(path) {
            Ok(metadata) if !metadata.is_file() => {
                return Err(Failure::new(
                    3,
                    "refusing to replace a non-regular upkeep.yaml",
                ));
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(fail(error)),
            _ => {}
        }
    }
    let mut temporary = tempfile::NamedTempFile::new_in(".").map_err(fail)?;
    temporary
        .write_all(DEFAULT_CONFIG.as_bytes())
        .map_err(fail)?;
    temporary.as_file().sync_all().map_err(fail)?;
    let result = if force {
        temporary.persist(path)
    } else {
        temporary.persist_noclobber(path)
    };
    result.map_err(|error| fail(error.error))?;
    output_line("Created upkeep.yaml\nNext: upkeep check, then upkeep scan --path .")
}

fn output_line(message: &str) -> Result<(), Failure> {
    writeln!(io::stdout().lock(), "{message}")
        .map_err(|error| Failure::new(1, format!("cannot write output: {error}")))
}

fn write_report(report: &ScanReport, format: Format, exclude_paths: &[PathBuf]) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    match format {
        Format::Json => {
            #[derive(serde::Serialize)]
            struct Report<'a> {
                #[serde(flatten)]
                scan: &'a ScanReport,
                #[serde(
                    skip_serializing_if = "<[PathBuf]>::is_empty",
                    serialize_with = "upkeep_core::portable_path::paths"
                )]
                exclude_paths: &'a [PathBuf],
            }
            serde_json::to_writer_pretty(
                &mut stdout,
                &Report {
                    scan: report,
                    exclude_paths,
                },
            )?;
            writeln!(stdout)
        }
        Format::Human => {
            writeln!(
                stdout,
                "Found {} dependencies in {} manifests",
                report.dependencies.len(),
                report.manifests.len()
            )?;
            for path in exclude_paths {
                writeln!(stdout, "Excluded by configuration: {path:?}")?;
            }
            for dependency in &report.dependencies {
                writeln!(
                    stdout,
                    "{:?} [{:?}] {}: {:?}",
                    dependency.manifest, dependency.group, dependency.name, dependency.requirement
                )?;
            }
            for diagnostic in &report.diagnostics {
                writeln!(
                    stdout,
                    "{:?}: {:?}: {:?}",
                    diagnostic.manifest, diagnostic.code, diagnostic.message
                )?;
            }
            Ok(())
        }
    }
}

#[derive(Subcommand)]
enum WorkspaceCommand {
    /// Inventory all supported repository lock owners without selecting updates.
    RepositoryInventory {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Verify pnpm workspace references and locked importers, including nested packages.
    PnpmInventory(pnpm::Inventory),
    /// Print the updated pnpm workspace YAML or direct package manifest to stdout.
    PnpmEdit(pnpm::Edit),
    /// Prepare a verified pnpm lockfile and owner patch using an offline resolver.
    PnpmPrepare(Box<pnpm::Prepare>),
}

fn run_workspace(command: WorkspaceCommand, config: Option<&Path>) -> Result<(), Failure> {
    match command {
        WorkspaceCommand::PnpmInventory(args) => pnpm::inventory_or_groups(args, config),
        WorkspaceCommand::PnpmEdit(args) => pnpm::edit(args),
        WorkspaceCommand::PnpmPrepare(args) => pnpm::prepare_workspace(*args),

        WorkspaceCommand::RepositoryInventory { path } => {
            let settings = read_config(
                config.unwrap_or(&path.join("upkeep.yaml")),
                config.is_none(),
            )?;
            let report = upkeep_managers::repository_inventory(&path, settings.exclude_paths())
                .map_err(|e| Failure::new(4, e.to_string()))?;
            output_line(
                &serde_json::to_string(&report)
                    .map_err(|_| Failure::new(1, "cannot encode coverage"))?,
            )?;
            if report.complete {
                Ok(())
            } else {
                Err(Failure::new(4, "incomplete project coverage"))
            }
        }
    }
}
