# Verify a container release

## Source release and Docker Hub

The [v0.13.1 release](https://source.tanstack.com/@lhajoosten/upkeep-bot/releases/tag/v0.13.1) targets `5eaa559a92c183413b69efe33e92bfe8fb8b9809`. The locally inspected Linux amd64 image has the same revision label and runs as 1000:1000. Verify the digest against the independently approved release record before use. A matching OCI label alone cannot authenticate provenance.

```sh
image=lhajoosten/upkeep-bot@sha256:e3f38443b6871c091dd7c46eebe8ed6ef192d0320886e8850624c0f95568f667
docker pull --platform linux/amd64 "$image"
docker image inspect "$image" --format '{{index .Config.Labels "org.opencontainers.image.revision"}}'
docker run --rm --network none --read-only --cap-drop ALL "$image" --version
```

The reported version is `upkeep 0.13.1`. See the [executable extraction and digest](source-delivery.md#source-ci-examples). This image predates the V1 changes and the AWS-LC packaging update. Rebuild and recheck notices before any new release.

## Historical GitHub and GHCR evidence

Use the [release run](https://github.com/lhajoosten/upkeep-bot/actions/workflows/container-release.yml) for the stable tag or protected main revision. The **Verified release image** notice, publication summary and `publication.json` identify the GHCR manifest digest after successful promotion. Compare the source commit with the tag in Git before deployment. Treat `candidate-<run>-<attempt>` tags as staging data, even when they remain visible after a failed run.

### Select a GHCR channel

- `ghcr.io/lhajoosten/upkeep-bot:edge` tracks verified pushes to protected `main`. Its immutable counterpart is `sha-<full 40-character commit>`. The CLI version may stay unchanged across several commits.
- `ghcr.io/lhajoosten/upkeep-bot:latest` tracks the highest verified stable version, with a matching `vMAJOR.MINOR.PATCH` tag. Changing `edge` never updates `latest`.

Set `RELEASE_TAG` to the version tag or full `sha-…` tag from the publication summary. Set `DIGEST` to its full `sha256:…` manifest digest and `PRODUCER_REF` to `producerRef` from the receipt. From a checkout of that exact source revision, with a recent GitHub CLI, access to the repository and Docker authenticated to GHCR, run the following in Bash.

```bash
set -eu
repo=lhajoosten/upkeep-bot
case "$RELEASE_TAG" in
  sha-*) revision=${RELEASE_TAG#sha-}
         source_ref=refs/heads/main ;;
  v*)    source_ref="refs/tags/$RELEASE_TAG"
         revision=$(git rev-parse --verify "$source_ref^{commit}") ;;
  *)     exit 1 ;;
esac
test "$(git rev-parse HEAD)" = "$revision"
reference="ghcr.io/$repo@$DIGEST"
version=$(PYTHONPATH=scripts python3 -B -c 'from container_release import cli_version; print(cli_version())')
RELEASE_SHA="$revision" VERSION="$version" bash scripts/verify-container-attestations.sh "$reference" "$PRODUCER_REF" "$source_ref"
docker pull --platform linux/amd64 "$reference"
bash scripts/check-container.sh "$reference" "$version"
```

## Matching a build across channels

A retry uses its existing immutable tag first. When the destination is absent, a release can use the other channel's immutable tag for the same commit, CLI version, repository and Linux/amd64 platform. Rolling runs only consider a stable Git tag pointing at the exact revision. An absent counterpart or a legacy counterpart without an `io.upkeep.build-ref` label requires a new build. Conflicts or unverifiable signatures stop the run.

The label selects a signing ref. The workflow verifies both SLSA and SPDX signatures against that exact ref, workflow, digest and commit before pulling a retained image. It compares the shipped Cargo.lock byte for byte with the checkout, repeats the smoke test, runs Grype and regenerates the SPDX inventory. For a different destination, the workflow signs a separate channel acceptance statement. A fresh runner checks that signature against the destination ref as well as both original signatures before pulling and testing the digest. The publisher checks the producer's immutable tag again. Each channel still applies its own eligibility and alias checks.

### Measuring reuse

For commit `11613a3`, [stable](https://github.com/lhajoosten/upkeep-bot/actions/runs/48961200957) and [rolling](https://github.com/lhajoosten/upkeep-bot/actions/runs/48961322745) each built a different digest. Times below are seconds from the Actions API. Queue time ends at eligibility start. Elapsed time spans run creation through final job completion. Runner time sums job durations.

| Before reuse | Builds | Build time | Queue | Elapsed | Runner time |
| --- | ---: | ---: | ---: | ---: | ---: |
| Stable | 1 | 120 | 130 | 397 | 259 |
| Rolling, first attempt | 1 | 102 | 318 | 564 | 235 |
| Rolling, including publication retry | 1 | 102 | 318 | 669 | 250 |

The first rolling promotion failed after independent verification. Retrying just promotion succeeded. The original annotation did not identify a cause. On the first paired release after rollout, compare both receipts and their `producerRef` values, check for one skipped build step, then repeat the timing measurements using the workflow run and per-attempt jobs API. Hosted savings remain unmeasured.

## Promotion and recovery

The rolling path requires a successful Rust CI push run from this repository at the current protected `main` commit. It checks out that revision directly and consumes no triggering workflow artifacts. One queue serializes registry writes. The publisher checks the current protected branch before writing the SHA tag and immediately before moving `edge`. It also requires the previous edge revision to be an ancestor with a matching SHA tag.

Before starting the candidate job, a read-only job verifies source eligibility. A **Superseded rolling release** notice means the GitHub branch API reported a different protected head and the comparison of the two exact commits confirmed a forward move. The run finishes without moving `edge` or uploading a publication receipt. Missing protection, unexpected history, malformed responses, API errors and conflicting image identities remain failures. Inspect the failed step and verify the head and registry state before retrying.

GitHub and GHCR do not offer a shared transaction. A branch advance during publication can leave a verified SHA tag without an alias update. Let the newer main run finish. A replay for an older revision cannot rewind `edge`. If an alias disagrees with its SHA tag, stop and investigate the registry history before retrying.

GitHub stores the signed build provenance and SPDX inventory by digest. Private repositories require GitHub Enterprise Cloud for this feature. The scan artifact retains the Grype report and an SPDX inventory for 90 days. The inventory includes the full Cargo lockfile shipped with the static binary, so some dependencies are build-only, test-only or platform-specific. Use the signed inventory when a retry generates a new scan report.

A fresh runner verifies both signatures, pulls by digest and exercises scan and inventory before promotion. If verification fails, inspect the candidate and verify jobs and retry the original release run after correcting the cause. The workflow never signs a retained version as a new build. Releases predating this workflow may lack attestations. Roll back by selecting a previously verified digest and repeating these checks.
