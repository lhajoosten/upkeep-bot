# Centralized GitHub scheduling

These provider workflows are examples for GitHub operators. The copies under
`docs/examples/github/` do not run in Source. Keep the protected-branch and
repository identity guards when evaluating a rollout.

The [Upkeep scheduler](examples/github/upkeep-scheduler.yml) runs weekly on Monday at 05:23 UTC and can also be started manually. Its first rollout is report-only. It builds the locked CLI from the reviewed protected `main` revision in the provider repository before injecting App credentials, so merged discovery coverage changes are available immediately.

Register a private GitHub App under the account that owns the consumer repositories. The App needs metadata read, contents write and pull requests write for eventual draft delivery. Workflow updates also require workflows write. Disable webhooks when the App only runs scheduled checks. Install it on the active repositories you intend to maintain.

Store the App's private key as the `UPKEEP_PRIVATE_KEY` Actions repository secret in the provider repository. Existing installations may reuse the `UPKEEP_BOT_PRIVATE_KEY` secret. Set its numeric App ID as the `UPKEEP_APP_ID` repository variable. Grant the App access to a new consumer through its installation settings and reconcile rulesets before enabling publication.

## Repository protection

Use the [branch ruleset reconciliation tool](../scripts/github_rulesets.py) with an authenticated maintainer CLI session to preview the policy:

```sh
python3 scripts/github_rulesets.py --owner lhajoosten --app-id APP_ID
```

Use the reviewed numeric App ID from GitHub App settings and confirm its installation on the active repositories before applying. The tool discovers active owned repositories, requires an active squash-only ruleset on `main` with no bypass, and adds conversation resolution and any missing deletion or non-fast-forward protection to that existing ruleset. It preserves required checks, review settings, and other rulesets. It creates Upkeep rulesets to restrict creation and updates of the entire `upkeep/` namespace to the App, enforce non-force-push history independently of the App's bypass, and prevent deletion of the exact `upkeep/state` receipt branch. Deletion remains available for regular post-merge candidate cleanup. Existing Upkeep rulesets that differ from the expected policy require operator review.

Review the output, then append `--apply` to apply and verify the changes. The script preflights all repositories before writing and compares a repository's live rulesets again before its first mutation. A partial failure leaves earlier successful changes applied. Rerun the preview before retrying.

## Report-only execution

The scheduler enumerates the App installation's repositories with a metadata-only token. It skips archived repositories. For each active consumer, it requests a fresh Contents-read token scoped to only that repository, verifies the scope, checks out `main`, and revokes the token before running Upkeep. The App private key is absent from subprocess environments.

Upkeep performs offline scan, inventory and reusable workflow pin discovery for all enrolled consumers. It also runs dedicated pnpm inventory for tracked root and nested workspace definitions or standalone lockfiles outside configured discovery exclusions, reporting a repository as partial if any workspace has incomplete coverage. It also checks committed Cargo lockfile roots with dedicated offline Cargo inventory outside configured discovery exclusions. Public repositories additionally run online dependency monitoring. Private repositories need operator-reviewed feed routing before online monitoring is enabled. Exit code 4 contributes to the partial-coverage count. All consumer check results, Git diagnostics and registry diagnostics are suppressed. The public workflow log contains only aggregate counts, and the scheduler uploads no consumer artifacts. To inspect an individual repository's detailed report, use the local commands in [inspection](inspection.md) and [monitoring](monitoring.md).

The report-only scheduler runs independently of scheduled publication. Ordinary dependency preparation needs an approved resolver image and credential-free offline cache. Before enabling automatic dependency drafts, provision the approved private resolver cache images, verify a hosted replay, and opt each intended target into publication. See [GitHub delivery](github-delivery.md), [workflow pin approvals](workflow-pins.md) and [branch recovery](branch-recovery.md).

## Scheduled workflow draft publication

