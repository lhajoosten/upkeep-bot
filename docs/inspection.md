# Reading dependency reports

## Discovery

Discovery is recursive, bounded, and read-only. Python PEP 621 dependencies and optional groups, as well as PEP 735 dependency groups, use PEP 508/440 semantics. TypeScript and JavaScript package.json dependencies/devDependencies/peerDependencies/optionalDependencies use npm range semantics. Sorted JSON preserves source paths, groups, and original declarations. Unsupported/dynamic inputs produce explicit diagnostics and exit 4. No registries, scripts, file updates, or pull-request automation run during scanning.

The offline `scan`, `inventory`, and recorded-metadata `plan` commands have CI coverage configured for Linux, macOS, and Windows. Their JSON repository paths use forward slashes as separators. A literal backslash in a Unix filename remains a literal character. JSON paths must be valid UTF-8. Native preparation and delivery workflows and container execution are not covered by those platform checks.

Both managers are enabled by default, including mixed repositories and nested packages. npm tags, workspace protocols, aliases, file/Git/URL sources, and overrides/resolutions are explicitly unsupported by discovery. TypeScript source imports and tsconfig path mappings are not package manifests. Inventory supports adjacent npm package-lock and single-project uv lockfiles as described below. Other lockfile formats remain unsupported.

## Registry inspection

Use `upkeep inspect npm is-number --minimum-days 7` or `upkeep inspect pypi sampleproject --minimum-days 7` to inspect public releases. The command returns version-ordered JSON with publication times and an age assessment. The default minimum is zero days. Missing timestamps yield unknown age. PyPI eligibility requires every available non-yanked file to meet the cutoff.

Replay saved metadata offline with a fixed evaluation time from the repository root.

```sh
upkeep inspect pypi sampleproject --stdin --as-of 2024-11-07T00:00:00Z --minimum-days 1 < tests/fixtures/registry/pypi/sampleproject.json
```

Online inspection uses a direct HTTPS request with a 15-second deadline and an 8 MiB body limit for non-npm and private endpoints. Public npm full packuments have a 64 MiB limit to retain per-version publication timestamps for larger supported packages such as Vite. Public npm standard-input inspection uses the same bound. Local discovery remains offline.

Use `upkeep inspect crates-io <crate-name>` for explicit Cargo registry lookup. All three registries report source links from package metadata when a credential-free HTTPS repository URL is supplied. The CLI reports unavailable releases separately from timestamp eligibility. Check both `availability` and `age` when evaluating a version. PyPI distinguishes empty releases from fully yanked ones. Cargo inspection does not require a Cargo manifest.

To run HTTP contract tests against recorded responses, pass `--replay-port PORT` to `inspect`. The client sends its normal registry request path to the IPv4 loopback server. Each lookup runs synchronously with one 15-second total budget. A 502, 503 or 504 response without a Retry-After header permits one retry within that budget.

## Planning and inventory

Run `upkeep plan --path . --format json` for a read-only JSON preview using the public registries. To reproduce it offline, supply `--stdin --as-of <timestamp>` and a JSON object mapping `npm` or `pypi` to package names and their recorded metadata. Configure default actions and package exceptions in [configuration](configuration.md).

Run `upkeep inventory --path .` to report declarations together with resolutions from adjacent npm package-lock v2/v3 files and single-project Python uv.lock files. Each resolved package includes its installation location, version and matching root declarations. Missing, stale, unsupported and unreadable lockfiles leave diagnostics and exit 4. Local inventory never invokes npm.

The JSON field `project_coverage` maps each observed manifest path to `completed`, `excluded`, `missing_lockfile`, `unsupported` or `failed`. When a project has several problems, failed checks take precedence over unsupported inputs and missing lockfiles. Consult both diagnostic arrays for every affected path, including traversal failures outside known projects. The `declaration_only` list contains declarations without a verified installation, including optional dependencies absent from an otherwise complete inventory.

During traversal Upkeep records up to 1,000 excluded manifest paths in path-component order and counts the rest under `excluded_manifests_omitted`. Excluded files are never opened. Disabling all managers skips traversal and lists both ecosystems under `excluded_ecosystems`.
