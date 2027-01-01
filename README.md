# Upkeep Bot

![Upkeep turns Cargo, npm and Python manifests into dependency update proposals.](docs/assets/upkeep-header.webp)

Upkeep compares dependency declarations with locked versions and plans updates under your repository policy. Review the plan, prepare a patch in isolation, then decide whether to open a draft. Scanning and inventory run offline without package scripts or credentials.

[Configuration](docs/configuration.md) · [Preparation](docs/preparation.md) · [Operational readiness](docs/operational-readiness.md) · [Security](SECURITY.md)

[Release workflow](https://source.tanstack.com/@lhajoosten/rolling-release/blob/708f7d540a9614c2ec0f301c0422f4cb074b310d/docs/source-self-consumer.md) | [Docker Hub versions](https://hub.docker.com/r/lhajoosten/upkeep-bot/tags) | [Source releases](https://source.tanstack.com/@lhajoosten/upkeep-bot/releases)

## Stable or release candidate

For **stable v0.13.1** on Linux amd64, use the reviewed image below. The rest of this page describes the stable release.

```sh
docker pull lhajoosten/upkeep-bot@sha256:e3f38443b6871c091dd7c46eebe8ed6ef192d0320886e8850624c0f95568f667
```

To evaluate [v1.0.0-rc.4](https://source.tanstack.com/@lhajoosten/upkeep-bot/releases/tag/v1.0.0-rc.4), run this offline scan from a checkout containing npm or Python declarations.

```sh
image=lhajoosten/upkeep-bot@sha256:c43d850927128732189b84c3cf00dff59fd1d6f049e2d4f13504d031ea2db576
docker pull "$image"
docker run --rm --network none "$image" --version
docker run --rm --network none --read-only --cap-drop ALL \
  --mount "type=bind,src=$PWD,dst=/workspace,readonly" "$image" scan --format json
```

Use the [RC4 setup and permissions](https://source.tanstack.com/@lhajoosten/upkeep-bot/blob/23be5d9a576e551757d3b4a69944f610c2ff6f3e/README.md#copy-a-report-only-integration) and matching inactive examples for [Source](https://source.tanstack.com/@lhajoosten/upkeep-bot/blob/23be5d9a576e551757d3b4a69944f610c2ff6f3e/examples/source/upkeep-scan.ts), [GitHub Actions](https://source.tanstack.com/@lhajoosten/upkeep-bot/blob/23be5d9a576e551757d3b4a69944f610c2ff6f3e/examples/integrations/github-actions.yml), [Azure Pipelines](https://source.tanstack.com/@lhajoosten/upkeep-bot/blob/23be5d9a576e551757d3b4a69944f610c2ff6f3e/examples/integrations/azure-pipelines.yml) and [Kubernetes](https://source.tanstack.com/@lhajoosten/upkeep-bot/blob/23be5d9a576e551757d3b4a69944f610c2ff6f3e/examples/integrations/kubernetes-job.yml). A scan needs no provider secret. Preparing a lockfile patch requires separate pinned tools and seeded inputs.

### RC4 draft delivery

The [RC4 candidate](https://source.tanstack.com/@lhajoosten/upkeep-bot/blob/23be5d9a576e551757d3b4a69944f610c2ff6f3e/docs/v1-qualification.md#rc4-delivery-checks) recovered an interrupted Azure refresh and replayed it on the same draft. Source verified an explicitly bound installation for a private npm-major draft. Source still lacks atomic same-PR refresh. GitHub verified [same-PR refresh](https://github.com/lhajoosten/upkeep-bot/actions/runs/53164995314) and [lockfile-only replay](https://github.com/lhajoosten/upkeep-bot/actions/runs/53185152203) on RC3.

The [GitHub prerelease](https://github.com/lhajoosten/upkeep-bot/releases/tag/v1.0.0-rc.4) mirrors the Source release. Expect `upkeep 1.0.0-rc.4` from the image above.

### Routine dependency qualification (RC2)

- Source reused an npm draft and refused a moved uv head. Same-PR refresh is unsupported.
- [GitHub Actions](https://github.com/lhajoosten/upkeep-bot/actions/runs/53062088177) verified repeat delivery of existing npm and uv drafts without duplicates.
- Azure Pipelines verified npm and uv drafts, rejected changed expected titles, and created and replayed pnpm catalog and Cargo pin drafts. These routine cases were verified on RC2; the RC3 security cases below were tested separately.

### RC3 security qualification

The published RC3 includes verified direct Cargo advisory preparation. In isolated canaries, npm, PyPI (uv), and Cargo each produced a bot-authored draft on Source, GitHub and Azure Repos; repeat delivery retained the same draft. The scanner rescanned the resolved lockfiles against the same approved advisory database.

| Registry | Verified update | Findings cleared |
| --- | --- | --- |
| npm | lodash 4.17.23 → 4.18.1 | CVE-2026-4800, CVE-2026-2950 |
| PyPI | idna 3.6 → 3.15 | CVE-2024-3651, CVE-2026-45409 |
| crates.io | regex 1.5.4 → 1.5.5 | CVE-2022-24713 |

See the [RC3 advisory guide](https://source.tanstack.com/@lhajoosten/upkeep-bot/blob/7db9b39b01453677a1a8e50d06e57285b3551fb2/docs/advisories.md) and [direct Cargo preparation](https://source.tanstack.com/@lhajoosten/upkeep-bot/blob/7db9b39b01453677a1a8e50d06e57285b3551fb2/docs/cargo.md#direct-cargo-advisory-preparation-in-the-rc3-candidate). Cargo advisory mode is deliberately limited to a standalone direct crates.io dependency with an unchanged locked graph. Generic advisory planning remains npm/uv only. Unsupported graphs, stale evidence and findings that persist stop preparation. No draft is merged by Upkeep.

[Architecture diagram](docs/architecture-diagram.md).

## Choose a provider

| Provider | Workflow | Authentication for delivery |
| --- | --- | --- |
| [TanStack Source](docs/source-delivery.md) | Protected CI inventory and offline draft preview. Native draft creation is limited to the pilot. | Native job identity for inventory. Optional installation preflight runs separately. |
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

Run this in the repository you want to inspect. Set `UPKEEP_DIGEST` to the verified digest of a [published image](docs/container-evidence.md), including the `sha256:` prefix. Docker needs access to Docker Hub to pull the published Linux/amd64 image. Authenticate only if required for the selected registry; do not pass registry credentials into the scan container.

```sh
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
git checkout --detach 5eaa559a92c183413b69efe33e92bfe8fb8b9809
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

## Plan updates for your project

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

## Contribute

The executable and its five libraries are Rust crates. Python supports integration tests and release tooling. Start with the [contributor guide](CONTRIBUTING.md), [crate responsibilities](docs/architecture.md) and [engineering checks](docs/engineering-standards.md). See the [roadmap](docs/roadmap.md) and [open issues](https://github.com/lhajoosten/upkeep-bot/issues) for planned work.

[MIT license](LICENSE)

Dependencies retain their own licenses. Run `upkeep tls-notices` on a build
from this revision to print the AWS-LC and Fiat Crypto notices without a
checkout. The image also includes original notices in
`/usr/share/doc/upkeep/third-party/`.
