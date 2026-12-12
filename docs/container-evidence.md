# Verify a container release

Use the [release run](https://github.com/lhajoosten/upkeep-bot/actions/workflows/container-release.yml) for the stable tag or protected main revision. The **Verified release image** notice, publication summary and `publication.json` identify the GHCR manifest digest after successful promotion. Compare the source commit with the tag in Git before deployment. Treat `candidate-<run>-<attempt>` tags as staging data, even when they remain visible after a failed run.

## Select a channel

- `ghcr.io/lhajoosten/upkeep-bot:edge` tracks verified pushes to protected `main`. Its immutable counterpart is `sha-<full 40-character commit>`. The CLI version may stay unchanged across several commits.
- `ghcr.io/lhajoosten/upkeep-bot:latest` tracks the highest verified stable version, with a matching `vMAJOR.MINOR.PATCH` tag. Changing `edge` never updates `latest`.

Set `RELEASE_TAG` to the version tag or full `sha-…` tag from the publication summary. Set `DIGEST` to its full `sha256:…` manifest digest. From a checkout of that exact source revision, with a recent GitHub CLI, access to the repository and Docker authenticated to GHCR, run the following in Bash.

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
for type in https://slsa.dev/provenance/v1 https://spdx.dev/Document/v2.3; do
  gh attestation verify "oci://$reference" --repo "$repo" \
    --signer-workflow "$repo/.github/workflows/container-release.yml" \
    --source-ref "$source_ref" --source-digest "$revision" --predicate-type "$type"
done
docker pull --platform linux/amd64 "$reference"
version=$(PYTHONPATH=scripts python3 -B -c 'from container_release import cli_version; print(cli_version())')
bash scripts/check-container.sh "$reference" "$version"
```

## Promotion and recovery

The rolling path requires a successful Rust CI push run from this repository at the current protected `main` commit. It checks out that revision directly and consumes no triggering workflow artifacts. One queue serializes registry writes. The publisher checks the current protected branch before writing the SHA tag and immediately before moving `edge`. It also requires the previous edge revision to be an ancestor with a matching SHA tag.

Before starting the candidate job, a read-only job verifies source eligibility. A **Superseded rolling release** notice means the GitHub branch API reported a different protected head and the comparison of the two exact commits confirmed a forward move. The run finishes without moving `edge` or uploading a publication receipt. Missing protection, unexpected history, malformed responses, API errors and conflicting image identities remain failures. Inspect the failed step and verify the head and registry state before retrying.

GitHub and GHCR do not offer a shared transaction. A branch advance during publication can leave a verified SHA tag without an alias update. Let the newer main run finish. A replay for an older revision cannot rewind `edge`. If an alias disagrees with its SHA tag, stop and investigate the registry history before retrying.

GitHub stores the signed build provenance and SPDX inventory by digest. Private repositories require GitHub Enterprise Cloud for this feature. The scan artifact retains the Grype report and an SPDX inventory for 90 days. The inventory includes the full Cargo lockfile shipped with the static binary, so some dependencies are build-only, test-only or platform-specific. Use the signed inventory when a retry generates a new scan report.

A fresh runner verifies both signatures, pulls by digest and exercises scan and inventory before promotion. If verification fails, inspect the candidate and verify jobs and retry the original release run after correcting the cause. The workflow never signs a retained version as a new build. Releases predating this workflow may lack attestations. Roll back by selecting a previously verified digest and repeating these checks.
