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

The output includes the expected base commit, verified patch digest, REST endpoint and proposed draft fields. The branch name is derived from the organization, project ID, repository ID, base branch and logical update identity. Group membership and target versions can change while retaining the same source branch. Preview checks that the description fits the Azure limit of 4,000 UTF-16 code units. For a large update group, pass a shorter PR template with `--template` or split the group before publishing. The report describes local intent. Select remote inspection to check the current branch pair. [Azure Repos create pull request API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests/create?view=azure-devops-rest-7.1)

Add `--inspect` to read the target and source refs and look for an active PR for that exact branch pair. Supply a repository-scoped read token from the runner through `UPKEEP_AZURE_TOKEN`. The adapter calls the fixed Azure DevOps HTTPS origin, disables redirects and applies time and response-size limits. A moved base requires preparation against the new revision. An observed PR or source branch still requires ownership verification before publication.

Run the preview from a checkout containing the recorded base commit or pass `--path CHECKOUT`. The CLI checks the original file digests against Git blobs, applies the patch in a temporary index and verifies the resulting bytes and changed paths against the preparation report. The preview lists those paths. Regenerate older reports that lack file digests before using them for delivery.

When an active PR exists, inspection also reads its latest iteration and iteration statuses. `observation.iteration_statuses` is null when the latest iteration cannot be tied to the observed source head or the PR/ref changes during the read. Otherwise it reports the iteration, source commit, and status IDs, contexts, and states, including failed, pending and unknown states. Statuses with a missing or mismatched iteration ID are rejected. Fork-source PRs are unsupported and yield no iteration evidence. Older iteration statuses and PR-level statuses are excluded. This evidence binds only the source commit; the target head is not rechecked during status collection. Empty statuses do not mean checks passed: these observations do not establish branch-policy compliance, approval, or merge readiness. Responses with continuation tokens or over 1,000 iterations or statuses stop inspection rather than return incomplete evidence. The observation is a point-in-time read, not a lock on the PR. [Azure iteration API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-request-iterations/list?view=azure-devops-rest-7.1) · [Iteration statuses API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-request-iteration-statuses/list?view=azure-devops-rest-7.1)

## Azure Pipelines with Microsoft Entra workload identity federation

Put the target descriptor above in `.upkeep/azure.json` on the protected branch. The container discovers this file in its working directory. Configure a pipeline variable named `UpkeepImage` with the immutable digest of an Upkeep build containing the Azure commands. The example pulls that digest and mounts the settings and preparation artifact read-only. It checks the target repository ID against the pipeline's built-in repository ID. [Manual pipeline example](../examples/azure-pipelines/upkeep.yml)

