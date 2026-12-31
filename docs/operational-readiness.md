# Operational readiness

## Current decision

Keep V1 delivery disabled pending the [revision-specific qualification matrix](v1-qualification.md). The older observations below do not qualify current binaries or installation grants.

## Historical v0.7.0 adoption boundary

The following Azure rehearsals used isolated test branches and pinned builds. Run numbers identify the test project. The fixtures used different revisions as features landed. They demonstrate particular paths and do not certify every capability of the published image.

| Runs | Result | Limitation |
| --- | --- | --- |
| 58 and 62 | nginx and OpenSSL Dockerfile drafts passed before and after checks and unchanged replay. | The override fixture still had 270 findings, including a critical one. Never deploy that image. |
| 59 and 60 | pnpm default and named catalogs, a nested direct dependency, and Python grouped and single updates produced five drafts. | Frozen offline checks use a trusted seed. Private feed compatibility needs separate evidence. |
| 61 and 68 | Direct lodash and h11 updates removed the original findings on rescan. The Python case changed only pyproject.toml and uv.lock. | A scan covers the selected database and inventory. It cannot establish application reachability. |
| 63 | Two 30-package npm drafts displayed 24 frontend and 26 backend links. Replay preserved both heads and draft IDs. | Ten targets lacked an unambiguous supported match. No model was used. |
| 65–67 | Separate npm and Python branches verified one v0.6.0 image archive and completed monitoring in 8.15 and 8.20 seconds on fresh agents. | A fixed Azure artifact substituted for a private GHCR pull. The two jobs measured report-only monitoring. |

