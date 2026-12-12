# Verify a stable container release

Use the [release run](https://github.com/lhajoosten/upkeep-bot/actions/workflows/container-release.yml) for the stable tag. The publication summary and `publication.json` identify the GHCR manifest digest. Compare the source commit with the tag in Git before deployment. Treat `candidate-<run>-<attempt>` tags as staging data, even when they remain visible after a failed run.

With a recent GitHub CLI, access to the repository and Docker authenticated to GHCR, set `RELEASE_TAG` to the stable tag and `DIGEST` to the full `sha256:…` manifest digest. From a checkout of the tagged source run the following in Bash.

```bash
set -eu
repo=lhajoosten/upkeep-bot
revision=$(git rev-parse --verify "refs/tags/$RELEASE_TAG^{commit}")
test "$(git rev-parse HEAD)" = "$revision"
reference="ghcr.io/$repo@$DIGEST"
for type in https://slsa.dev/provenance/v1 https://spdx.dev/Document/v2.3; do
  gh attestation verify "oci://$reference" --repo "$repo" \
    --signer-workflow "$repo/.github/workflows/container-release.yml" \
    --source-ref "refs/tags/$RELEASE_TAG" --source-digest "$revision" --predicate-type "$type"
done
docker pull --platform linux/amd64 "$reference"
bash scripts/check-container.sh "$reference" "${RELEASE_TAG#v}"
```

GitHub stores the signed build provenance and SPDX inventory by digest. Private repositories require GitHub Enterprise Cloud for this feature. The scan artifact retains the Grype report and an SPDX inventory for 90 days. The inventory includes the full Cargo lockfile shipped with the static binary, so some dependencies are build-only, test-only or platform-specific. Use the signed inventory when a retry generates a new scan report.

A fresh runner verifies both signatures, pulls by digest and exercises scan and inventory before promotion. If verification fails, inspect the candidate and verify jobs and retry the original release run after correcting the cause. The workflow never signs a retained version as a new build. Releases predating this workflow may lack attestations. Roll back by selecting a previously verified digest and repeating these checks.
