#!/bin/bash
# Called only by the protected image job. Leave the image build unauthenticated.
set -euo pipefail
umask 077
test "${TSS_REPO:-}" = "lhajoosten/$1"
test -n "${TANSTACK_SOURCE_JOB_ID:-}"
test "$(git rev-parse HEAD)" = "$TANSTACK_SOURCE_SHA"
test "$(uname -m)" = x86_64
test "$(id -u)" = 0
case "$1" in rolling-release|lint-gate|upkeep-bot) ;; *) exit 1 ;; esac
[[ "$2" =~ ^[0-9a-f]{40}$ ]]
git merge-base --is-ancestor "$2" HEAD
test "$(git log -1 --first-parent --format=%H HEAD -- .rolling-release/review.json)" = "$2"
tag=$(git show "$2:.rolling-release/review.json" | node -p '"v"+JSON.parse(require("fs").readFileSync(0,"utf8")).version')
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]
mode=${3:---publish}
case "$mode" in --build|--publish) ;; *) exit 1 ;; esac
# Reject a stale release before installing Docker.
node .source/publish-image.mjs --plan "$1" "$tag" "$2"

work=$(mktemp -d)
cleanup() {
  if test -n "${pid:-}"; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" || true
  fi
  rm -rf -- "$work"
}
trap cleanup EXIT
export DOCKER_CONFIG="$work/config" DOCKER_HOST="unix://$work/engine.sock"
export PATH="$work/usr/bin:$PATH"
mkdir -p "$DOCKER_CONFIG/cli-plugins"
export SOURCE_BUILD_CA="${SSL_CERT_FILE:-${GIT_SSL_CAINFO:-${NODE_EXTRA_CA_CERTS:-}}}"
if ! test -s "$SOURCE_BUILD_CA"; then
  SOURCE_BUILD_CA=$(awk -F'"' 'tolower($1) ~ /cainfo/ {print $2;exit}' /etc/apt/apt.conf.d/99source-ca)
fi
test -s "$SOURCE_BUILD_CA"

package() {
  local deb="$work/$1.deb"
  curl -fsS --max-time 120 -o "$deb" "https://download.docker.com/linux/debian/dists/bookworm/pool/stable/amd64/${1}_${2}-1~debian.12~bookworm_amd64.deb"
  printf '%s  %s\n' "$3" "$deb" | sha256sum --check
  dpkg-deb -x "$deb" "$work"
}
package docker-ce 29.9.3 139abb57a8d5b8b427f7929711a45f289649c47d7f8b0210f9d3ab11f165dc2e
package docker-ce-cli 29.9.3 23585389cd1f92d7b2a61e0127a93c11011261aadf7fdf83e28a7817bd89e0aa
package containerd.io 2.4.3 c33a2fcf3d6bab55bf49567d0455dd463b8a0058eea71f45590261c03e0f1a14
package docker-buildx-plugin 0.39.1 b49243d2b4ee56176c298c65a6766ce472a2186bc0c10ab9a5fb80e85f39b87c
ln -s "$work/usr/libexec/docker/cli-plugins/docker-buildx" "$DOCKER_CONFIG/cli-plugins/docker-buildx"
docker buildx version
env -u DOCKER_HUB_TOKEN -u TSS_TOKEN SSL_CERT_FILE="$SOURCE_BUILD_CA" dockerd --host="$DOCKER_HOST" \
  --bridge=none --iptables=false --ip6tables=false --ip-forward=false --ip-masq=false \
  --data-root="$work/data" --exec-root="$work/run" --pidfile="$work/docker.pid" >"$work/daemon.log" 2>&1 &
pid=$!
for i in {1..45}; do
  if docker info >/dev/null 2>&1; then break; fi
  kill -0 "$pid"
  sleep 1
done
docker info >/dev/null
if test "$mode" = --build; then
  node .source/publish-image.mjs --build "$1" "$tag" "$2"
else
  node .source/publish-image.mjs --source-push "$1" "$tag" "$2"
fi