For a consumer pipeline, use an approved image digest and the [registry service connection](monitoring.md#private-container-pulls). Azure Cache@2 scoped identical binary keys to different test branches in runs 58 and 62. Replaying the same branch in run 64 restored the executable in 4.2 seconds. Avoid compiling Upkeep in consumer jobs.

## Evidence at the v0.4.0 baseline

The [historical implementation log](https://github.com/lhajoosten/upkeep-bot/blob/483e980fee2124646a9852ac131d10d00805cc69/PROGRESS.md) records early decisions and experiments. Its open items reflect that revision.

The CLI can discover, inventory and plan Python and npm updates offline with recorded metadata. The portable journey exercises nested projects and checks that inputs stay unchanged. Local validation at 5e47b9d passed 172 Rust tests, six Python release tests and five Azure simulations. The locked dependency audit failed for serde_json 1.0.154 ([#93](https://github.com/lhajoosten/upkeep-bot/issues/93)). Re-run the [engineering gates](engineering-standards.md) on the revision to be shipped.

The [stable image job](https://github.com/lhajoosten/upkeep-bot/actions/runs/46183712255) reported success for v0.4.0. An anonymous pull check returned 401. Require an authenticated pull by digest and run `bash scripts/check-container.sh "$IMAGE" 0.4.0` from the matching checkout before relying on that artifact. Use the actual version for later images. Record the digest and keep the prior working digest for rollback. See [release operations](releasing.md) and [#97](https://github.com/lhajoosten/upkeep-bot/issues/97).

## Verified changes since the baseline

- [#96](https://github.com/lhajoosten/upkeep-bot/pull/96) raised serde_json to 1.0.157. [#109](https://github.com/lhajoosten/upkeep-bot/pull/109) replaced four yanked resolutions and retained transitive advisory checks under cargo-deny 0.22.3.
- The [v0.4.1 publication](https://github.com/lhajoosten/upkeep-bot/actions/runs/48936737872) built, smoke-tested and scanned c79139c. Its publication record identifies `ghcr.io/lhajoosten/upkeep-bot@sha256:4f1d4dd3975c789f4265ec5460df404ce8d804133608ca838eb294a944645c38` for both the version and latest at publication time. Grype reported zero matches. An independent anonymous pull was unauthorized.
- [#105](https://github.com/lhajoosten/upkeep-bot/pull/105) made Lint Gate execution mandatory. The initial rollout reported complexity findings. The [current policy](../.lint-gate/policy.json) blocks complexity and exception-handling errors and reports nesting depth and parameter count as warnings. [#107](https://github.com/lhajoosten/upkeep-bot/pull/107) added throttling replays and bounded Azure read retries.
- The [v0.4.2 release](https://github.com/lhajoosten/upkeep-bot/releases/tag/v0.4.2) points to ec9e918. The [container workflow](https://github.com/lhajoosten/upkeep-bot/actions/runs/48938909129) passed its Grype gate, signed the provenance and SPDX inventory, then verified both attestations and exercised the digest on a fresh runner before promotion. Use the [verification commands](container-evidence.md) before deployment.
- The [first rolling image](https://github.com/lhajoosten/upkeep-bot/actions/runs/48939492083) passed candidate, independent verification and promotion after CI for fef45c6. Use the SHA tag or verified digest for rollback. The edge alias moves with later successful builds.
- In an isolated npm fixture, the v0.4.2 CLI prepared a semver update from 7.7.1 to 7.7.2 using a recorded catalog. The patched lockfile installed successfully offline with scripts disabled. Azure Pipelines run 37 published one draft and returned the same PR and head on replay ([#23](https://github.com/lhajoosten/upkeep-bot/issues/23)).

## Hosted Azure review cases

A project-scoped build service ran [integration candidate 44b9eb4](https://github.com/lhajoosten/upkeep-bot/commit/44b9eb479b5a4475767baa63f555a4e65deb6f8d) in an isolated Azure Repos repository. These were manual source builds with recorded catalogs. The candidate contains label and rendering changes beyond the v0.4.2 tag. Each job created drafts and replayed the same evidence, checking the PR ID, source head and unchanged result. Readback confirmed five active drafts with the expected labels and paths. Temporary repository grants were removed after the runs.

| Run | Scenario | Verified outcome |
| --- | --- | --- |
| 41 | 60 interleaved npm declarations | Two labelled drafts. Each changed its own 30 versions in the manifest and lockfile, preserved the other 30 and passed offline installation with scripts disabled. |
| 42 | Python group with an exclusion | A two-package group and a separate typing-extensions draft changed pyproject.toml and uv.lock. Each passed offline uv checks. |
| 43 | Lodash 4.17.23 to 4.18.1 | Trivy 0.77.0 detected CVE-2026-2950 and CVE-2026-4800 before the update and neither after it against the same database snapshot. The prepared report claimed the exact target fix for CVE-2026-2950. |

Azure fixture runs 38 and 39 used the same revision with publication disabled. Caching the release executable by exact revision, OS image and architecture reduced job time from 206.27 to 21.89 seconds. Both binaries had identical SHA-256 digests. Dedicated runner policies should restrict cache writers and verify the restored executable against a trusted digest before exposing provider credentials.

## Hosted monitoring and review evidence

The [v0.5.1 image](https://github.com/lhajoosten/upkeep-bot/actions/runs/48959052058) was published at `ghcr.io/lhajoosten/upkeep-bot@sha256:ef1710ace2cd60d3883d3a7370948bd7a4d52d2579933133ee3c7b87502cc205`. Azure run 49 tried this digest anonymously and received an authorization error. A second job downloaded the monitoring artifact and confirmed the failure at the pull stage. Run 50 built the Dockerfile at the same release revision (7aa673f) on a hosted agent. A separate job verified the source, target, report-only mode and `updates_available` result for a semver fixture. Authenticated GHCR access from Azure and cross-repository template resolution remain unverified. See [private pulls](monitoring.md#private-container-pulls).

Run 47 exercised the missing-token Foundry fallback with two groups of 30 npm updates. Both full renderings matched the default output byte for byte. Run 48 used [release matching](pr-context.md#match-public-npm-releases-offline) with a snapshot of 1,346 release records from 47 public repositories. Azure draft readback matched all 16 frontend and 17 backend links in the plan. Both replays preserved the draft IDs and source heads. Neither job invoked a model.

## Reproducing the workload checks

Run the [offline npm sweep](npm-scale.md) and the Python equivalent on Linux after a locked release build.

```bash
python3 -B scripts/check_python_scale.py --cli target/release/upkeep --sizes 100 1000 5000 9995 --repeats 3
```

The Python fixture distributes 9,995 direct dependencies over five uv projects with one shared transitive dependency per project. The original three-run sample reached 10,000 resolutions and 2,498 grouped updates. Median mixed planning took 462 ms with a peak of 76.2 MiB. The scripts validate repeatability independently of host speed. Neither sweep measures remote registry or PR throughput.

For the mixed ownership check use the Node image pinned in [CI](../.github/workflows/ci.yaml). The rehearsal uses a loopback npm registry and local Docker. It checks both merge orders by planning again after the first group changes the base. Shared lockfile edits can invalidate the other original patch.

## Measuring exercised code

At ce1f4d8, cargo-llvm-cov 0.9.4 reported 69.36% line coverage from the Rust suite alone. Adding the five CI replays raised coverage to 84.07% (8,231 of 9,791 lines). The Azure remote module went from zero to 82.42%. Preserve both layers when reviewing delivery changes. These numbers measure executed lines, including failure paths. They cannot establish that a real provider accepted a request.

Use Rust's llvm-tools component and cargo-llvm-cov 0.9.4 in a fresh checkout. Run the following in Bash at the repository root. The CLI must write its profiles alongside the instrumented tests.

```bash
set -e
cargo llvm-cov --workspace --locked --all-features
(
  export LLVM_PROFILE_FILE="$PWD/target/llvm-cov-target/upkeep-%p-%4m.profraw"
  cli=target/llvm-cov-target/debug/upkeep
  python3 -B scripts/check-azure-scheduled-advisories.py --cli "$cli"
  for check in iteration-status active-receipt coordination capacity-stale; do
    python3 -B "scripts/check-azure-$check.py" "$cli"
  done
)
cargo llvm-cov report
```

## Trust boundaries and recovery

| Boundary | Operator control | Evidence to collect |
| --- | --- | --- |
| Untrusted checkout to scanner | Use a read-only mount without credentials or network. Treat diagnostics and exit 4 as incomplete. Scan a fixed checkout since files can change during traversal. | Record the commit, manifest coverage and diagnostics. Investigate missing inputs before preparing a change. |
| Registry and resolver to preparation | Approve feeds in the runner. Isolate package tools from publishing tokens and restrict egress. Never execute target lifecycle scripts as a validation shortcut. | Keep the plan, input hashes, patch and preparation report together. Regenerate on drift. |
| Prepared patch to provider | Default to report-only. Bind the target, base revision, bot identity and scope in trusted configuration. Use short-lived repository-scoped credentials only in the publishing job. | Verify remote ownership and current contents before acting. Reconcile an uncertain write before retrying. Follow [Azure recovery](azure-coordination.md) for frozen coordination state. |
| CI to registry | Keep PR checks read-only. Restrict release writes to trusted workflows and deploy by verified digest. | Match the revision, scan result and publication record. Stop promotion on missing evidence. |

## What remains unproven

1. Rehearse scheduled producer and consumer runs with federation in a dedicated Azure project. Verify one PR on replay, changed-candidate handling, interrupted recovery and private feed routing. Track [#27](https://github.com/lhajoosten/upkeep-bot/issues/27), [#33](https://github.com/lhajoosten/upkeep-bot/issues/33) and [#30](https://github.com/lhajoosten/upkeep-bot/issues/30). Local HTTP replays cannot establish hosted permissions.
2. Keep GitHub and GitLab publishing opt-in and create-only until lifecycle reconciliation is verified ([#28](https://github.com/lhajoosten/upkeep-bot/issues/28)). Require an operator to resolve ambiguous outcomes.
3. Replan after the base changes. The hosted runs exercised unchanged replays. Automatic replacement of a changed active draft remains a separate lifecycle concern.

## CI baseline

For Rust CI runs 47659289757, 46183670076, 46183449249, 46183373798 and 46183169711 the median elapsed time was 139 seconds and the median sum of successful job durations was 396 runner-seconds. The separate scanner took 61 seconds on the first run. Its Rust job took 183 seconds including 84 seconds for release compilation. The container job took 133 seconds. Cache hit rates were unavailable. Compare like-for-like job sets and record cache hits before attributing savings to [#100](https://github.com/lhajoosten/upkeep-bot/issues/100).

[Cold PR](https://github.com/lhajoosten/upkeep-bot/actions/runs/48937801479) and [warm main](https://github.com/lhajoosten/upkeep-bot/actions/runs/48938513463) observations after [#110](https://github.com/lhajoosten/upkeep-bot/pull/110) include the required complexity scanner. Times are seconds. Runner totals sum successful jobs without billing multipliers.

| Cache hits | Elapsed | Runner total | Windows | macOS | Rust | Container | Complexity | Quality |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 of 3 | 131 | 506 | 118 | 105 | 108 | 105 | 66 | 4 |
| 3 of 3 | 120 | 366 | 56 | 35 | 78 | 112 | 83 | 2 |

The warm portable jobs saved 132 runner-seconds in this sample. The container job dominated elapsed time on the warm run. Different revisions, trigger types and runner conditions limit attribution. Compare additional runs before changing the container cache or build strategy.
