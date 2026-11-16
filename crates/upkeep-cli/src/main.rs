//! CLI composition, diagnostics, output formatting, and process exit status.
use clap::{ArgAction, Parser, Subcommand};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use upkeep_config::{Config, DEFAULT_CONFIG, MAX_CONFIG_BYTES};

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
    /// Create upkeep.yaml in the current directory.
    Init {
        /// Atomically replace an existing regular configuration file.
        #[arg(long)]
        force: bool,
    },
    /// Validate configuration; a missing file is an error.
    Check,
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
        Command::Init { force } => {
            if cli.config.is_some() {
                return Err(Failure::new(
                    2,
                    "init writes ./upkeep.yaml; --config is supported by check",
                ));
            }
            init(force)
        }
        Command::Check => {
            let path = cli.config.unwrap_or_else(|| PathBuf::from("upkeep.yaml"));
            read_config(&path)?;
            output_line(&format!("Configuration is valid: {}", path.display()))
        }
    }
}

fn read_config(path: &Path) -> Result<Config, Failure> {
    let fail =
        |message: String| Failure::new(3, format!("configuration {}: {message}", path.display()));
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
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
    Config::parse(&input).map_err(|error| fail(error.to_string()))
}

fn init(force: bool) -> Result<(), Failure> {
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
    output_line("Created upkeep.yaml\nNext: upkeep check")
}

fn output_line(message: &str) -> Result<(), Failure> {
    writeln!(io::stdout().lock(), "{message}")
        .map_err(|error| Failure::new(1, format!("cannot write output: {error}")))
}
