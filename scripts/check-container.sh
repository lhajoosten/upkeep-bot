#!/usr/bin/env bash
set -euo pipefail

image=$1
version=$2
run=(docker run --rm --platform linux/amd64 --network none --read-only --cap-drop ALL)
notice_container=$(docker create --platform linux/amd64 "$image")
trap 'docker rm -f "$notice_container" >/dev/null' EXIT
docker cp "$notice_container:/usr/share/doc/upkeep/third-party/node-semver-ISC" - |
  tar -xO | cmp - licenses/node-semver-ISC
docker cp "$notice_container:/usr/share/doc/upkeep/Cargo.lock" - |
  tar -xO | cmp - Cargo.lock
[[ "$(docker image inspect --format '{{.Config.User}}' "$image")" == 1000:1000 ]]
[[ "$("${run[@]}" "$image" --version)" == "upkeep $version" ]]
"${run[@]}" "$image" | grep -Fx 'Read-only local dependency discovery for Upkeep'
"${run[@]}" \
  --mount "type=bind,src=$PWD/tests/fixtures,dst=/workspace,readonly" \
  "$image" scan --format json |
  jq -e '
    .diagnostics == [] and
    (.dependencies | length == 16) and
    ([.dependencies[] | select(.name == "widget" and .manifest == "inventory/uv-partitions/pyproject.toml") | .constraint] | sort == ["<2", ">=2"]) and
    any(.dependencies[]; .name == "requests" and .manifest == "python/pyproject.toml") and
    any(.dependencies[]; .name == "clsx" and .manifest == "typescript/packages/ui/package.json")
  '
"${run[@]}" \
  --mount "type=bind,src=$PWD/tests/fixtures/inventory/uv-partitions,dst=/workspace,readonly" \
  "$image" inventory |
  jq -e '.complete and (.summary.resolutions == 2) and ([.resolved[].version] | sort == ["1.2.3","2.1.0"])'
"${run[@]}" \
  --mount "type=bind,src=$PWD/tests/pnpm,dst=/workspace,readonly" \
  "$image" pnpm-inventory --path . |
  jq -e '(.manifests | length == 4) and (.dependencies | length == 6) and
    ([.dependencies[] | select(.catalog == "default" and .name == "semver")] | length == 2)'
