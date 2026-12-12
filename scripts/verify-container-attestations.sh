#!/usr/bin/env bash
# Verify the original build identity before pulling a retained digest. A second
# runner also checks destination authorization after a cross-channel scan.
set -euo pipefail

reference=$1
producer=$2
destination=${3:-$producer}
repo=lhajoosten/upkeep-bot
[[ $reference =~ ^ghcr\.io/lhajoosten/upkeep-bot@sha256:[0-9a-f]{64}$ ]]
[[ $RELEASE_SHA =~ ^[0-9a-f]{40}$ ]]
for ref in "$producer" "$destination"; do
  [[ $ref == refs/heads/main || $ref == "refs/tags/v$VERSION" ]]
done

verify() {
  gh attestation verify "oci://$reference" --repo "$repo" \
    --signer-workflow "$repo/.github/workflows/container-release.yml" \
    --source-ref "$1" --source-digest "$RELEASE_SHA" --predicate-type "$2"
}

verify "$producer" https://slsa.dev/provenance/v1
verify "$producer" https://spdx.dev/Document/v2.3
if [[ $destination != "$producer" ]]; then
  verify "$destination" https://github.com/lhajoosten/upkeep-bot/attestations/channel/v1
fi
