# Report-only monitoring

Run one check against a repository using the same command as Azure Pipelines.

```sh
upkeep monitor --path . --target my-team/payments > /tmp/upkeep-summary.json
```

Use a path outside the checkout for the output artifact in automation. The target is a label supplied by the caller. Upkeep reads `upkeep.yaml` at the scan root, inventories enabled projects, and evaluates registry releases under their package and group policies. The monitor has no publication operation. It can run concurrently against a read-only checkout. Each run evaluates at most 64 distinct ecosystem/package pairs by default. Set `--max-registry-packages` to a value between 1 and 256. A package declared by several projects consumes one lookup. Reaching the budget leaves any unexamined package visible with a diagnostic.

| Summary status | Meaning | Exit |
| --- | --- | --- |
| `no_updates` | Coverage completed and policy evaluation found no candidate releases under the selected filters. | 0 |
| `updates_available` | Coverage completed and at least one candidate was found. The proposal count reflects the configured action. | 0 |
| `partial` | Some inputs or lookups were incomplete. The plan retains usable entries and identifies the gaps. | 4 |
| `failed` | The command could not produce a plan. Inspect the exit code and stderr. | Failure code |

A successful or partial summary includes the plan, input digests, evaluated timestamp, excluded ecosystems and counts of manifests, lockfiles, candidates and proposals. An empty checkout and one with disabled ecosystems can both produce a healthy zero-candidate run. Missing lockfile coverage makes a monitoring run partial, including when an exact declaration provides enough information for an ordinary plan. Use `--stdin --as-of <instant>` with recorded registry metadata to repeat a decision. With `--trivy-report <file>`, the run considers direct releases and [supported transitive npm releases](advisories.md#resolve-an-npm-transitive-advisory) listed as fixes in that scanner report.

## Azure Pipelines

### Private container pulls

A public GitHub repository can have a private GHCR package. An anonymous pull can return `unauthorized` and leave `stage: pull` in the failed monitoring summary. For private images, configure a Docker Registry service connection for `https://ghcr.io` with package read access only. Restrict its use to the trusted pipeline and protected branches. The GitHub App connection for fetching templates is separate.

Pin a provider revision containing the optional `registryServiceConnection` parameter before adding it alongside `repositoryId` in the caller. The example caller pins a compatible template and leaves the connection commented out.

```yaml
    parameters:
      repositoryId: '00000000-0000-0000-0000-000000000000'
      registryServiceConnection: upkeep-ghcr-read
```

Replace the placeholder GUID and connection name. Azure performs Docker login on the hosted agent and schedules logout even on failure. The container receives no Docker config or registry credential. Omit the parameter for anonymous pulls. A login failure occurs before the report starts, so inspect the Docker task log in that case.

### Schedule and permissions

Copy the [caller](../examples/azure-pipelines/monitor.yml) into the target Azure Repos repository, replace the example repository ID with the target GUID, and authorize its GitHub App service connection for this pipeline only. Scope the Azure Pipelines GitHub App installation to the provider repository. The pipeline uses that connection to read the template; the App requests broader permissions, including write access. [Microsoft GitHub App permissions](https://learn.microsoft.com/en-us/azure/devops/pipelines/repos/github?view=azure-devops#github-app-permissions) The caller pins the protected provider landing commit and uses a root-qualified template path. Select the target branch and schedule in the caller. Review and rehearse a new provider pin before updating it. Hosted Azure template resolution, service connection and authorization have not yet been verified. [Azure Pipelines template repositories](https://learn.microsoft.com/en-us/azure/devops/pipelines/process/templates?view=azure-devops)

Set the protected pipeline variable `UpkeepImage` to a full `ghcr.io/lhajoosten/upkeep-bot@sha256:…` or `lhajoosten/upkeep-bot@sha256:…` reference for an approved image that contains `upkeep monitor`. The example caller still pins the historical GHCR-only GitHub template. Before using Docker Hub, pin a reviewed GitHub commit with the updated template and use the matching completion consumer. Changing the CLI image alone cannot update the template. The job needs pull access to that image. The runner checks out the repository using its build identity, checks the repository ID and commit, then mounts the checkout read-only into the container. The container receives no Azure token. The separate write-enabled delivery pipeline uses an Entra workload identity service connection. [Azure delivery setup](azure-delivery.md)

After checkout succeeds and the monitoring step starts, the job publishes `upkeep-monitor-<job attempt>` for completed and failed monitoring attempts. A checkout failure occurs before the monitoring step and produces no summary or monitoring artifact. Read `summary.json` for the result and `runtime.json` for the exact repository, branch, revision and image after preflight succeeds. Registry metadata is fetched at run time. An exact historical replay also requires retaining the corresponding catalog. The image runs without Git, so use the verified revision in `runtime.json` when its embedded plan has no Git revision. Restore a known template commit and image digest together to roll back. A job canceled before artifact publication may have no artifact.

To rehearse the consumer and provider locally, build the image, then run `bash scripts/rehearse-monitor.sh <image>` with Bash, Git, Docker, jq and yq. The rehearsal validates the caller's repository, alias, pinned commit, path and parameter, extracts the pinned template, and checks that it matches the current provider template. It validates the provider's parameter and Azure environment mappings, then executes its Bash step with the local image substituted for the registry pull. It checks result artifacts, target and revision guards, repeat runs and repository cleanliness. The pinned commit must be available locally; CI fetches full history so it remains available after a squash merge. This local rehearsal does not verify hosted Azure behavior.

### Consume a completed monitoring run

Install [monitor-consumer.yml](../examples/azure-pipelines/monitor-consumer.yml) as a second pipeline in the same Azure Repos repository on protected `main`. Set its pipeline resource `source` to the trusted monitor definition name and give the consumer permission to read that pipeline and its artifacts. Protect both definitions, restrict who can queue them and set the same protected `UpkeepImage` digest on both. Azure supplies the run ID, source branch and commit from the selected pipeline resource. The producer owns the schedule. The consumer runs on successful producer completion or when an operator selects a run manually. [Azure pipeline completion triggers](https://learn.microsoft.com/en-us/azure/devops/pipelines/process/pipeline-triggers?view=azure-devops)

The consumer needs **View builds** for the selected producer in the same project. Its dedicated verification step maps `System.AccessToken` only for two read-only requests to the [build timeline](https://learn.microsoft.com/en-us/rest/api/azure/devops/build/timeline/get?view=azure-devops-rest-7.1) and the [build record](https://learn.microsoft.com/en-us/rest/api/azure/devops/build/builds/get?view=azure-devops-rest-7.1). The example requires a collection URI of `https://dev.azure.com/ORGANIZATION/`. It validates the organization, project and run identifiers, refuses redirects and stops on missing or ambiguous responses. Keep job authorization scoped to the current project. No publication identity is required.

The selected build must have completed successfully for the expected pipeline, repository, protected branch and revision. The pinned monitor template has one job, `UpkeepMonitor.__default`. The timeline must show that job completed successfully and its attempt number must match the highest numbered downloaded report. A failed checkout or registry login on retry therefore blocks reuse of an earlier success even if the retry published nothing. Verification describes the run at the time of the checks. Rerun the consumer after another producer retry.

The separate artifact step receives the verified attempt number without the token. It checks summary and runtime files without checking out source, compiling a binary or pulling an image. Missing, linked or oversized files (over 16 MiB each) fail verification. The repository, protected branch, source revision and approved image must match. Only complete report-only summaries with matching candidate and proposal counts pass.

The `monitor-receipt-<consumer job attempt>` artifact records the producer run and attempt, source, image, counts and both input SHA-256 digests. Replaying a selected run at the same commit produces the same receipt. The digests identify the bytes observed by the consumer. Trust in their origin depends on Azure pipeline and artifact permissions. For a failed producer inspect its own diagnostics. For a stale selection rerun monitoring at the current revision. Preserve registry recordings separately to reproduce the original decision.

A monitoring receipt grants no authority to open drafts or send notifications. To prepare and deliver updates, configure the [scheduled preparation and fixed-run delivery pair](azure-delivery.md#fixed-run-of-prepared-candidates) with its separate protected inputs. These consumers reuse approved images without a source build or compiler cache.

The local monitoring replay also exercises this completion consumer with real producer output and simulated Azure build and timeline responses, including failed retries without artifacts, redirects, invalid summaries and mismatched resource metadata. It tests the manual delivery preflight and checks optional login and logout wiring. Hosted scheduling and artifact transfer have been exercised with source-built fixtures. Hosted verification of these exact templates, authenticated GHCR pulls and federated delivery remains outstanding under [#27](https://github.com/lhajoosten/upkeep-bot/issues/27).

## Replay a recorded decision offline

Use the same checkout, configuration, image, target, and registry catalog. Preserve any advisory report and flags used for the original invocation. The catalog is a JSON object keyed by `npm` or `pypi`, then by package name. Each value is that package's registry metadata response. For a pipeline run with the default flags, use the recorded clock as follows.

```sh
image=$(jq -er '.image' runtime.json)
target=$(jq -er '.repository' runtime.json)
at=$(jq -er '.evaluated_at' summary.json)
docker run --rm -i --network=none --read-only --cap-drop ALL \
  --security-opt no-new-privileges \
  --mount "type=bind,src=$CHECKOUT,dst=/workspace,readonly" \
  "$image" monitor --path /workspace --target "$target" --stdin --as-of "$at" \
  < catalog.json > replay.json
cmp summary.json replay.json
```

Here `CHECKOUT` is the absolute path to the checkout at the revision in `runtime.json`. A byte comparison also checks policy decisions, inventory digests and coverage diagnostics. Keep registry recordings at run time if historical replay is required. Fetching the same packages later can return different metadata.
