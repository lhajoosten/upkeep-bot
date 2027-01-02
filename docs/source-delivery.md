# TanStack Source dependency delivery

Upkeep uses the same offline discovery, inventory, policy, planning and preparation commands for Source checkouts. Source adds a local draft preview and optional read-only installation preflight. Keep the descriptor and app secret on the operator side of the preparation boundary. The preview fingerprint identifies rendered content and carries no publication authority.

## Preview a dependency proposal

Use [local preparation](preparation.md) to produce a report and patch from the same resolver run. Check out the exact prepared revision. Keep the following target descriptor in an operator-owned directory outside the checkout. The IDs and SHA are examples.

~~~json
{
  "owner": "lhajoosten",
  "repository": "consumer",
  "repository_id": "repo_123",
  "installation_id": "install_456",
  "branch": "main",
  "base_revision": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
}
~~~

~~~sh
upkeep source-preview --path . --target ../source.json \
  --report ../prepared.json --patch ../prepared.patch
~~~

Preview reconstructs the prepared files from committed blobs and checks the patch and file digests. It prints the deterministic proposal head, files and draft title and body without network access. The expected base must be the current checkout HEAD and the report's full SHA-1 object ID. Source SHA-256 repositories and active-PR budgets are currently outside this adapter's supported scope.

An optional rollout uses the existing report-only default and group and ecosystem filters. A policy deferral can be evaluated through source-publish. A publication-eligible request without the exact operator approval exits 5 before acquiring credentials.

## Inspect a picked installation

