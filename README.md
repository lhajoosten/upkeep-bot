# Upkeep Bot

<img width="2172" height="724" alt="Upkeep Bot" src="https://github.com/user-attachments/assets/e0c743aa-508c-4bd9-9f08-6bb0dddc89d0" />

Upkeep finds Python and npm dependencies, checks what the lockfiles actually installed, and proposes updates under your repository policy. You can review a plan locally, prepare a verified patch, then publish a draft pull request through Azure DevOps or GitHub, or a draft merge request on GitLab.com.

**Start read-only.** Scanning and inventory run offline without package scripts or credentials. Preparing a patch and publishing it are separate commands. Delivery defaults to report-only.

[Releases](https://github.com/lhajoosten/upkeep-bot/releases) · [Configuration](docs/configuration.md) · [Azure Pipelines](docs/monitoring.md) · [Operational readiness](docs/operational-readiness.md) · [Security](SECURITY.md)

## Scan your repository with Docker

Run this in the repository you want to inspect. Docker needs access to GHCR to pull the Linux/amd64 image. If the pull returns `unauthorized`, authenticate to GHCR with package read access or use the source installation below.

```sh
docker run --rm --platform linux/amd64 --network none --read-only --cap-drop ALL \
  --mount "type=bind,src=$PWD,dst=/workspace,readonly" \
  ghcr.io/lhajoosten/upkeep-bot:v0.5.1 scan --format json
```

Look for `manifests`, `dependencies` and `diagnostics`. To see installed versions, replace `scan --format json` with `inventory`. Exit code **4** means coverage is incomplete. Check the diagnostics before acting on the results.

The image runs as UID/GID 1000. On Linux, add `--user "$(id -u):$(id -g)"` before the image name if the checkout requires your user ID. For automation, [verify and pin an image digest](docs/container-evidence.md). The `latest` tag follows stable releases and `edge` follows verified main builds.

Use [workflow-pins](docs/workflow-pins.md) for a separate offline inventory of GitHub reusable workflows and Azure pipeline template references, preview one verified commit update, or explicitly authorize a GitHub draft from that preview.

## Try a complete plan offline

Install [rustup](https://rustup.rs/), Git and a native linker such as Ubuntu's `build-essential`. The workspace pins the Rust toolchain. The initial install downloads dependencies.

```sh
git clone https://github.com/lhajoosten/upkeep-bot.git
cd upkeep-bot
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
