# Azure Repos delivery preview

Use a trusted preparation report and its patch to preview the Azure draft pull request. The command runs offline and requires no credentials. Store the target descriptor in operator-controlled configuration. Use the project and repository GUIDs so renames preserve the target identity.

```json
{
  "organization": "example",
  "project_id": "00000000-0000-4000-8000-000000000001",
  "repository_id": "00000000-0000-4000-8000-000000000002",
  "branch": "main"
}
```

```sh
upkeep azure-preview --target azure-target.json \
  --report /tmp/tools-prepared.json --patch /tmp/tools.patch
```

To label newly created drafts, add `"labels": ["deps:frontend"]` or `"labels": ["deps:backend"]` to the target JSON alongside `"branch"`. The list applies to every new draft for that target. Omit it or use `[]` to send no labels. Use distinct names without surrounding whitespace or control characters. Upkeep rejects empty names and case-insensitive duplicates.

Check `pull_request.labels` in the preview. Upkeep sends each name as a [tag definition](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests/create?view=azure-devops-rest-7.1#webapitagdefinition) in the draft creation request. Changing labels preserves the source branch and leaves existing PRs untouched. Regenerate a fixed run after editing its target descriptor because the run pins the full file digest.

The output includes the expected base commit, verified patch digest, REST endpoint and proposed draft fields. The branch name is derived from the organization, project ID, repository ID, base branch and logical update identity. Group membership and target versions can change while retaining the same source branch. Preview checks that the description fits the Azure limit of 4,000 UTF-16 code units. For a large update group, pass a shorter PR template with `--template` or split the group before publishing. The report describes local intent. Select remote inspection to check the current branch pair. [Azure Repos create pull request API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests/create?view=azure-devops-rest-7.1)

Add `--inspect` to read the target and source refs and look for an active PR for that exact branch pair. Supply a repository-scoped read token from the runner through `UPKEEP_AZURE_TOKEN`. The adapter calls the fixed Azure DevOps HTTPS origin, disables redirects and applies time and response-size limits. A moved base requires preparation against the new revision. An observed PR or source branch still requires ownership verification before publication.

Each Azure GET has a 15-second budget including waits and up to three attempts. HTTP 429, 502, 503 and 504 trigger retries with a 100 ms wait before the second attempt and 200 ms before the third, with up to 63 ms of random jitter added to each wait. A single numeric `Retry-After` in seconds sets the minimum wait. If the delay cannot fit, or the header is repeated, malformed or an HTTP date, the read returns the HTTP error for operator review. Respect the service's backoff before rerunning. Other errors, including authentication failures, stop the read immediately. Upkeep never automatically resends a failed POST. Review any uncertain write against the remote state and follow [coordination recovery](azure-coordination.md) before resuming.

Run the preview from a checkout containing the recorded base commit or pass `--path CHECKOUT`. The CLI checks the original file digests against Git blobs, applies the patch in a temporary index and verifies the resulting bytes and changed paths against the preparation report. The preview lists those paths. Regenerate older reports that lack file digests before using them for delivery.

When an active PR exists, inspection also reads its latest iteration and iteration statuses. `observation.iteration_statuses` is null when the latest iteration cannot be tied to the observed source head or the PR/ref changes during the read. Otherwise it reports the iteration, source commit, and status IDs, contexts, and states, including failed, pending and unknown states. Statuses with a missing or mismatched iteration ID are rejected. Fork-source PRs are unsupported and yield no iteration evidence. Older iteration statuses and PR-level statuses are excluded. This evidence binds only the source commit; the target head is not rechecked during status collection. Empty statuses do not mean checks passed: these observations do not establish branch-policy compliance, approval, or merge readiness. Responses with continuation tokens or over 1,000 iterations or statuses stop inspection rather than return incomplete evidence. The observation is a point-in-time read, not a lock on the PR. [Azure iteration API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-request-iterations/list?view=azure-devops-rest-7.1) · [Iteration statuses API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-request-iteration-statuses/list?view=azure-devops-rest-7.1)

Active draft replay and verification require the original rendered title and description, draft state, bot identity, branch pair and exact source commit. Upkeep reads the full PR detail because Azure may truncate the list description. If a reviewer changes the text, the command exits 5 without editing it. Retain the original template and review note alongside the report and patch, and pass the same inputs when verifying. Review any discrepancy with the author before resuming. Completed routine PRs retain their existing history checks.

To verify an existing active bot draft against its retained preparation report and patch, use `azure-preview --verify-active <PR_ID>` with the same target, report and patch arguments. Set `UPKEEP_AZURE_BOT_ID` to the expected PR author and source-push identity GUID and provide a repository-scoped read token through `UPKEEP_AZURE_TOKEN`; the reader may be a different identity.

The command derives the logical source ref, checks the exact active draft and source commit, canonical marker and single parent, verifies all related file digests at the prepared base and source commit, checks the bounded commit-change list for exactly the prepared edits, and independently compares the base and source Git trees along the prepared paths. It hashes each fetched tree from its entries, requires all other entries to match, and requires prepared files to retain their regular file mode with base and source blob IDs matching the verified file bytes. It rechecks the PR and refs after reading evidence. The target may have advanced since preparation, but must remain unchanged during inspection. The receipt includes the verified base and source root tree IDs and applies to the state observed during the read.

Azure commit changes are limited to 1,000 records, including ancestor tree records. The tree proof reads at most 256 directory pairs and 100,000 entries across both sides, with each response capped at 8 MiB; ambiguous, oversized, or unsupported results fail closed. The proof relies on Git SHA-1 object identities. [Azure commit changes API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/commits/get-changes?view=azure-devops-rest-7.1), [Azure trees API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/trees/get?view=azure-devops-rest-7.1)

## Azure Pipelines with Microsoft Entra workload identity federation

Put the target descriptor above in `.upkeep/azure.json` on the protected branch. The container discovers this file in its working directory. Configure a pipeline variable named `UpkeepImage` with the immutable digest of an Upkeep build containing the Azure commands. The example pulls that digest and mounts the settings and preparation artifact read-only. It checks the target repository ID against the pipeline's built-in repository ID. [Manual pipeline example](../examples/azure-pipelines/upkeep.yml)

1. Add the Entra service principal or user-assigned managed identity to the Azure DevOps organization connected to its tenant. Assign Basic access, project membership and Read on the target repository for inspection. [Azure DevOps identity setup](https://learn.microsoft.com/en-us/azure/devops/integrate/get-started/authentication/service-principal-managed-identity?view=azure-devops)
2. In Project settings → Service connections, create a connection of type **Azure DevOps**. Select the identity and name the connection `upkeep-federated`, or change `azureDevOpsServiceConnection` in the example to match. Complete the federated credential setup and authorize the delivery pipeline to use the connection. [Configure the Azure DevOps service connection](https://learn.microsoft.com/en-us/azure/devops/pipelines/library/add-devops-entra-service-connection?view=azure-devops)
3. From a trusted preparation run, use `prepare --delivery-report --output update.patch` and redirect stdout to `prepared.json`. Publish those two files as a restricted pipeline artifact named `upkeep-delivery`. The delivery report carries the full text of changed manifests and lockfiles. Set the example's pipeline resource to a trusted producer in the same repository and select a successful run on manual dispatch. Both pipelines must use protected `main` at the same commit. Before authentication, the consumer checks the checkout and producer revisions, target repository and branch, embedded report, patch digest and approved image reference.
4. The AzureCLI@3 task requests a short-lived Entra access token for Azure DevOps, resource ID `499b84ac-1321-427f-aa17-267ca6975798`. Docker passes it through the environment to Upkeep, which uses HTTPS bearer authentication. Only the runner needs Azure CLI. The container needs the two artifact files and repository settings. [Azure CLI task](https://learn.microsoft.com/en-us/azure/devops/pipelines/tasks/reference/azure-cli-v3?view=azure-pipelines)

Pin the template commit, Upkeep image digest, resolver image and offline seed independently. The original RC1 Azure examples require GHCR. For Docker Hub, use a reviewed provider revision containing the updated checks on both producer and consumer. Accept only the exact lhajoosten/upkeep-bot repository on Docker Hub (use the short name without a registry prefix) or GHCR and a 64-character lowercase SHA-256 digest. Keep the same literal reference throughout a run. A registry change invalidates the artifact handoff.

For a private image, set the manual pipeline parameter `registryConnection` to an authorized read-only Docker Registry service connection. Leave it empty for anonymous pulls. The host pulls the approved digest, schedules logout even on failure, then uses the local image with `--pull=never` inside the federated step. The example uses no build tools and passes no registry credentials to Upkeep. [Private registry setup](monitoring.md#private-container-pulls)

Run the credentialed job from trusted pipeline YAML and settings. Keep access to the pipeline resource and service connection scoped to the authorized pipeline. The sample defaults to inspection. Choose `publish` and enable the target's rollout policy to create a draft PR. Set the protected pipeline variable `UpkeepAzureBotId` to the authenticated Azure DevOps identity GUID for that service connection. This is the ID returned by Azure DevOps connection data, which is separate from the Entra application client ID. Upkeep verifies the identity before writing.

For publication grant the service principal **Read**, **Create branch**, **Contribute** on bot-owned branches and **Contribute to pull requests** for the target repository. Keep the base branch protected. Upkeep sends the verified files in a single commit to the deterministic source branch and creates a draft PR. After an ambiguous write response, Upkeep reads the branch or PR again. If it finds the expected state and verifies ownership, it continues without resending the write. If Azure has not applied the write, rerun the same prepared candidate.

When rerunning an already merged candidate, publication checks the bot-owned PR, the identity that pushed its source commit, its parent and patch marker, the successful merge record and the prepared file digests at the merge commit. For advisory receipts, it also checks the full completed PR detail for the exact verified review description, PR identity, status, source, target and bot ownership. It returns `result: completed` with the PR ID, source head and merge commit, including after source branch deletion or subsequent target commits. This receipt describes that historical merge. If a different update has an active PR on the same source ref, publication verifies its bot ownership, current source head, canonical update marker and distinct parent before returning the historical receipt without writes. Markers are compared after trimming trailing whitespace. Repeated PR IDs, ambiguous or foreign evidence, and abandoned PRs need review. For a freshly prepared candidate whose base or patch differs from an active PR, publication returns `result: deferred`, `reason: changed_candidate` with the current PR ID, source head, previous base and patch marker alongside the new base and patch digest. It checks the current target, bot identity, PR identity, source head, commit parent, marker and last source push; ambiguous, foreign or abandoned state still fails closed. The evidence is a point-in-time observation, not authorization to overwrite the branch or proof of the prior patch contents. Review the existing PR before taking further action. Ordinary publication does not replace or close it. Use the separate refresh procedure below for a reviewed replacement. History exceeding 100 PRs on the same source ref stops reconciliation before writes.

Configure branch control on the federated service connection for the protected pipeline and producer branch. The sample also checks the selected checkout and preparation run are on `refs/heads/main`. Use a project-scoped Azure DevOps identity with the required rights on the intended repository and reserve `refs/heads/upkeep/` for that identity. Keep the image digest and bot identity in protected pipeline configuration. Inspect mode can use a separate read-only identity.

## Refresh a routine group without force push

For **new, non-advisory named groups** on an unchanged target commit, add `"refreshable_groups": true` to an operator-controlled Azure target. Use that same descriptor from first publication through every refresh and replay. The default is off. This setting refuses ungrouped updates, security or runtime reports, templates and review notes so the fixed draft cannot hide required evidence. Existing proposals with the original commit format use the [operator-assisted procedure](#replace-a-verified-draft-explicitly).

```json
{
  "organization": "example",
  "project_id": "00000000-0000-4000-8000-000000000001",
  "repository_id": "00000000-0000-4000-8000-000000000002",
  "branch": "main",
  "refreshable_groups": true,
  "rollout": {"mode": "publish", "groups": ["tools"]}
}
```

The title and description identify the group and point reviewers to the complete Files diff and latest source commit. The `commit_message` in the preview includes the update count, target commit, patch SHA-256 and SHA-256 of the parsed preparation report serialized as compact JSON by this CLI. Preserve the trusted reports, patches, receipts and CLI version. Compare the preview marker directly with the commit. Hashing the pretty-printed JSON file can give a different result.

1. Prepare and validate the entire group. If rules overlap or resolution fails, skip this group without modifying the PR. Continue independent groups with their own evidence. Use `azure-preview` and `azure-publish` for the first candidate. Save the returned PR ID and source head in trusted storage.
2. On changed membership or versions, prepare the complete replacement against the same target commit. Check the original PR ID and exact head against the trusted receipt. Keep the PR in draft. Ordinary publication continues to defer changed candidates.
3. Use the existing runner identity and target bindings for the explicit replacement. For example, with `old` and `next` pointing to separate evidence directories, run the following in a protected job.

```bash
prior=(--report "$old/prepared.json" --patch "$old/update.patch")
candidate=(--report "$next/prepared.json" --patch "$next/update.patch")
upkeep azure-preview --target group-target.json "${prior[@]}" \
  --verify-active "$pr_id" > "$next/active.json"
test "$(jq -r .source_head "$next/active.json")" = "$trusted_head" || exit 1
upkeep azure-refresh --target group-target.json --pull-request-id "$pr_id" \
  --expected-head "$trusted_head" --prior-report "$old/prepared.json" \
  --prior-patch "$old/update.patch" "${candidate[@]}" > "$next/refresh.json"
```

Upkeep checks the single-parent history against Azure's bot-owned pushes, verifies the old tree and stages a child of the exact old head. Files dropped by the new group are restored from verified target bytes. The parent-relative edits and the complete proposed tree against the target must match before the existing PR source advances by conditional fast-forward. There is no PR metadata write and no new PR. A title or description edit, stale ref, fork, conflict, abandonment, incomplete push history or altered commit stops verification.

After promotion, RC4 rechecks the staging, source and target refs and reads both the PR list and its detail. Azure can truncate list descriptions, so Upkeep checks the complete description on the detail response. A queued merge evaluation or the exact prior source head can trigger up to five read attempts. The operation only succeeds when both reads confirm the promoted head and successful merge evaluation.

Keep the staging ref. On an uncertain result, retry the same `azure-refresh` invocation with the same prior inputs and expected head after Azure settles. A verified retry returns `unchanged`. After success, retain the returned `source_head` as the next trusted head. Require fresh CI and review on that commit. Missing or stale iteration statuses do not prove success. PR metadata, merge simulation and refs can change independently, so inspect the latest draft after any post-write failure. This mode stops at 32 source commits including the initial proposal. It rejects a changed target base or missing history. Pause for operator review in those cases. Never grant broad force permissions as a workaround.

## Replace a verified draft explicitly

With `refreshable_groups` omitted or false, `azure-refresh` is an opt-in, operator-assisted command for an **existing draft**. It supports changed group membership, updated versions and freshly prepared bases. Use a protected runner, the same authorized target and bot as publication, and only trusted reports and patches from successful preparation runs. Retain the old evidence and the exact `source_head` from its `azure-preview --verify-active` receipt. Never substitute a newly observed head to bypass a mismatch. Keep ordinary scheduled jobs on `azure-publish` or `azure-run`, which still defer changed candidates.

1. Pause other publishers for this source. Verify the old draft, prepare the new candidate against the current target, then run `azure-preview` with the new evidence. Check the same logical source, new membership, versions and every changed file. A failed resolver or overlapping group rule must be resolved before proceeding.
2. Keep the PR in draft. Review any manual edits with the author. The operator must explicitly align its title and description with the replacement preview. Upkeep never edits that text. While the change is pending, the preview describes the requested replacement, so withhold review until the returned commit and CI evidence have been checked. Restore the original text if the attempt is cancelled with the old head still active.
3. Run the command with the new evidence and the retained prior evidence. Use the same template and review note as the new preview, if applicable. Only the replacement needs to fit the Azure text limit. Verification of the old candidate uses its retained report and patch without rendering its previous template.

```sh
upkeep azure-refresh --target azure-target.json --pull-request-id 17 \
  --expected-head "$VERIFIED_SOURCE_HEAD" \
  --prior-report prior.json --prior-patch prior.patch \
  --report prepared.json --patch update.patch
```

The command requires the verified bot draft, a successful Azure merge simulation against the current target, the exact old source and the expected new text. It checks the prior tree, stages the complete new delta on a deterministic bot-owned `refs/heads/upkeep/staging/` ref, then verifies that tree before moving the existing PR source with a conditional [Azure ref update](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/refs/update-refs?view=azure-devops-rest-7.1). Removed members revert to the target version. Each replacement has the prepared base as its sole parent. This is a **non-fast-forward** operation requiring Force push on that specific bot-owned PR branch. Do not grant it on the target, coordination or staging refs. Leave refresh disabled if the permission cannot be scoped safely. It creates no PR and consumes no new active slot.

Azure cannot atomically lock PR metadata and both refs together. A concurrent change can invalidate a result even after the conditional ref update. Inspect the active PR and both refs after any failure. Retain the staging ref and retry the **identical** command once Azure has settled. A confirmed replacement reports `refreshed`. Recovery of an already applied update reports `unchanged` after rechecking the staged commit, full draft and source push from the expected old head. A different head, abandonment, changed metadata, conflict, failed ownership check or missing push evidence requires investigation. Never reset a branch to force recovery. Check `iteration_statuses` for the replacement commit and require fresh policy checks and review. A null result or empty status list proves no CI success.

Local verification uses `python3 -B scripts/check-azure-active-receipt.py target/debug/upkeep` after building the CLI. This loopback test does not establish hosted permissions, provider consistency timing or whether a particular Azure installation exposes the required push evidence for ref updates.

## Opt in to writes by target and scope

A new or existing target descriptor without a `rollout` section is report-only. Add this field to its reviewed `.upkeep/azure.json` to allow a pilot for the named npm group.

```json
"rollout": {
  "mode": "publish",
  "ecosystems": ["npm"],
  "groups": ["frontend-tools"]
}
```

Omit `groups` to include individual updates and all groups. Omit `ecosystems` to include npm, Python and explicitly supplied [Dockerfile runtime evidence](dockerfile.md). Use `dockerfile` for a runtime-only scope. An empty list matches nothing. When both lists are supplied, the group and every member's ecosystem must match. Set `mode` to `report_only` to pause publication for this target. Preview retains the draft fields and source ref when the policy changes.

A scope-deferred publish returns exit 0, `result: deferred` and a reason of `report_only`, `group_excluded` or `ecosystem_excluded`. It validates the prepared evidence locally and makes no Azure request. Explicit `azure-preview --inspect` still reads remote state.

Set `rollout.max_active_prs` to a number from 0 to 100 to cap active bot-owned Upkeep PRs against this target. Capacity deferral returns `reason: max_active_prs` after Azure reads and coordination writes. Zero pauses new PRs; retries of existing active and verified completed candidates remain available. Initialize and protect the required ref and ensure all publishers participate before relying on the limit; see [Azure coordination](azure-coordination.md).

Existing write-enabled callers must opt in and supply both `UPKEEP_AZURE_REPOSITORY_ID` and `UPKEEP_AZURE_TARGET_REF` (for example `refs/heads/main`) from trusted runner configuration. The sample passes the build's repository GUID and ref. Write permission, resource-scoped federation, and branch protection still belong to Azure DevOps.


### Fixed run of prepared candidates

`upkeep azure-run --run run.json` validates and previews a bounded set of independently prepared candidates without remote writes. The runner supplies an operator-owned JSON manifest with `target`, `target_sha256`, `path`, `creation_budget` (0–100), and up to 100 `candidates`. Each candidate has `report`, `report_sha256`, `patch`, and `patch_sha256`; digests are lowercase SHA-256 of the exact file bytes, and paths are resolved from the CLI working directory. The target descriptor is also bound to its digest. Prepare and verify each patch first; this command does not perform monitoring, planning, or scheduling. A scheduler can invoke it after those steps and must retain the exact manifest, target and evidence for retries.

By default, candidates are sorted by report digest and share one budget. The first `creation_budget` candidates reserve the slots, whether already active, ineligible, or deferred by capacity. Others report `creation_budget` as the reason. Duplicate report digests and duplicate logical source identities are rejected. Total staged target, report and patch bytes are limited to 64 MiB. Reordering the manifest does not change selection. A changed manifest, budget, target or evidence is a new run, not a retry; do not substitute one after an uncertain outcome. Run manifests and their referenced files must be protected from concurrent modification and retained unchanged for retries. The command snapshots the target and evidence into a private temporary directory and preflights all candidates before any publication. A later delivery error stops the run; retry the same manifest to reconcile the selected candidates, or follow the coordination recovery procedure if the coordination ref is held.

Set `"security_first": true` in the trusted run manifest at creation time to put advisory remediations first. The summary records `security_first` and each candidate's `remediation` flag. The same check drives the default PR title. At least one rescan must match the package, lockfile, baseline and target, with a nonempty cleared set disjoint from remaining IDs. A mixed group consumes one slot. Both classes retain digest ordering internally and share the same creation and active limits. Switching priorities constitutes a new run. Keep the original manifest for retries. Upgrade the consumer before enabling this field because older versions reject it.

Add `--publish` to request delivery, subject to the existing target rollout scopes and runner authorization. Publication requires `rollout.max_active_prs` and its protected coordination ref; all writers for that target must participate. The per-run bound reserves candidate slots rather than counting observed creations, and overlapping invocations of the same immutable run therefore cannot select additional candidates. Other independently configured runs are governed by the target active-PR cap, not this run's budget. Zero budget and the default report-only mode perform no remote writes. The JSON summary includes the budget, each selection and delivery preview/result; after a delivery error it identifies the failed candidate and later untouched candidates and exits nonzero. The individual-candidate pipeline remains available. The fixed-run pipeline consumes a manifest from a trusted preparation run.

### Scheduled fixed-run handoff

The fixed-run caller subscribes to successful protected-main runs of a separately managed preparation pipeline. That producer owns the schedule. Automatic invocations default to offline `report_only`. Publication requires an explicit manual dispatch with `publish`. Pin the provider repository to an exact reviewed commit containing both the template and entrypoint, set the target GUID, and authorize both pipeline resources. Configure the producer in the same Azure Repos repository on protected `main`. Restrict its definition, artifact access and queue permissions, and publish the `upkeep-run` artifact only after all preparation gates succeed. When dispatching publication manually, select a successful producer run at the same commit as the consumer. Pipeline resource metadata establishes the producer branch and commit. Azure administrators control which repository and definition can supply that artifact. [Fixed-run caller](../examples/azure-pipelines/run.yml) · [Azure pipeline resources](https://learn.microsoft.com/en-us/azure/devops/pipelines/process/resources?view=azure-devops)

A trusted local producer can prepare ordinary proposals from a complete plan using [`azure-prepare-run`](preparation.md#prepare-a-fixed-azure-run). The scheduled Azure example uses the same producer. Supply `/workspace/.upkeep/azure.json` as `target`, `/workspace` as `path`, the SHA-256 digest of the target descriptor, the desired creation budget, and one pair of direct `/evidence/<filename>` report and patch paths and exact SHA-256 digests per candidate. Each report must embed its changed file content and have `base_revision` equal to the producer commit. Restrict the artifact to regular files and retain it unchanged with the producer run. Limit control of the producer and artifact to trusted maintainers. Re-run the same selected producer run and budget to reconcile a partial publication. Investigate any held coordination ref before retrying. The delivery pipeline checks the checkout, producer branch and revision, target GUID, paths and report revisions before running. The CLI verifies the digests and all candidates before writes.

The delivery container uses the host runner’s non-root UID and GID to read the checkout and artifact. The runner can keep preparation evidence owner-readable.

Set protected `UpkeepImage` to an approved `lhajoosten/upkeep-bot@sha256:…` or `ghcr.io/lhajoosten/upkeep-bot@sha256:…` containing `azure-run`, and set `UpkeepAzureBotId` for publication. When the image is private, set `registryConnection` in the protected caller to an authorized Docker registry service connection with narrowly scoped GHCR pull access. The scheduled producer and consumer each accept this parameter. Their optional logins run on the host before the pull and both schedule logout even after failure. Preview runs with Docker networking disabled and without Azure credentials. Explicit publication injects a short-lived token from the federated Azure DevOps service connection. Authorize that connection for this pipeline and protected branch. The pipeline publishes runtime and summary evidence after the run begins, including a CLI partial summary after candidate failure. A cancellation, checkout, download or initial setup failure may prevent evidence publication. Hosted Azure template resolution, resource triggers, federation and artifact behavior still require rehearsal. [Docker registry login](https://learn.microsoft.com/en-us/azure/devops/pipelines/tasks/reference/docker-v2?view=azure-pipelines) · [Entra workload identity](https://learn.microsoft.com/en-us/azure/devops/pipelines/library/add-devops-entra-service-connection?view=azure-devops)

A concrete scheduled producer is available in [prepare.yml](../examples/azure-pipelines/prepare.yml); its protected cache ownership, digest inputs and failure behavior are described in [preparation](preparation.md#scheduled-azure-producer). It supplies the `upkeep-run` artifact to the delivery consumer.
