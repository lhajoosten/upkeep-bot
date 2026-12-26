# Configuration

Run `upkeep init` or copy the [starter configuration](../examples/upkeep.example.yaml) to `upkeep.yaml` in the repository root.

```yaml
version: 1
managers:
  - python
  - npm
```

`version` is required and must be 1. `managers` defaults to `[python, npm]`; `[]` disables managers. Only `python` and `npm` are accepted; duplicates, unknown fields/keys, multiple YAML documents, and incorrect types fail validation. Both Python and TypeScript/npm discovery are implemented and enabled by default.

- `upkeep init` writes `./upkeep.yaml`; `--force` replaces an existing regular file atomically. `--config` is rejected for init.
- `upkeep check` requires `./upkeep.yaml`; `--config PATH` selects another required file.
- Configuration symlinks and non-regular files are rejected.
- Inputs are limited to 64 KiB, YAML depth 16, 4096 events, and 64 KiB scalar bytes; parser alias limits also apply. Remote includes and environment interpolation are not enabled.
- `-v` / `-vv` select stderr diagnostic verbosity. Ordinary command output uses stdout.

Exit codes: 0 for success; 1 for output failure; 2 for invalid arguments; 3 for configuration reading/validation/initialization errors. Error messages identify the file and failure without source snippets.

## Scan contract

`scan --path DIR` uses `DIR/upkeep.yaml`, defaulting to both manager identifiers if absent. `--config PATH` selects a required file relative to the working directory; no ancestor search occurs. `managers: []` returns an empty report after validating the root.

Python `project.dependencies`, `project.optional-dependencies` and PEP 735 `dependency-groups` contain PEP 508 strings. Package names are normalized; constraints retain PEP 440 semantics, while the original requirement preserves extras and unevaluated markers. Base group is `project`; optional groups are `optional:<extra>`, and dependency groups are `dependency-group:<name>`. Group includes use normalized names, reject missing groups and cycles, and retain the original declaration owner for inventory and editing. uv inventory supports these groups when an adjacent single-project lockfile has a matching project owner and expanded group metadata; group-only lockfile layouts without a project owner remain unsupported. Unconstrained packages have `constraint: null`; duplicate declarations remain separate.

Dynamic dependency sections are diagnosed and skipped. Invalid TOML/section types, invalid requirements, direct references, invalid PEP 735 group definitions, Poetry declarations, and recognized PDM/uv dependency/source overrides are explicit failures. Build-system requirements, requirements files, lockfiles, and unrelated tool metadata are outside scope. This is not a complete PEP 621 metadata validator.

JSON contains sorted `manifests`, `dependencies`, and `diagnostics` arrays. Dependency fields: `manifest`, `group`, `name`, `ecosystem`, `requirement`, `constraint`. Diagnostic fields: `manifest`, `code`, `message`. Codes: `unsupported`, `invalid_manifest`, `invalid_dependency`, `filesystem`, `limit`. Paths are relative to the root; human output escapes untrusted text. Debug logs stay on stderr. Any diagnostic exits 4; configuration failures exit 3; invalid arguments exit 2; output failures exit 1. Root/configuration failures have no JSON report.

Set `exclude_paths` to an explicit list of repository-relative files or directories for fixtures or generated projects that should not participate in dependency discovery.

```yaml
version: 1
exclude_paths:
  - tests/fixtures
  - examples/generated/package.json
```

Each entry is a literal portable path using slash separators, with at most 128 unique paths of at most 1,024 bytes each. Absolute paths, parent traversal, empty segments and wildcards are rejected. Directory matching uses complete path components, so excluding `tests/fixtures` does not exclude `tests/fixtures-neighbor`. The scanner does not descend into excluded subtrees or read excluded files. Scan, inventory, plan and monitor report the configured exclusions when present. Excluded files do not contribute to plan input fingerprints. Excluding a supported or competing lockfile beside an included manifest leaves resolution coverage incomplete, because ownership cannot be verified. The exclusion configuration itself remains bound to the plan and changing it requires regeneration before preparation. The dedicated pnpm workspace inventory still inspects the complete explicitly selected workspace. The scheduler skips workspace definitions matching the configured discovery exclusions.

Traversal skips symlink directories and diagnoses symlink/non-regular manifests. Ignored basenames: `.git`, `.hg`, `.svn`, `.venv`, `venv`, `env`, `.env`, `node_modules`, `target`, `build`, `dist`, `__pycache__`, `.tox`, `.nox`, `.mypy_cache`, `.pytest_cache`, `.ruff_cache`, `.cache`, `site-packages`. Explicitly chosen roots are scanned even with an ignored basename; `.gitignore` is not consulted. Non-UTF-8 paths are diagnosed and skipped.

Fixed limits: 100,000 entries; 64 traversal levels including root; 1,000 manifests; 1 MiB per manifest plus one overflow-detection byte; 4 KiB per requirement; 32 opening delimiters in Python requirements (a conservative parser guard including quoted text); 10,000 dependency/diagnostic records plus one limit diagnostic. Reduce the scan root when a limit is reached. Limit-aborted reports are incomplete, and concurrent edits do not have snapshot consistency.

