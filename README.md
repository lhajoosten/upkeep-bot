# Upkeep Bot

![Upkeep turns Cargo, npm and Python manifests into dependency update proposals.](docs/assets/upkeep-header.webp)

Upkeep compares dependency declarations with locked versions and plans updates under your repository policy. Review the plan, prepare a patch in isolation, then decide whether to open a draft. Scanning and inventory run offline without package scripts or credentials.

[Configuration](docs/configuration.md) · [Preparation](docs/preparation.md) · [Operational readiness](docs/operational-readiness.md) · [Security](SECURITY.md)

[Release workflow (Rolling Release v2.1.1)](docs/releasing.md) | [Docker Hub versions](https://hub.docker.com/r/lhajoosten/upkeep-bot/tags) | [Source releases](https://source.tanstack.com/@lhajoosten/upkeep-bot/releases)

## Try the Linux amd64 release candidate

[Upkeep v1.0.0-rc.4](https://source.tanstack.com/@lhajoosten/upkeep-bot/releases/tag/v1.0.0-rc.4) comes from `a43b8c638b30c6c79ff23595d48ed885f14e4ba6`. [v0.13.1](https://source.tanstack.com/@lhajoosten/upkeep-bot/releases/tag/v0.13.1) remains stable. Keep your stable pin unless you intend to test RC4.

Run from a checkout with npm or Python declarations. Expect `upkeep 1.0.0-rc.4` followed by a JSON report.

```sh
image=lhajoosten/upkeep-bot@sha256:c43d850927128732189b84c3cf00dff59fd1d6f049e2d4f13504d031ea2db576
docker pull "$image"
docker run --rm --network none "$image" --version
docker run --rm --network none --read-only --cap-drop ALL \
  --mount "type=bind,src=$PWD,dst=/workspace,readonly" "$image" scan --format json
```

[Architecture diagram](docs/architecture-diagram.md).

## Copy a report-only integration

These inactive RC4 examples use `lhajoosten/upkeep-bot@sha256:c43d850927128732189b84c3cf00dff59fd1d6f049e2d4f13504d031ea2db576` or its verified executable. They run `upkeep scan --format json` without provider credentials. Expect npm and Python declarations and diagnostics. Exit 4 signals partial coverage. Scan output cannot authorize updates.

| File and destination | Required inputs and minimum access | Optional settings |
| --- | --- | --- |
| [Source PR scan](examples/source/upkeep-scan.ts) → `.source/workflows/` | Stage `.source/tools/upkeep` at SHA-256 `00fb06fdcda51b3ba67c8c5bfe61dc459cd32006f1398a21024f1d9eb100c4ec` using the [setup instructions](docs/source-delivery.md#source-ci-examples). Native checkout only. | Adjust the base branch filter. No registry egress or cache. |
| [Source manual monitor](examples/source/upkeep-plan.ts) → `.source/workflows/` | Same binary. Set the repository constant and protected default ref. Source supplies `TSS_REPO`, event, trust, ref and head. `upkeep monitor --target "$TSS_REPO"` sends public names to npm and PyPI. | Install only for approved public metadata. Retains the report for three days. |
| [GitHub Actions](examples/integrations/github-actions.yml) → `.github/workflows/` | Manual dispatch on Ubuntu. Checkout uses the job's automatic token with `contents: read` and discards it before Docker. | No Actions variables or user secrets. |
| [Azure Pipelines](examples/integrations/azure-pipelines.yml) → select as pipeline YAML | Manual run on Ubuntu. Project build identity needs repository Read. Azure supplies `Build.SourcesDirectory`. | No service connection, variable group or PAT. |
| [Kubernetes Job](examples/integrations/kubernetes-job.yml) → `kubectl create -f FILE` in an approved namespace | An existing `upkeep-checkout` PVC with one reviewed checkout readable by UID 1000. Linux amd64, no service account token. Use a namespace with default-deny egress. | Change the claim name if needed. Inspect Job logs and exit status. No cluster deployment was tested. |

Docker and Kubernetes use the scratch image's `/usr/local/bin/upkeep` entrypoint and read-only `/workspace` mount. The host must be able to pull from Docker Hub. No registry credentials are passed into the container. `upkeep.yaml` is optional. Keep Git, resolver images and privileged operations on separate trusted hosts. See [qualification and migration](docs/v1-qualification.md) before using the integration branch.

### Protected operator configuration

All previews require trusted target, report and patch inputs. Source and GitHub also need the exact Git checkout. Offline preview needs no secrets. Keep all secret references below in protected runner settings. Neither the scan workflows nor candidate-controlled code should receive them.

| Provider | Identity and required variables for online use | Additional controls |
| --- | --- | --- |
| [Source](docs/source-delivery.md) | Independently set `UPKEEP_SOURCE_REPOSITORY_ID` and `UPKEEP_SOURCE_INSTALLATION_ID` (also pin `UPKEEP_SOURCE_APP_SLUG` for a custom `app_slug`). Secret `UPKEEP_SOURCE_APP_SECRET` exchanges for a short-lived installation grant. Inspection uses `contents:read` and `pulls:read`. | Optional `--disposable-pilot` inspection requires the documented five grants. `UPKEEP_SOURCE_PICKED_REPOSITORIES` is limited to that inspection profile. Candidate-only draft qualification requires separate `UPKEEP_SOURCE_APPROVED_DRAFT`, publish rollout and exactly one private repository with both read grants plus `contents:write` and `pulls:create`. Refresh is unsupported. |
| [GitHub](docs/github-delivery.md) | Secret `UPKEEP_GITHUB_TOKEN` is an installation token with contents and PR read for inspection. Publishing requires both writes for one repo plus `UPKEEP_GITHUB_REPOSITORY_ID`, `UPKEEP_GITHUB_TARGET_REF` (full ref), `UPKEEP_GITHUB_APP_ID`, `UPKEEP_GITHUB_BOT_ID` and explicit rollout. | The [optional dependency publisher](docs/examples/github/upkeep-dependency-publisher.yml) uses variables `UPKEEP_APP_ID`, `UPKEEP_BOT_ID`, `UPKEEP_DEPENDENCY_PUBLICATION_ENABLED`, secret `UPKEEP_PRIVATE_KEY` (fallback `UPKEEP_BOT_PRIVATE_KEY`) and protected `UPKEEP_DEPENDENCY_POLICIES`. Its package-read token comes from the job. The optional variable `UPKEEP_RECURRING_PUBLICATION_ENABLED` affects scheduled runs. Review its repository, owner and protected branch restrictions separately. |
| [Azure Repos](docs/azure-delivery.md) | The [optional delivery pipeline](examples/azure-pipelines/upkeep.yml) uses `upkeep-federated` with Entra workload federation to obtain secret `UPKEEP_AZURE_TOKEN` for repository Read. Set `UpkeepImage` to a [verified Docker Hub or GHCR digest](docs/azure-delivery.md#azure-pipelines-with-microsoft-entra-workload-identity-federation) compatible with the pinned provider. | `operation` defaults to inspect. Optional `registryConnection` provides pull access. Publication requires rollout, `UpkeepAzureBotId` (Azure DevOps identity GUID), Create branch, Contribute on bot branches and Contribute to pull requests. CLI bindings are `UPKEEP_AZURE_BOT_ID`, `UPKEEP_AZURE_REPOSITORY_ID` and `UPKEEP_AZURE_TARGET_REF`. The pipeline maps the last two from `Build.Repository.ID` and `Build.SourceBranch`. |

Use [monitoring](docs/monitoring.md) for the separate Azure template, producer and consumer setup. Those examples retain their original repository endpoints, digest restrictions and identity requirements. The new manual scan files work independently.

## Choose a provider

| Provider | Workflow | Authentication for delivery |
| --- | --- | --- |
| [TanStack Source](docs/source-delivery.md) | Protected CI inventory and offline draft preview. Private drafts require separate operator qualification. | Native job identity for inventory. Optional installation preflight runs separately. |
| [GitHub](docs/github-delivery.md) | Preview, inspect and explicitly publish a draft PR. | A short-lived GitHub App installation token on the trusted runner. |
| [Azure DevOps](docs/azure-delivery.md) | Preview an Azure Repos draft and use [Azure Pipelines](docs/monitoring.md) for controlled delivery. | Azure DevOps service connection with a short-lived Entra token. |
| [GitLab.com](docs/gitlab-delivery.md) | Preview and create a draft merge request. | A scoped token on the delivery runner. |

### TanStack Source

In this repository, sign in with the Source CLI and run `src ci start upkeep-inventory --ref main`. The [manual job](.source/workflows/upkeep-inventory.ts) builds the exact protected commit under test and retains checksummed reports for three days. It cannot change dependencies or open a PR. For other repositories, pin the external Upkeep checkout to a reviewed commit and adjust the repository guard and inventory commands.

### GitHub Actions and Azure Pipelines

Install the CLI as described below. Keep target descriptors under operator control. Supply the report and patch from the same preparation run. Both preview commands work without credentials.

```sh
upkeep github-preview --target .upkeep/github.json --report prepared.json --patch update.patch
upkeep azure-preview --target azure-target.json --report prepared.json --patch update.patch
```

Keep publication separate from preview. Review the provider-specific permissions in the table before enabling writes. Drafts remain subject to branch protection and human review.

## Scan your repository with Docker

Run from the checkout root. The example pins RC4. Include the `sha256:` prefix when selecting another reviewed digest.

```sh
UPKEEP_DIGEST=sha256:c43d850927128732189b84c3cf00dff59fd1d6f049e2d4f13504d031ea2db576
docker run --rm --platform linux/amd64 --network none --read-only --cap-drop ALL \
  --mount "type=bind,src=$PWD,dst=/workspace,readonly" \
  "docker.io/lhajoosten/upkeep-bot@${UPKEEP_DIGEST:?set a verified sha256 digest}" scan --format json
```

Look for `manifests`, `dependencies` and `diagnostics`. To see installed versions, replace `scan --format json` with `inventory`. Exit code **4** means coverage is incomplete. Check the diagnostics before acting on the results.

The image runs as UID/GID 1000. On Linux, add `--user "$(id -u):$(id -g)"` before the image name if the checkout requires your user ID. For automation, [verify and pin an image digest](docs/container-evidence.md).

Use [workflow-pins](docs/workflow-pins.md) for a separate offline inventory of GitHub reusable workflows and Azure pipeline template references, preview one verified commit update, or explicitly authorize a GitHub draft from that preview.

## Try a complete plan offline

Install [rustup](https://rustup.rs/), Git and a native linker such as Ubuntu's `build-essential`. The workspace pins the Rust toolchain. The initial install downloads dependencies.

```sh
git clone https://source.tanstack.com/@lhajoosten/upkeep-bot.git
cd upkeep-bot
git checkout --detach a43b8c638b30c6c79ff23595d48ed885f14e4ba6
cargo install --locked --path crates/upkeep-cli
upkeep --version
```

From the Upkeep checkout, use the included Python sample and a recorded release. This example needs no registry access or provider account.

```sh
sample=tests/fixtures/inventory/uv
upkeep scan --path "$sample"
upkeep inventory --path "$sample"
upkeep plan --path "$sample" --stdin --as-of 2024-01-01T00:00:00Z <<'JSON'
{"pypi":{"widget":{"info":{"name":"widget"},"releases":{"1.2.4":[{"yanked":false,"upload_time_iso_8601":"2023-01-01T00:00:00Z"}]}}}}
JSON
```

The manifest allows `widget>=1,<2`. The lockfile records `1.2.3`. The plan proposes `1.2.4`, which fits the existing range, so only the lockfile would change.

```text
Update plan (complete)
"pyproject.toml" ["project"] "widget" (feed public) — 1.2.3 -> 1.2.4 (Patch, Propose, LockfileOnly)
```

## Plan npm and Python updates

| Ecosystem | Read declarations from | Verify installed versions with |
| --- | --- | --- |
| Python | PEP 621 dependencies and optional groups, PEP 735 dependency groups in `pyproject.toml` | Adjacent single-project `uv.lock` |
| JavaScript and TypeScript | Dependencies, dev, peer and optional sections in `package.json` | Adjacent `package-lock.json` v2 or v3 |

Upkeep scans nested projects and mixed repositories. Dynamic Python declarations, npm aliases, workspace protocols and other unsupported inputs can leave gaps. See [coverage and diagnostics](docs/inspection.md) for the limits.

1. In your project's root, run `upkeep scan` and `upkeep inventory`. Check that inventory reports `"complete": true`.
2. Both ecosystems are enabled by default. To customize policy, run `upkeep init` once, edit `upkeep.yaml`, then run `upkeep check`. Existing files are preserved by default.
3. **Configure [private feed routing](docs/configuration.md#registry-feed-routing) before online planning** if package names are confidential. By default, `upkeep plan --format json` queries public registries. Review the proposed versions, policy decisions and affected files. For individual or grouped private Python pins, check the [Simple JSON and uv restrictions](docs/preparation.md#private-python-preparation).
4. Follow [change preparation](docs/preparation.md) to resolve a selected update or group with Git, Docker and a trusted offline cache. Review the patch and [preview the PR](docs/pr-context.md) before granting a publishing job write access.

## Set up automation

[Give your coding assistant the Azure Repos setup prompt](llm.md) to start with a read-only pipeline.

| Goal | Start here |
| --- | --- |
| Update a pnpm workspace | [Inspect subpackages and prepare an offline catalog or direct pin update](docs/pnpm.md). |
| Update a Cargo workspace | [Inspect dependencies and prepare a verified Cargo lockfile or exact pin update](docs/cargo.md). |
| Schedule checks across GitHub repositories | [Centralized report-only scheduler](docs/github-scheduling.md) |
| Schedule checks in Azure Pipelines | [Report-only monitoring](docs/monitoring.md) and [scheduled preparation](docs/preparation.md#scheduled-azure-producer) |
| Preview draft wording | [Render a title and body](docs/pr-context.md) from verified update data and a built-in or operator-supplied template. Default rendering runs offline. |
| Deliver Azure Repos drafts | [Federated identity, preview and recovery](docs/azure-delivery.md), [fast-forward group refresh](docs/azure-delivery.md#refresh-a-routine-group-without-force-push) and [active PR limits](docs/azure-coordination.md) |
| Create drafts on other providers | [GitHub](docs/github-delivery.md) and [GitLab.com](docs/gitlab-delivery.md) support opt-in, create-only delivery |
| Preview TanStack Source delivery | [Offline preview and read-only installation preflight](docs/source-delivery.md) |
| Check security updates | [Verify Trivy fixes for direct dependencies and supported npm transitive leaves](docs/advisories.md) |
| Prepare a Dockerfile change | [Edit a base image or package override](docs/dockerfile.md), then verify operator-built images and prepare an Azure draft. |
| Operate the container | [Release channels and rollback](docs/releasing.md) and [verification gaps](docs/operational-readiness.md) |

For public npm updates, use [collect-releases](docs/pr-context.md#match-public-npm-releases-offline) to cache evidence from approved GitHub repositories. Planning matches release tags and changelog headings offline. When multiple verified links remain, trusted runners can opt in to [Foundry link selection](docs/pr-context.md#optional-foundry-link-selection).

For optional AI assistance, [add a Foundry review question](docs/pr-context.md#optional-foundry-review-question) to an individual draft. Default rendering stays offline.

## RC4 coverage and limits

Use the RC4 executable above for the V1 commands below. See the [qualification notes](docs/v1-qualification.md) for the earlier integration baseline.

| Public registry | Manager and lock | Prepared examples |
| --- | --- | --- |
| npm registry | npm with `package-lock.json`, pnpm with `pnpm-lock.yaml` | npm ranges, groups and explicit majors. pnpm direct declarations, ranges, groups and default or named catalogs. |
| PyPI | uv with `uv.lock` | Minor updates, ranges and groups. |
| crates.io | Cargo with `Cargo.lock` | Pins, ranges and [direct advisory fixes](docs/cargo.md#direct-cargo-advisory-preparation-in-the-rc3-candidate). |

These examples cover prepared reports and patches in offline preview. Preparation requires a separately pinned resolver and seeded inputs. The scan image alone cannot regenerate locks.

RC4 adds guarded Azure refresh recovery and explicit Source installation binding. See [delivery checks and limitations](docs/v1-qualification.md#rc4-delivery-checks) before enabling either writer.

RC3 created a draft for each of three security fixes on each private test repository. Source used the local CLI with an app installation. [GitHub Actions](https://github.com/lhajoosten/upkeep-bot/actions/runs/53069822664) and Azure Pipelines used protected bot identities. Replaying all nine proposals returned the original drafts. No dependency PR was merged.

See the [tested fixes and evidence](docs/v1-qualification.md#rc3-security-updates). These checks cover creation and reuse. Source requires the default branch and lacks atomic same-PR refresh.

### Cross-manager coverage

Use `upkeep repository-inventory --path .` to inspect npm, uv, pnpm and
Cargo together, regardless of manager selection. Explicit path exclusions
still apply. Schema 1 lists project roots, lock owners, declaration counts,
SHA-256 inputs and diagnostics. Exit 4 means partial coverage, including
overlapping owners or more than 32 workspace locks. No selection runs.
Do not use this summary to authorize a patch. Legacy commands are unchanged.

Use `upkeep inspect npm demo --workspace-baseline 1.2.3` for recurring
workspace selection. Repeat the flag for up to 32 baselines. The matching
scheduler and CLI must be upgraded together. Only stable public releases at
least seven days old qualify, within the current major or the same minor for
0.x. A candidate or a declared advisory fix is not verified remediation.
Keep the resolver image, scanner and database identity under trusted producer
control. The CLI checks report consistency and cannot authenticate provenance.

## Contribute

The executable and its five libraries are Rust crates. Python supports integration tests and release tooling. Start with the [contributor guide](CONTRIBUTING.md), [crate responsibilities](docs/architecture.md) and [engineering checks](docs/engineering-standards.md). See the [roadmap](docs/roadmap.md) and [open issues](https://github.com/lhajoosten/upkeep-bot/issues) for planned work.

[MIT license](LICENSE)

Dependencies retain their own licenses. Run `upkeep tls-notices` on a build
from this revision to print the AWS-LC and Fiat Crypto notices without a
checkout. The image also includes original notices in
`/usr/share/doc/upkeep/third-party/`.
