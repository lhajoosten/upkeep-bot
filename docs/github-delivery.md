# GitHub delivery

GitHub delivery supports offline preview, read-only inspection, and explicitly opted-in creation of draft pull requests.

Store a target descriptor in operator-controlled configuration, for example `.upkeep/github.json`:

```json
{"owner":"example","repository":"project","repository_id":123,"bot_id":456,"branch":"main"}
```

`repository_id` is the numeric GitHub repository ID and `bot_id` is the expected PR author's numeric GitHub user ID. Use a trusted preparation report and patch:

```sh
upkeep github-preview --target .upkeep/github.json --report prepared.json --patch update.patch
```

Run this first GitHub slice on a host with Git installed and a checkout containing the recorded base commit, or pass `--path CHECKOUT`. Even when the report embeds file contents, the command checks the base blobs, applies the patch in an isolated temporary index and compares its result with the report before making any remote request. File creation, deletion, renames and mode changes are rejected, including executable-bit changes on Windows where the filesystem may not expose them. The checkout itself is not modified. The producer's report is trusted for update titles and version semantics; this check does not independently resolve or interpret the changed dependency versions.

The command renders the same review context as Azure. It emits a draft PR proposal, exact expected base, file paths and a deterministic candidate-specific source branch. The branch identity includes the target, logical update, base revision and patch digest; different candidates do not share a source ref. The target must be reviewed by the operator and preparation artifacts must come from a trusted run.

Add `--inspect` and supply `UPKEEP_GITHUB_TOKEN` with repository read access to inspect GitHub. The adapter uses the fixed GitHub API origin, does not follow redirects, and limits request time and response size. It confirms the numeric repository identity, exact ref names, expected base head, PR branch pair, PR author ID and PR source head, then reads both refs again and rejects movement during inspection. A moved base or conflicting PR fails closed. Inspection does not prove who created a source branch or that its content matches the patch; the output reports `source_ownership: unverified`. It must not be used as authorization to write. `--replay-port` is a credential-free loopback fixture for inspection.

To enable publication, the repository target must explicitly set `"rollout":{"mode":"publish"}` and include `"app_id"` for the trusted GitHub App. Optional `ecosystems` and `groups` in `rollout` restrict eligible updates, as with Azure. GitHub delivery rejects `max_active_prs`; capacity limits are not supported. Without opt-in, `github-publish` reports a deferral and makes no remote requests. Use a trusted runner to mint an installation access token for the pinned App, scoped to only the target repository and limited to contents and pull requests write permissions. In GitHub Actions, pass the `UPKEEP_BOT_PRIVATE_KEY` secret to the token-minting step. Supply the resulting token as `UPKEEP_GITHUB_TOKEN`, and separately authorize the exact target by setting `UPKEEP_GITHUB_REPOSITORY_ID`, `UPKEEP_GITHUB_TARGET_REF` (for example, `refs/heads/main`), `UPKEEP_GITHUB_APP_ID`, and `UPKEEP_GITHUB_BOT_ID` from runner-controlled settings. These values must match the target descriptor.

```sh
upkeep github-publish --target .upkeep/github.json --report prepared.json --patch update.patch
```

The runner is the trust anchor for the App identity and token minting: the adapter cannot infer the App ID from an installation token. It verifies the token has exactly the named repository through GitHub's [installation repositories endpoint](https://docs.github.com/en/rest/apps/installations#list-repositories-accessible-to-the-app-installation), then checks repository identity and the exact expected base. The adapter uses the [Git data API](https://docs.github.com/en/rest/git) to create blobs, a tree based on the exact base tree, a single-parent commit, and a new source ref. It compares every recursive tree path, mode, type and leaf object before creating a ref. It never updates an existing ref. It checks the base and source again before the PR request, but GitHub does not offer an atomic operation combining those checks and PR creation; concurrent branch changes can still occur in that interval.

A retry accepts an existing open draft only when its author is the authorized bot and its exact title, body, target, source, commit parent and complete tree match. This includes advisory context. An ambiguous PR response is reconciled using those same checks. In default one-step mode, a source branch without such a PR has no independently provable owner and causes a conservative failure, including after an ambiguous ref creation; an operator must investigate it. Closed PR history blocks recreation of the same candidate, including after its source ref is removed. Publication does not update, merge or close PRs, recover completed PRs, or delete refs. `--replay-port` is a credential-free local fixture and must not be used as a production authorization mechanism.

For a recoverable handoff between branch creation and submission, use [two-step publication](branch-recovery.md) with a protected runner receipt.

Use [prior publication evidence](branch-recovery.md#carry-a-previous-review-across-changed-candidates) with `--prior-publication` to defer changed candidates while a bot draft is open and honor closure of the same proposed versions after rebasing.

### Durable publication state

For centrally scheduled dependency publication, opt in with `--persist-state`:

```sh
upkeep github-publish --target .upkeep/github.json --report prepared.json \
  --patch update.patch --persist-state
```

The operator must provision the App-only write and history rules for the entire `upkeep/` namespace and the no-bypass deletion rule for `upkeep/state`. The publisher verifies the active receipt branch rules and scoped installation identity before accessing state. The state branch is initialized as a separate root commit and contains only a bounded `state.json` document. It stores opaque logical update identities, pending intent fingerprints and verified review receipts. It contains no credentials, dependency patches or source files.

The publisher commits a pending intent before creating a candidate source ref. On successful verified creation or reconciliation, it advances the state branch by fast-forward with the resulting review receipt. An identical candidate can reconcile an interrupted publication. A different candidate for the same update is blocked while an interrupted intent remains; replay the exact trusted preparation inputs to recover. Occupied source refs without a verified PR still fail closed. Concurrent state writes are rejected if they would move the branch non-fast-forward. The publisher independently verifies the state tree, commit parent and exact ref readback before continuing.

The state mode is incompatible with `--prior-publication`, `--stage-branch` and `--resume-branch`. Do not delete the state branch or mix manual publication with state-managed publication for the same logical update. Keep preparation evidence privately until its publication is confirmed. No new draft is written for an existing active or dismissed candidate when the retained review policy defers it.