The [workflow publisher](examples/github/upkeep-publisher.yml) runs Monday at 06:23 UTC and can also be started manually on protected main. It builds the locked CLI from the reviewed provider revision before injecting GitHub App credentials. Enable the protected repository variable `UPKEEP_PIN_PUBLICATION_ENABLED` only after configuring the exact App bot user ID as `UPKEEP_BOT_ID` and reviewing the publication policies.

Store explicit, operator-reviewed pin policies in the `UPKEEP_PIN_POLICIES` repository secret. A legacy policy selects exactly one call. The native publication identity is shared by all calls to the same upstream repository and release within one consumer. Each policy binds the consumer repository ID and workflow file, the source repository and reusable workflow path, the current stable release and the approved immutable replacement release. Use the complete reviewed replacement Git tree, as required by [workflow pin approval](workflow-pins.md#full-repository-approval). Illustrative values:

```json
{
  "version": 1,
  "pins": [{
    "repository_id": 123,
    "consumer_file": ".github/workflows/ci.yml",
    "source_repository": "example/provider",
    "source_path": ".github/workflows/build.yml",
    "current_version": "1.0.0",
    "current_commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "target_version": "1.1.0",
    "target_commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "target_tree": "cccccccccccccccccccccccccccccccccccccccc"
  }]
}
```

For grouped upgrades, configure the separate `UPKEEP_PIN_GROUP_POLICIES` secret with `{"version":2,"groups":[[...]]}`. Each inner array holds pin policies with the same fields as above plus a required integer `call_count`. For example, two jobs calling the same upstream file from one consumer workflow use `call_count: 2`; a second consumer workflow calling a different upstream path uses its own policy in the same inner array. All entries must identify the same consumer, upstream repository, current release and approved replacement release and tree. The scheduler rejects a legacy and grouped policy sharing a consumer/upstream identity. Grouped policies verify every mapped current and replacement upstream workflow blob and require the complete inventory of upstream calls to match. See [grouped pin evidence](workflow-pins.md#group-multiple-github-workflow-calls) for interface checks and atomic delivery.

The scheduler validates both published stable releases, verifies the approved target tree and source workflow blob, and recomputes the consumer preview at the current main checkout. It mints a single-repository write token only for the native publication command, including Workflows write permission for the workflow edit. Creation uses the protected `upkeep/state` history and retains the draft for human review. See [durable publication state](github-delivery.md#durable-publication-state).

An open Upkeep proposal defers new publication and permits only reconciliation of an exact interrupted receipt. The scheduler reconstructs the original approved evidence from the existing draft commit’s sole parent, including when main has advanced. The native reconciliation checks the exact recorded intent, original parent and complete draft tree. If no verifiable draft exists after an interrupted write and main has advanced, the state remains blocked for operator recovery. Dismissed candidates do not block later approved policies. At most one new draft is created per consumer per run. A changed pin no longer matches its configured current commit and is skipped. An incomplete workflow inventory blocks publication. The workflow evaluates all active installed repositories and emits aggregate outcome counts, including unenrolled repositories, without uploading artifacts. Disable the enablement variable to pause scheduled publication; the independent inventory scheduler remains operational.

## Scheduled dependency draft publication

The [dependency publisher](examples/github/upkeep-dependency-publisher.yml) runs Monday at 06:43 UTC and supports manual dispatch on protected `main`. It shares the workflow publisher's concurrency group and one-open-proposal limit. Enable `UPKEEP_DEPENDENCY_PUBLICATION_ENABLED` after a hosted rehearsal and configure the `UPKEEP_DEPENDENCY_POLICIES` repository secret. Each policy binds the numeric consumer ID, an immutable Linux amd64 resolver image in the owner’s GHCR namespace or a pinned official uv, Node or Rust image, and an immutable private cache image in the owner’s GHCR namespace. Private consumers additionally require `allow_public_registry: true`, an operator-owned `configuration` object, a reviewed `feed_policy` object, and an `approved_manifests` list. Before any registry request, offline discovery must exactly match the approved manifest scope. The configuration restricts enabled ecosystems and dependency policy; see [configuration](configuration.md#registry-feed-routing). Explicit `candidate` selection can bind publication to the update for which the cache was seeded. During rollout, `approved_base` may pin the consumer to its reviewed commit before any online lookups. A changed revision requires a renewed policy.

```json
{
  "version": 1,
  "consumers": [{
    "repository_id": 123,
    "resolver_image": "ghcr.io/lhajoosten/upkeep-resolver@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "cache_image": "ghcr.io/lhajoosten/upkeep-cache@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
  }]
}
```

Build and seed both images in trusted tooling. The resolver must meet the [preparation requirements](preparation.md) for the selected package manager. The cache image contains credential-free resolver inputs under `/seed`; it may use a scratch base. Grant the provider repository Actions read access to the private GHCR packages. The publisher pulls and checks the images by digest, uses the verified local resolver image ID, and copies `/seed` from a created, never-started container into temporary runner storage. Cache entries must be regular files or directories and fit within 2 GiB and 100,000 entries. The ephemeral host authenticates to GHCR through the job's package-read token and does not upload the cache or preparation evidence to Actions artifacts.

The job generates a complete revision-bound plan, selects at most one eligible group or individual using Upkeep's native candidate selection, prepares a patch using the isolated offline resolver and verifies the native GitHub preview. It then mints a repository-scoped Contents/Pull Requests write token and publishes through the protected receipt state. Incomplete evidence, unapproved private feed routing, absent cache inputs or changed repository inputs prevent publication. The public log contains only aggregate outcomes, including unenrolled consumers. No draft is merged by the scheduler.

The [private resolver cache seed workflow](examples/github/upkeep-cache-seed.yml) provides approved Python, public npm, explicitly scoped pnpm and Cargo cache pilots. On protected `main`, set `UPKEEP_CACHE_SEED_ENABLED` and store `UPKEEP_CACHE_SEED_POLICY` containing `repository_id`, the reviewed `approved_base` commit, a digest-pinned `resolver_image` and an exact individual `candidate` from `prepare-select`. The policy authorizes public PyPI or public npm metadata for a single root or nested project. Private npm seed consumers remain disabled. The candidate binds the repository-relative `pyproject.toml` or `package.json`; the job excludes every other tracked manifest of that ecosystem and verifies offline discovery contains only the approved project before any registry request. The selected project path must stay within the checkout without traversing symlinks. The seed uses Upkeep’s native temporary constrained manifest, including for changing an exact pin. npm seeding validates public registry lockfile origins, creates the cache with `npm install --package-lock-only` and `npm ci` using `--ignore-scripts`, and verifies a native offline preparation. It permits only the explicitly supported uv package and build-backend module-root settings, checks the original lock's registry and distribution URLs, seeds the matching uv version in a network-enabled isolated container with no repository or registry credentials and requires a successful native offline patch preparation. The package bootstrap contains harmless data and must reject anonymous pulls before uploading the cache. The job publishes only the immutable cache digest in its public log.

For pnpm, use an approved immutable official Node Linux amd64 image as the resolver base. The runner constructs a local pnpm tool image on demand from the verified immutable upstream GitHub release. Explicit legacy GHCR resolver digests remain accepted for existing exact pilot policies. Add `pnpm_workspace` to the seed and publication policies (`""` for the repository root or a literal relative workspace path), `approved_manifests` listing every repository-relative importer, and `allow_public_registry: true` when authorizing public npm requests for a private consumer. The individual candidate names the repository-relative importer `package.json`, its dependency group, package name and newer exact stable same-major target. Only targets at least seven days old are accepted. The seed checks every locked package source, verifies the committed and resolved lockfiles online with lifecycle scripts and pnpmfile hooks disabled, and proves native offline preparation before publishing its immutable private cache. See [pnpm preparation](pnpm.md). An unsupported toolchain or workspace setting, scope drift or nonregistry source blocks the pilot.

For Cargo, provide `cargo_workspace`, `approved_manifests` covering the complete workspace and local path graph, and an exact registry candidate identifying the manifest owner and table/alias group. Use a digest-pinned official Linux Rust tool image matching any repository toolchain pin. The seed retains only public crates.io sparse index data and crate archives after native resolution and verifies a credential-free offline patch before publication. See [Cargo dependencies](cargo.md).

The cache is refreshed by its trusted maintainers. Changes to a resolver or cache image require an updated approved digest in the publication policy. Keep the publication flag disabled until the images and an actual eligible candidate have been verified.

## Recurring dependency publication

The [recurring publisher](examples/github/upkeep-recurring-publisher.yml) runs Monday at 07:13 UTC on protected main. Enable `UPKEEP_RECURRING_PUBLICATION_ENABLED` and populate the `UPKEEP_RECURRING_DEPENDENCY_POLICIES` repository secret with version 1 and a `consumers` list. Each consumer has a numeric `repository_id`, explicit `allow_public_registry` authorization and `projects` containing the `ecosystem`, immutable `resolver_image` and exact repository-relative `manifests`. Native pnpm and Cargo scopes also require `workspace` (an empty string denotes the repository root). An empty project list enrolls a repository without a supported dependency project. Installed archived repositories are skipped by all draft publishers even when their policy entries remain present. Approval IDs outside the owner's installation are rejected.

Each run checks the current revision, approved scope and public registry origins before selecting stable compatible dependency updates at least seven days old. For pnpm scopes, the immutable resolver image is an official Node base. Explicit consumer package-manager pins determine the version; an absent pin uses the latest stable immutable upstream GitHub release. The tool image is built locally from the asset verified against its independently published SHA-256 digest and is never published. It refreshes the credential-free cache and validates a native offline patch. The private GHCR cache stores the exact revision-bound evidence required to recover a pending receipt. An open proposal defers new work. Pending state is reconciled with the original immutable evidence before selecting another update. Scope and resolver changes require an updated operator policy. The legacy exact publisher remains available through manual dispatch. The recurring job shares its concurrency group, logs aggregate outcomes and uploads no Actions artifacts.

Recurring Python projects can declare `updates.groups` in the consumer repository. The publisher imports only the validated Python group rules and keeps the approved manifest scope and public registry policy. Each candidate binds the group name and every selected declaration's exact target before seeding. If a target or membership changes before preparation, the attempt is deferred. Group preparation seeds all selected package versions in one uv project, validates the offline patch and retains the exact reviewed group evidence for recovery. A group may contain one to 32 distinct packages with different target versions.

### Automatic proposal branch synchronization

The [branch synchronization workflow](examples/github/upkeep-branch-sync.yml) runs hourly at minute 17 and also supports manual dispatch on protected main. Enable `UPKEEP_BRANCH_SYNC_ENABLED=true` once the synchronization-aware publisher is deployed. It uses the existing GitHub App ID, bot ID and private key, and shares the `upkeep-publisher` concurrency group with other publication workflows.

The workflow discovers open App-owned `upkeep/*` PRs across the active installed repositories and recovers any outstanding synchronization intent first. It uses a read token for discovery and a separate single-repository contents-write, pull-requests-read and workflows-write token for synchronization. Eligible proposals retain their PR number and exact reviewed changes when main advances without changing a reviewed path. A pending synchronization is recovered against its exact reserved commit before new publication proceeds. See [synchronize an active proposal](github-delivery.md#synchronize-an-active-proposal). It emits aggregate outcomes and uploads no artifacts. No additional cache service or credential is required.

### Refresh a stale reviewed draft

When overlapping changes prevent automatic synchronization, an operator may explicitly close the draft as superseded and dispatch the recurring workflow with `refresh_closed_draft: true`. Store a one-use `UPKEEP_STALE_REFRESH_POLICY` secret with the numeric `repository_id`, exact `prior_id` and `prior_head`, `ecosystem`, `workspace` and the approved `candidate` selection. The native publisher requires the same closed, unmerged prior receipt and identical target members, unchanged old source identity, a different verified base commit, and a fresh eligible patch. It creates a new reserved branch and appends the new receipt. An interrupted reserved intent can be reconciled with its exact recovery evidence. Ordinary scheduled runs retain closed-review suppression. Remove the one-use secret after successful verification.