## TypeScript and npm

`package.json` is discovered recursively, including nested workspaces. Extracted sections are `dependencies`, `devDependencies`, `peerDependencies`, and `optionalDependencies`; their original section names become groups. Scoped package names are retained. npm ranges include exact versions, caret/tilde, comparator sets, unions, hyphens, wildcards, partial versions, and prereleases. `requirement` preserves the original value; `constraint` retains its trimmed npm range. [Empty values mean any version in npm](https://github.com/npm/cli/blob/latest/docs/lib/content/configuring-npm/package-json.md); they are reported as unconstrained (null); `*` is preserved as an explicit constraint. Repeated declarations in different sections remain separate; this is not an effective install graph.

Tags (latest/next), workspace/catalog protocols, aliases, and file/Git/URL dependencies are unsupported and produce diagnostics without echoing values. Malformed range syntax is `invalid_dependency`; wrong section types/JSON are `invalid_manifest`. Top-level overrides/resolutions are diagnosed as unsupported. Other package metadata is ignored. Names are validated as ASCII npm identifiers with optional `@scope/`; no registry lookup verifies name existence.

TypeScript compatibility means package-manifest discovery; `.ts` imports, tsconfig paths, yarn/pnpm extensions, lockfiles, script execution, and workspace dependency resolution are outside scope. Package.json shares traversal, manifest, requirement, and report budgets with Python. JSON parser recursion guards stay enabled. Select only `python` or `npm` in configuration to skip the other ecosystem's manifests.

## Update policy

The plan command looks up the ecosystem and normalized package name from discovery. Each package inherits the repository defaults and overrides just the fields it sets.

```yaml
version: 1
updates:
  defaults:
    major: report
    minor: propose
    patch: propose
    other: report
    prereleases: false
  npm:
    is-number:
      major: skip
  python:
    sampleproject:
      prereleases: true
```

For exact pins the planner reports the highest eligible candidate in each update category. The first, second and third numeric component changes map to major, minor and patch even below 1.0. Special PEP 440 transitions and numeric versions with more than three components use the other policy. The default reports them for review. Range declarations without a resolution baseline show the best matching candidate and a missing-baseline decision. Group filters match declaration sections.

### Named update groups

Under `updates.groups`, give each rule a name, an `ecosystem` of `npm` or `python`, and a nonempty list of `packages`. Optional `exclude` patterns remove package names. Optional `manifests` patterns restrict the repository-relative path. A pattern is literal text with at most one `*`, matching zero or more characters including slashes. Rules apply to proposed updates after category and package policy. Overlapping rules produce an incomplete preview with all matching names.

Grouping is opt-in. Omitting `updates.groups` or setting it to `{}` keeps proposals individual. Setting `managers: []` disables discovery entirely. An exclusion removes a package from that group and leaves its individual policy in effect.

```yaml
version: 1
managers: [python]
updates:
  groups:
    tools:
      ecosystem: python
      packages: ['w*']
      exclude: [wrench]
      manifests: ['b/*']
```

Here, a proposed `widget` update in `b/pyproject.toml` joins `tools`. A `wrench` update in the same manifest and a `widget` update in `a/pyproject.toml` remain individual. Run [preparation](preparation.md) with `--update-group tools` and the same configuration used to create the plan. A changed rule requires a fresh plan. Ambiguous group membership makes the plan incomplete and prevents patch creation.

For scheduled pnpm preparation, the same group rules are read from the consumer repository's `upkeep.yaml`. The native pnpm scheduler currently supports groups with two to 32 direct registry declarations at the same locked version in one importer and dependency section. It selects a common eligible version that satisfies every member’s range, preserves range declarations, updates any exact pins, and defers unsupported groups. For example, a consumer can declare a `react` group with `ecosystem: npm`, `packages: [react, react-dom]`, and `manifests: [apps/laptop/package.json]`. See [pnpm preparation](pnpm.md).

The recurring Python scheduler supports named groups in one operator-approved uv project. Groups may contain one to 32 proposed updates with distinct package names and independent target versions. The runner imports only validated Python group rules into its scoped configuration; consumer feed, exclusion and update policies do not change the runner's registry authorization. A group is prepared atomically, and ungrouped packages remain individual candidates. `upkeep group-policy --path CHECKOUT --ecosystem python` exposes only the validated rules used for this projection.

[Azure publication](azure-delivery.md) requires its own opt-in. In the target descriptor, `"rollout": {"mode": "publish", "groups": ["tools"], "ecosystems": ["python"]}` allows this group to pass the rollout filter. An empty rollout group list excludes every candidate. Use `azure-preview` to check eligibility without writing.

## Package exceptions

Each named entry under `exceptions` requires an ecosystem, an exact package name, a reason and one of `block`, `pin` or `defer`. Use an optional repository-relative manifest path to limit a rule to one project. Python names are normalized. An optional timestamp expires the rule at that instant. Both planning and advisory assessment accept `--as-of` for replay.

```yaml
version: 1
exceptions:
  parser-regression:
    ecosystem: npm
    package: parser
    manifest: frontend/package.json
    block: ">=2.1.0 <2.1.3"
    reason: These releases misparse our configuration
  supported-client:
    ecosystem: python
    package: service-client
    pin: "2.4.1"
    reason: Required by the deployed service
  client-advisory:
    ecosystem: python
    package: service-client
    defer: GHSA-example
    expires: "2027-01-01T00:00:00Z"
    reason: Upgrade scheduled with the service migration
```

A block uses an npm range or PEP 440 specifier set. npm block ranges are limited to 256 bytes. A hyphen range whose left endpoint has a numeric component after a wildcard (such as `1.x.3 - 2`) is rejected because the npm range parser interprets it differently from npm; use `1 - 2` instead. If an npm publication cannot be parsed for range matching, the active block excludes it. A pin permits only that exact version among otherwise eligible upgrades; npm pins compare the published version spelling, including build metadata. All applicable restrictions take precedence over proposal and group policies. A blocked latest release can appear alongside an eligible earlier release. Inspect the plan's `exceptions` field for the rule name, reason and expiry.

An advisory deferral applies only to the specified finding. The assessment retains direct and transitive findings, including those with no reported fix, and records matching rules under `deferrals`. A candidate that also fixes an active advisory remains eligible for that advisory. Ordinary planning still evaluates the package under its version policies.

Source uses a separate operator-owned delivery descriptor. The shared discovery and policy settings above also apply to Source checkouts. See the [Source delivery setup](source-delivery.md).

## Registry feed routing

Repository configuration selects aliases, never endpoints or credentials. The default is `public` for both ecosystems. Set an ecosystem default and optional package rules, for example:

```yaml
version: 1
feeds:
  npm:
    default: public
    packages:
      '@team/*': internal-npm
  python:
    default: internal-python
    packages:
      example-package: public
```

Rules are exact normalized package names, with npm scope patterns of the form `@scope/*`. A package matching both an exact and scope rule is ambiguous and its plan is incomplete. Python names use normalized packaging names. Feed aliases use lowercase letters, digits and hyphens. Private names must be covered by a private default or rule; otherwise the public default is used.

The operator supplies `--feed-policy /outside/checkout/feeds.json` to `plan` or `inspect`. This trusted runner file maps aliases to an ecosystem, HTTPS endpoint and optional environment variable containing the complete Authorization header value:

```json
{"feeds":{"internal-npm":{"ecosystem":"npm","endpoint":"https://packages.example.test/npm","authorization_env":"NPM_AUTHORIZATION"}}}
```

The reserved `public` alias cannot be replaced. Missing aliases, credentials, authentication failures and missing packages fail closed; no alternate registry is queried. Redirects are disabled, requests are bounded and errors exclude endpoint and response text. Loopback HTTP is allowed for local fixtures only. Protect the runner policy and credential environment from repository authors. Reports identify the feed alias, never its endpoint or credential. Inspection retains valid public publication timestamp spelling, including offsets and fractional precision. Private timestamps are normalized. Missing or malformed publication timestamps are shown as null and assessed as unknown; their raw text is not reported. Private-feed source and changelog links are omitted because untrusted metadata can reflect credentials in URL paths; public-feed links are retained when safe. Authenticated responses are rejected before decoding if any JSON key or string value contains the full Authorization value or its credential component. A credential environment reference may be assigned to only one feed. The policy must be a regular file outside the checkout, and its path must not contain symlinks or parent traversal (`..`).

npm endpoints must serve full npm packuments at `<endpoint>/<package>` including publication times. Python endpoints default to Warehouse-compatible project JSON at `<endpoint>/pypi/<normalized-name>/json`. Set `"protocol":"simple-json"` in the runner policy for a Python Simple Repository API JSON endpoint, whose project URL is `<endpoint>/<normalized-name>/`. The client requests and requires `application/vnd.pypi.simple.v1+json`, validates the API major version and project identity, requires declared versions and nonnegative integer file sizes for API 1.1 and later, and derives versions from wheel and source distribution filenames. Unsupported or malformed filenames fail the lookup. Inspection includes parseable declared versions without files; unorderable legacy versions without files are omitted. Filenames supply metadata only and do not authorize downloads or private Python preparation. Simple API upload timestamps must use UTC with seconds and at most six fractional digits. Missing or malformed timestamps leave release age unknown. Yanked files do not make a release available. HTML indexes are unsupported. Azure Artifacts Python compatibility is not established and must not be assumed. For offline `plan --stdin` or `monitor --stdin`, supply the same runner policy to select the metadata protocol. For offline `plan --stdin`, public entries retain `npm` and `pypi` catalog keys; private entries use `<alias>:npm` or `<alias>:pypi`. Feed identity separates recordings and in-run lookups. Private npm preparation supports a restricted set of npm locks and verifies publications and dependency graph edges against approved feed metadata. See [local preparation](preparation.md) for the required evidence and unsupported forms. For [private Python preparation](preparation.md#private-python-preparation), use a live Simple JSON plan and a separate trusted cache per approved route. A virtual project may contain multiple direct, exact wheel pins, all using the same private alias. Every declaration requires evidence even for a single-package update. Public preparation remains unchanged.
