# Operational readiness

## Evidence at the v0.4.0 baseline

The CLI can discover, inventory and plan Python and npm updates offline with recorded metadata. The portable journey exercises nested projects and checks that inputs stay unchanged. Local validation at 5e47b9d passed 172 Rust tests, six Python release tests and five Azure simulations. The locked dependency audit failed for serde_json 1.0.154 ([#93](https://github.com/lhajoosten/upkeep-bot/issues/93)). Re-run the [engineering gates](engineering-standards.md) on the revision to be shipped.

The [stable image job](https://github.com/lhajoosten/upkeep-bot/actions/runs/46183712255) reported success for v0.4.0. An anonymous pull check returned 401. Require an authenticated pull by digest and run `bash scripts/check-container.sh "$IMAGE" 0.4.0` from the matching checkout before relying on that artifact. Use the actual version for later images. Record the digest and keep the prior working digest for rollback. See [release operations](releasing.md) and [#97](https://github.com/lhajoosten/upkeep-bot/issues/97).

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
3. Prioritize the publication state transitions when reviewing [complexity findings](https://github.com/lhajoosten/upkeep-bot/issues/98). Retain ownership and duplicate-prevention tests during refactoring.

## CI baseline

For Rust CI runs 47659289757, 46183670076, 46183449249, 46183373798 and 46183169711 the median elapsed time was 139 seconds and the median sum of successful job durations was 396 runner-seconds. The separate scanner took 61 seconds on the first run. Its Rust job took 183 seconds including 84 seconds for release compilation. The container job took 133 seconds. Cache hit rates were unavailable. Compare like-for-like job sets and record cache hits before attributing savings to [#100](https://github.com/lhajoosten/upkeep-bot/issues/100).