1. Add the Entra service principal or user-assigned managed identity to the Azure DevOps organization connected to its tenant. Assign Basic access, project membership and Read on the target repository for inspection. [Azure DevOps identity setup](https://learn.microsoft.com/en-us/azure/devops/integrate/get-started/authentication/service-principal-managed-identity?view=azure-devops)
2. In Project settings → Service connections, create a connection of type **Azure DevOps**. Select the identity and name the connection `upkeep-federated`, or change `azureDevOpsServiceConnection` in the example to match. Complete the federated credential setup and authorize the delivery pipeline to use the connection. [Configure the Azure DevOps service connection](https://learn.microsoft.com/en-us/azure/devops/pipelines/library/add-devops-entra-service-connection?view=azure-devops)
3. From a trusted preparation run, use `prepare --delivery-report --output update.patch` and redirect stdout to `prepared.json`. Publish those two files as a restricted pipeline artifact named `upkeep-delivery`. The delivery report carries the full text of changed manifests and lockfiles. Set the example's pipeline resource to that producer and select the intended run on manual dispatch.
4. The AzureCLI@3 task requests a short-lived Entra access token for Azure DevOps, resource ID `499b84ac-1321-427f-aa17-267ca6975798`. Docker passes it through the environment to Upkeep, which uses HTTPS bearer authentication. Only the runner needs Azure CLI. The container needs the two artifact files and repository settings. [Azure CLI task](https://learn.microsoft.com/en-us/azure/devops/pipelines/tasks/reference/azure-cli-v3?view=azure-pipelines)

Run the credentialed job from trusted pipeline YAML and settings. Keep access to the pipeline resource and service connection scoped to the authorized pipeline. The sample defaults to inspection. Choose `publish` and enable the target's rollout policy to create a draft PR. Set the protected pipeline variable `UpkeepAzureBotId` to the authenticated Azure DevOps identity GUID for that service connection. This is the ID returned by Azure DevOps connection data, which is separate from the Entra application client ID. Upkeep verifies the identity before writing.

For publication grant the service principal **Read**, **Create branch**, **Contribute** on bot-owned branches and **Contribute to pull requests** for the target repository. Keep the base branch protected. Upkeep sends the verified files in a single commit to the deterministic source branch and creates a draft PR. After an ambiguous write response, Upkeep reads the branch or PR again. If it finds the expected state and verifies ownership, it continues without resending the write. If Azure has not applied the write, rerun the same prepared candidate.

When rerunning an already merged candidate, publication checks the bot-owned PR, the identity that pushed its source commit, its parent and patch marker, the successful merge record and the prepared file digests at the merge commit. For advisory receipts, it also checks the full completed PR detail for the exact verified review description, PR identity, status, source, target and bot ownership. It returns `result: completed` with the PR ID, source head and merge commit, including after source branch deletion or subsequent target commits. This receipt describes that historical merge. If a different update has an active PR on the same source ref, publication verifies its bot ownership, current source head, canonical update marker and distinct parent before returning the historical receipt without writes. Markers are compared after trimming trailing whitespace. Repeated PR IDs, ambiguous or foreign evidence, and abandoned PRs need review. For a freshly prepared candidate whose base or patch differs from an active PR, publication returns `result: deferred`, `reason: changed_candidate` with the current PR ID, source head, previous base and patch marker alongside the new base and patch digest. It checks the current target, bot identity, PR identity, source head, commit parent, marker and last source push; ambiguous, foreign or abandoned state still fails closed. The evidence is a point-in-time observation, not authorization to overwrite the branch or proof of the prior patch contents. Review the existing PR before taking further action. Upkeep does not yet replace or close it. History exceeding 100 PRs on the same source ref stops reconciliation before writes.

Configure branch control on the federated service connection for the protected pipeline and producer branch. The sample also checks the selected checkout and preparation run are on `refs/heads/main`. Use a project-scoped Azure DevOps identity with the required rights on the intended repository and reserve `refs/heads/upkeep/` for that identity. Keep the image digest and bot identity in protected pipeline configuration. Inspect mode can use a separate read-only identity.

## Opt in to writes by target and scope

A new or existing target descriptor without a `rollout` section is report-only. Add this field to its reviewed `.upkeep/azure.json` to allow a pilot for the named npm group.

```json
"rollout": {
  "mode": "publish",
  "ecosystems": ["npm"],
  "groups": ["frontend-tools"]
}
```

Omit `groups` to include individual updates and all groups. Omit `ecosystems` to include npm and Python. An empty list matches nothing. When both lists are supplied, the group and every member's ecosystem must match. Set `mode` to `report_only` to pause publication for this target. Preview retains the draft fields and source ref when the policy changes.

A scope-deferred publish returns exit 0, `result: deferred` and a reason of `report_only`, `group_excluded` or `ecosystem_excluded`. It validates the prepared evidence locally and makes no Azure request. Explicit `azure-preview --inspect` still reads remote state.

Set `rollout.max_active_prs` to a number from 0 to 100 to cap active bot-owned Upkeep PRs against this target. Capacity deferral returns `reason: max_active_prs` after Azure reads and coordination writes. Zero pauses new PRs; retries of existing active and verified completed candidates remain available. Initialize and protect the required ref and ensure all publishers participate before relying on the limit; see [Azure coordination](azure-coordination.md).

Existing write-enabled callers must opt in and supply both `UPKEEP_AZURE_REPOSITORY_ID` and `UPKEEP_AZURE_TARGET_REF` (for example `refs/heads/main`) from trusted runner configuration. The sample passes the build's repository GUID and ref. Write permission, resource-scoped federation, and branch protection still belong to Azure DevOps.


### Fixed run of prepared candidates

`upkeep azure-run --run run.json` validates and previews a bounded set of independently prepared candidates without remote writes. The runner supplies an operator-owned JSON manifest with `target`, `target_sha256`, `path`, `creation_budget` (0–100), and up to 100 `candidates`. Each candidate has `report`, `report_sha256`, `patch`, and `patch_sha256`; digests are lowercase SHA-256 of the exact file bytes, and paths are resolved from the CLI working directory. The target descriptor is also bound to its digest. Prepare and verify each patch first; this command does not perform monitoring, planning, or scheduling. A scheduler can invoke it after those steps and must retain the exact manifest, target and evidence for retries.

Candidates are sorted by report digest; the first `creation_budget` candidates reserve the slots, whether already active, ineligible, or deferred by capacity. Others report `creation_budget` as the reason. Security candidates share this ordering; no security priority is configured. Duplicate report digests and duplicate logical source identities are rejected. Total staged target, report and patch bytes are limited to 64 MiB. Reordering the manifest does not change selection. A changed manifest, budget, target or evidence is a new run, not a retry; do not substitute one after an uncertain outcome. Run manifests and their referenced files must be protected from concurrent modification and retained unchanged for retries. The command snapshots the target and evidence into a private temporary directory and preflights all candidates before any publication. A later delivery error stops the run; retry the same manifest to reconcile the selected candidates, or follow the coordination recovery procedure if the coordination ref is held.

Add `--publish` to request delivery, subject to the existing target rollout scopes and runner authorization. Publication requires `rollout.max_active_prs` and its protected coordination ref; all writers for that target must participate. The per-run bound reserves candidate slots rather than counting observed creations, and overlapping invocations of the same immutable run therefore cannot select additional candidates. Other independently configured runs are governed by the target active-PR cap, not this run's budget. Zero budget and the default report-only mode perform no remote writes. The JSON summary includes the budget, each selection and delivery preview/result; after a delivery error it identifies the failed candidate and later untouched candidates and exits nonzero. The existing pipeline remains a report/individual-publication workflow; orchestration of candidate preparation and this run manifest is future work.
