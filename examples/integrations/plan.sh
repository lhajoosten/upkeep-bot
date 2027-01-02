#!/usr/bin/env bash
# Run from the consumer checkout on a disposable Linux runner, on trusted main only.
set -euo pipefail
[[ "${TSS_REPO:?expected Source owner/name}" == lhajoosten/upkeep-bot ]]
[[ $(git symbolic-ref --short HEAD) == main ]]
[[ $(git rev-parse --is-shallow-repository) == false ]]
[[ $(git rev-parse HEAD) == "${RR_EXPECTED_SHA:?expected checkout commit}" ]]
root=$(git rev-parse --show-toplevel)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
# The installer receives no forge or registry credentials or caller npm configuration.
env -i PATH="$PATH" HOME="$scratch" GIT_TERMINAL_PROMPT=0 bash -eu <<'INSTALL'
cd "$HOME"
revision=07b9f78b2ac308e1276bb674a77d9ebc1be90b95
git init -q provider
git -C provider fetch -q --depth=1 https://source.tanstack.com/@lhajoosten/rolling-release.git "$revision"
git -C provider checkout -q --detach FETCH_HEAD
test "$(git -C provider rev-parse HEAD)" = "$revision"
npm install --prefix "$HOME/tools" --ignore-scripts --no-audit --no-fund pnpm@12.31.0
cd provider
"$HOME/tools/node_modules/.bin/pnpm" install --prod --ignore-scripts --frozen-lockfile --reporter=silent
INSTALL
unset TSS_TOKEN GH_TOKEN ROLLING_RELEASE_REGISTRY_AUTHORIZATION ROLLING_RELEASE_SOURCE_OCI_AUTHORIZATION
node "$root/examples/integrations/source-release-plan.mjs" "$scratch/provider" "$root"