Only a trusted operator may run `source-preview --inspect`. The default requires exactly `contents:read` and `pulls:read`. For an owner-approved pilot with an existing five-grant app, install it on exactly one disposable repository and pass `--inspect --disposable-pilot`. This flag requires exactly `contents:read`, `contents:write`, `pulls:read`, `pulls:create` and `surfaces:write`. Keep the registrations as configured. The flag selects a local inspection policy. The grant remains write-capable at Source. The documented token exchange inherits installation permissions and exposes no downscoping parameters. [Source app guide](https://source.tanstack.com/docs/apps/build#the-routes-of-the-app-server)

On the protected operator runner, set `UPKEEP_SOURCE_OWNER`, `UPKEEP_SOURCE_REPOSITORY`, `UPKEEP_SOURCE_REPOSITORY_ID` and `UPKEEP_SOURCE_INSTALLATION_ID` from independently verified Source records. Supply `UPKEEP_SOURCE_APP_SECRET` via the runner's secret store. The owner, repository name and both IDs must match the external descriptor. Run the preview command above with the inspection flags appended after the owner approves the disposable pilot.

Upkeep checks expiration, the exact action set and the single picked repository before using the token. The transport can only GET metadata for that repository, GET its open PRs filtered by proposal head, and GET matching PR details. It never pushes Git refs, creates PRs, or writes cards. A matching draft must have the expected bot author, branch pair, repository, stored base, list/detail head, title and body. A match is an observation of Source's metadata. The live ref is explicitly unverified and an observation does not authorize mutation. Unresolved pagination, conflicting matches, changed text and unverifiable metadata fail closed.

The app secret is used only at the install token route. The installation token is used only for repository REST reads. Neither is written to disk or printed. An HTTP error prints the status and operation without including response bodies. Calls have a timeout and do not follow redirects or automatically retry token exchanges. On 401 or 403, confirm installation and permissions before retrying. On 429 or service errors, wait and rerun the preflight. To revoke access, disable the operator invocation, uninstall the app and rotate the app secret if exposed. Preserve existing branches and proposals during rollback. [Source app guide](https://source.tanstack.com/docs/apps/build) · [Install an app](https://source.tanstack.com/docs/apps/install)

## Shared picked installation

The default is one picked repository. For the existing five-grant pilot only, the protected operator can set `UPKEEP_SOURCE_PICKED_REPOSITORIES` to an independently approved comma-separated list of exact same-owner `owner/name` values including the target. Reconcile all repository IDs with the owner installation before changing this setting. Never take this list from a job, a checkout or a token response. The whole selection must match on exchange and before publication. Each invocation still reads only its independently bound target. Draft publication requires independent approval for the private target and its protected default branch.

## Pin a dedicated Source app

The existing default is `upkeep-bot[app]`. To use a separate private app, add
`"app_slug": "canary-1"` to the external target and independently set
`UPKEEP_SOURCE_APP_SLUG=canary-1` on the protected runner. Use the registered
slug without the `[app]` suffix. Both settings must match before authentication.
Git authentication and PR author verification then use `canary-1[app]`.

A different slug changes the branch scope, receipt identity and approval digest.
Start with a fresh preview on a separate target. Do not switch identities for
an active proposal. Omitting both settings preserves existing approvals and
branches. The picked repository, installation, grants and branch rules still apply.

## Operator-only draft qualification

The historical pilot is retired. Use private test repositories only. Never automatically copy a preview digest into the writer. For separate qualification a trusted operator reviews the prepared tree, report, target and rendered text, approves exactly one preview's `approval_sha256` as `UPKEEP_SOURCE_APPROVED_DRAFT`, and supplies the independent IDs and protected secret above. The external descriptor must also opt in to publish. The old pilot switch confers no rights. Prefer an installation scoped to one private SHA-1 repository. Drafts require `contents:read`, `contents:write`, `pulls:read` and `pulls:create`. The only additional draft action accepted is `surfaces:write`. Denied access to rules or checks blocks qualification.

For an existing account-wide installation, set `"allow_all_repos": true` in the external descriptor **and** `UPKEEP_SOURCE_ALLOW_ALL_REPOS=true` on the protected runner. Explicitly set `UPKEEP_SOURCE_APP_SLUG` and the four owner, repository and ID variables above. The installation token retains its account-wide permissions. Upkeep binds the operation to the named target and verifies its private visibility. Keep the token away from repository-controlled steps. Recreate the offline preview and independently approve its new digest before enabling the writer.

`source-publish` takes the same target, report and patch as preview. Only the confirmed creator of the stable group ref can submit one draft. Before each mutation Upkeep checks the live base, grant and exact default-branch rule requiring PRs. It reads back refs, app authorship, text, stored SHAs and checks for that head. A receipt confirms draft identity only. Pending, empty or failing checks do not mean readiness. Filtered history is bounded to four pages. An inconclusive POST is reconciled by reads only. Preserve the branch and inspect manually on drift, an orphaned ref or ambiguous state. Wait for any provider cooldown before reconciling.

Retain the entire publication JSON. Pass `--prior-publication FILE` to both preview and publication for a replay restricted to the same review. Changed text, targets or patch require manual review. Reprepare after base movement. Source accepts branch names at creation and offers no atomic base/head condition there. Updating a branch with the base cannot condition arbitrary edits and simultaneous review-text changes. Refresh stays unsupported. Disable publication by removing the approval and restoring report-only policy. Preserve receipts and refs.

## Source CI examples

Copy [scan](../examples/source/upkeep-scan.ts) and optionally [manual monitor](../examples/source/upkeep-plan.ts) to `.source/workflows/`. Set the exact full repository name in the monitor and review the protected main branch and public package-name egress. Both jobs use the built-in Linux runner. No cache, Docker, secrets, write permissions or package hooks are needed on the runner. In a trusted setup checkout stage the reviewed binary once alongside its redistribution notices. The scratch image itself has no shell.

```sh
image=lhajoosten/upkeep-bot@sha256:c43d850927128732189b84c3cf00dff59fd1d6f049e2d4f13504d031ea2db576
mkdir -p .source/tools
id=$(docker create --platform linux/amd64 "$image" --version)
docker cp "$id:/usr/local/bin/upkeep" .source/tools/upkeep
docker rm "$id"
echo '00fb06fdcda51b3ba67c8c5bfe61dc459cd32006f1398a21024f1d9eb100c4ec  .source/tools/upkeep' | sha256sum -c -
```

Include the checked executable in the reviewed consumer commit. Run `src ci sync`, `src ci plan` and `src ci run upkeep-scan scan --no-forge-cache`. A missing or mismatched blob fails before execution. The PR job emits the Git revision, npm and Python declarations and diagnostics. Inspect diagnostics for partial results. Manual monitoring requires protected main and emits a three-day report artifact. Neither job prepares a patch or authenticates an app.

## Separate trusted preparation and review

Keep approved registry metadata, cache seeding and [isolated preparation](preparation.md) on a trusted producer. The registry-free `scripts/source-resolvers.sh` bootstrap requires Linux amd64 Docker and approved public downloads. Never run it in a PR job. An approved preparation download must contain `plan.json`, `report.json` and `update.patch`. The monitor summary alone is insufficient.

On the operator's Linux runner, use an immutable download and two independent records outside it. From authenticated provenance record the selected run's string fields `repository_id`, `ref`, `base`, `producer` (workflow revision), `workflow`, `run`, `attempt`, `trust`, `tool_sha256` and `resolver_image` as an observation object. Compare to current protected default ref, live base, approved workflow, latest successful attempt, pinned binary and resolver before approving. An independent approval object contains the expected observation under `identity` and reviewed digests by filename under `sha256`. If any source is unavailable stop. Keep a durable operator-only ledger across retries.

```sh
python3 -B scripts/source_handoff.py --approval "$approval" --observation "$observation" \
  --artifact "$download" --ledger "$ledger"
```

This local verifier records one exclusive claim per repository, workflow and run, including across attempts. It never calls a forge. It cannot authenticate a CI claim or grant publication. Recheck protected evidence and immutable bytes before any separate operator decision. After interruption inspect the retained claim and remote state manually. No direct CI-to-app path is qualified. A CI bot token cannot substitute for an installation grant. [Source job identity](https://source.tanstack.com/docs/apps/ci-identity) requires separate signed-claim verification. Source module locks and `src ci update --check` remain separate from GitHub workflow pins.
