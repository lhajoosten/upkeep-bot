#!/usr/bin/env bash
set -euo pipefail

image=$1
version=$2
run=(docker run --rm --platform linux/amd64 --network none --read-only --cap-drop ALL)
[[ "$(docker image inspect --format '{{.Config.User}}' "$image")" == 1000:1000 ]]
[[ "$("${run[@]}" "$image" --version)" == "upkeep $version" ]]
"${run[@]}" "$image" | grep -Fx 'Read-only local dependency discovery for Upkeep'
"${run[@]}" \
  --mount "type=bind,src=$PWD/tests/fixtures,dst=/workspace,readonly" \
  "$image" scan --format json |
  jq -e '
    .diagnostics == [] and
    (.dependencies | length == 13) and
    any(.dependencies[]; .name == "requests" and .manifest == "python/pyproject.toml") and
    any(.dependencies[]; .name == "clsx" and .manifest == "typescript/packages/ui/package.json")
  '
