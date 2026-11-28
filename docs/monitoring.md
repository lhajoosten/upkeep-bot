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

A successful or partial summary includes the plan, input digests, evaluated timestamp, excluded ecosystems and counts of manifests, lockfiles, candidates and proposals. An empty checkout and one with disabled ecosystems can both produce a healthy zero-candidate run. Missing lockfile coverage makes a monitoring run partial, including when an exact declaration provides enough information for an ordinary plan. Use `--stdin --as-of <instant>` with recorded registry metadata to repeat a decision. With `--trivy-report <file>`, the run considers direct registry releases listed as fixes in that scanner report.

## Azure Pipelines

The provider [job template](../examples/azure-pipelines/templates/monitor.yml) is available for review and local rehearsal. A consumer example and hosted adoption are pending: after the provider lands on a protected ref, pin the actual landing commit in the consumer and verify the complete Azure pipeline. The local rehearsal does not verify Azure template resolution, service connection, or hosted authorization. [Azure Pipelines template repositories](https://learn.microsoft.com/en-us/azure/devops/pipelines/process/templates?view=azure-devops)

Set the protected pipeline variable `UpkeepImage` to the full `ghcr.io/lhajoosten/upkeep-bot@sha256:…` reference for an approved image that contains `upkeep monitor`. The job needs pull access to that image. The runner checks out the repository using its build identity, checks the repository ID and commit, then mounts the checkout read-only into the container. The container receives no Azure token. The separate write-enabled delivery pipeline uses an Entra workload identity service connection. [Azure delivery setup](azure-delivery.md)

After checkout succeeds and the monitoring step starts, the job publishes `upkeep-monitor-<job attempt>` for completed and failed monitoring attempts. A checkout failure occurs before the monitoring step and produces no summary or monitoring artifact. Read `summary.json` for the result and `runtime.json` for the exact repository, branch, revision and image after preflight succeeds. Registry metadata is fetched at run time. An exact historical replay also requires retaining the corresponding catalog. The image runs without Git, so use the verified revision in `runtime.json` when its embedded plan has no Git revision. Restore a known template commit and image digest together to roll back. A job canceled before artifact publication may have no artifact.

To rehearse the provider job locally, build the image, then run `bash scripts/rehearse-monitor.sh <image>` with Bash, Git, Docker, jq and yq. The rehearsal validates the current provider template's parameter and Azure environment mappings, then executes its Bash step, substituting the local image for the registry pull. It checks result artifacts, target and revision guards, repeat runs and repository cleanliness. It does not validate an Azure caller or require provider commit history.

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
