# Upkeep

<img width="2172" height="724" alt="upkeep-bot-header" src="https://github.com/user-attachments/assets/e0c743aa-508c-4bd9-9f08-6bb0dddc89d0" />

Upkeep is an Azure DevOps-first dependency management bot being built in Rust for Python and TypeScript/npm projects.

The CLI creates/validates YAML configuration and discovers static Python and TypeScript/npm dependencies in local repositories.

## Get started

### Run the Linux container

Once the first container release is published, run a scan from your repository root:

```sh
docker run --rm --platform linux/amd64 --network none --read-only --cap-drop ALL \
  --mount "type=bind,src=$PWD,dst=/workspace,readonly" \
  ghcr.io/lhajoosten/upkeep-bot:latest scan --format json
```

The image runs as UID/GID 1000 by default. Use `--user "$(id -u):$(id -g)"` if the mounted files require your host user. See the [release runbook](docs/releasing.md#container-images) for local builds and version or digest references.

### Install from source

Install Rust using [rustup](https://rustup.rs/) and a native linker (for example, Ubuntu's `build-essential`). Cargo installs the pinned Rust 1.100.0 toolchain, including rustfmt, Clippy, and rust-analyzer.

```sh
cargo install --path crates/upkeep-cli --locked
upkeep init
upkeep check
upkeep scan --path .
upkeep scan --path . --format json
```

`init` creates `upkeep.yaml` without overwriting an existing file; use `--force` to replace a regular file. `check --config PATH` validates an explicit file. See [configuration](docs/configuration.md) for schema, supported formats, limits, and exit codes.

Read [architecture](docs/architecture.md) for crate boundaries, [Rust learning notes](docs/rust-learning.md) for the concepts in this checkpoint, and [engineering standards](docs/engineering-standards.md) for checks and tooling. See [CONTRIBUTING.md](CONTRIBUTING.md) for contribution expectations.

Licensed under [MIT](LICENSE).

Discovery is recursive, bounded, and read-only. Python PEP 621 dependencies/optional groups use PEP 508/440 semantics. TypeScript and JavaScript package.json dependencies/devDependencies/peerDependencies/optionalDependencies use npm range semantics. Sorted JSON preserves source paths, groups, and original declarations. Unsupported/dynamic inputs produce explicit diagnostics and exit 4. No registries, scripts, file updates, or pull-request automation run during scanning.

The offline `scan`, `inventory`, and recorded-metadata `plan` commands have CI coverage configured for Linux, macOS, and Windows. Their JSON repository paths use forward slashes as separators; a literal backslash in a Unix filename remains a literal character. JSON paths must be valid UTF-8. Native preparation and delivery workflows and container execution are not covered by those platform checks.

Both managers are enabled by default, including mixed repositories and nested packages. npm tags, workspace protocols, aliases, file/Git/URL sources, and overrides/resolutions are explicitly unsupported in this slice. TypeScript source imports and tsconfig path mappings are not package manifests. Inventory supports adjacent npm package-lock and single-project uv lockfiles as described below; other lockfile formats remain unsupported.

Use `upkeep inspect npm is-number --minimum-days 7` or `upkeep inspect pypi sampleproject --minimum-days 7` to inspect public releases. The command returns version-ordered JSON with publication times and an age assessment. The default minimum is zero days. Missing timestamps yield unknown age. PyPI eligibility requires every available non-yanked file to meet the cutoff.

Replay saved metadata offline with a fixed evaluation time:

```sh
upkeep inspect pypi sampleproject --stdin --as-of 2024-11-07T00:00:00Z --minimum-days 1 < tests/fixtures/registry/pypi/sampleproject.json
```

Online inspection uses a direct HTTPS request with a 15-second deadline and an 8 MiB body limit. Local discovery remains offline.

Use `upkeep inspect crates-io <crate-name>` for explicit Cargo registry lookup. All three registries report source links from package metadata when a credential-free HTTPS repository URL is supplied. The CLI reports unavailable releases separately from timestamp eligibility. Check both `availability` and `age` when evaluating a version. PyPI distinguishes empty releases from fully yanked ones. Cargo inspection does not require a Cargo manifest.

To run HTTP contract tests against recorded responses, pass `--replay-port PORT` to `inspect`. The client sends its normal registry request path to the IPv4 loopback server. Each lookup runs synchronously with one 15-second total budget. A 502, 503 or 504 response without a Retry-After header permits one retry within that budget.

Run `upkeep plan --path . --format json` for a read-only JSON preview using the public registries. To reproduce it offline, supply `--stdin --as-of <timestamp>` and a JSON object mapping `npm` or `pypi` to package names and their recorded metadata. Configure default actions and package exceptions in [configuration](docs/configuration.md).

Run `upkeep inventory --path .` to report declarations together with resolutions from adjacent npm package-lock v2/v3 files and single-project Python uv.lock files. Each resolved package includes its installation location, version and matching root declarations. Missing, stale, unsupported and unreadable lockfiles leave diagnostics and exit 4. Local inventory never invokes npm.

The JSON field `project_coverage` maps each observed manifest path to `completed`, `excluded`, `missing_lockfile`, `unsupported` or `failed`. When a project has several problems, failed checks take precedence over unsupported inputs and missing lockfiles. Consult both diagnostic arrays for every affected path, including traversal failures outside known projects. The `declaration_only` list contains declarations without a verified installation, including optional dependencies absent from an otherwise complete inventory.

During traversal Upkeep records up to 1,000 excluded manifest paths in path-component order and counts the rest under `excluded_manifests_omitted`. Excluded files are never opened. Disabling all managers skips traversal and lists both ecosystems under `excluded_ecosystems`.

Use `upkeep advisory-scan --scanner-image "$SCANNER_IMAGE_ID" --output /tmp/trivy.json` for an isolated offline scan, then `upkeep advisories --path . --report /tmp/trivy.json` to match a completed Trivy filesystem scan to the local lockfiles. The JSON lists findings by severity, identifies direct and transitive matches, and retains reported fixes. Pass the same file to `upkeep plan --trivy-report trivy.json` to select registry-backed direct update candidates under repository policy. For an advisory plan, `prepare --scanner-image` checks the original and resolved projects before emitting a patch and includes the rescan evidence in the PR. Missing coverage or ambiguous matches during import exit 4. [Advisory report input and output](docs/advisories.md)


Plans use verified adjacent lockfile records as resolution baselines. An eligible version inside a range produces a lockfile-only candidate. An exact pin change identifies both the manifest and lockfile. JSON records include the owning lockfile, installation location, SHA-256 hashes of the input files and the Git checkout revision when available. Plain directories still support local preview.

Use `upkeep prepare` to produce a verified local Git patch from an individually proposed update. Use `upkeep azure-prepare-run` to stage a bounded fixed Azure run from a complete plan. See [local change preparation](docs/preparation.md) for the isolated runner, required cache and retry behavior.

Preview dependency PR titles and descriptions from a verified patch with `upkeep render-pr`. See [PR context and templates](docs/pr-context.md).

Run `upkeep monitor --path . --target <repository-id>` for one report-only inventory and planning pass. The reusable Azure Pipelines job pulls a pinned image and retains the run summary with the exact source revision. [Scheduled monitoring and replay](docs/monitoring.md)

Preview a verified update from the Upkeep container, then opt the repository into publication through its Azure Pipelines federated service connection. Targets default to report-only. Publication can be limited to specific ecosystems and update groups. Repeating a verified delivery after its PR merges returns the recorded PR and merge commit. See [Azure Repos delivery](docs/azure-delivery.md) for bounded retries on throttled reads and recovery after uncertain writes. An optional [Azure active PR limit](docs/azure-coordination.md) requires a protected coordination ref and all publishers to participate.

GitHub targets support verified preview, read-only inspection, and explicitly opted-in create-only draft pull requests. See [GitHub delivery](docs/github-delivery.md).

GitLab.com targets support verified offline preview, read-only inspection, and explicitly authorized create-only draft merge requests. See [GitLab delivery](docs/gitlab-delivery.md).

Registry inspection and planning can route npm, Warehouse-compatible Python metadata and Python Simple API JSON metadata through runner-approved feeds. See [feed routing](docs/configuration.md#registry-feed-routing) for the trust boundary and current preparation limitations.

For scheduled Azure fixed-run preparation, see [the producer setup](docs/preparation.md#scheduled-azure-producer) and [delivery](docs/azure-delivery.md).
