#!/usr/bin/env bash
# Prepare two local Linux amd64 resolver IDs. No repository files or credentials
# enter the build context. The only registry input is the official Astral image.
set -euo pipefail
base=ghcr.io/astral-sh/uv@sha256:93691a80d82f3b979ffc967c95354ed4b1c0bb17d035208d73a648872e7a3b1c
node=v26.15.1
checksum=382e7f8a496c242fcfa2063d23d7904cb5b0629a6cb059e26548f047511e41ae
atomic=212b399aae2f7299203d261a57e49372e09565a9a5ea971905f94a3960366c05
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export DOCKER_CONFIG="$scratch/anonymous"
mkdir "$DOCKER_CONFIG" "$scratch/context"
cd "$scratch/context"
docker() { command docker --host unix:///var/run/docker.sock "$@"; }
if ! docker image inspect "$base" >/dev/null 2>&1; then
  docker pull "$base" >&2
fi
test "$(docker image inspect "$base" --format '{{.Os}}/{{.Architecture}}')" = linux/amd64
uv_id=$(docker image inspect "$base" --format '{{.Id}}')
[[ $uv_id =~ ^sha256:[a-f0-9]{64}$ ]]
curl --proto '=https' --fail --silent --show-error --max-time 120 \
  "https://nodejs.org/dist/$node/node-$node-linux-x64.tar.xz" -o node.tar.xz
printf '%s  node.tar.xz\n' "$checksum" | sha256sum --check - >&2
# Node 26 requires libatomic, absent from the slim Python base.
curl --proto '=https' --fail --silent --show-error --max-time 60 \
  https://deb.debian.org/debian/pool/main/g/gcc-14/libatomic1_14.2.0-19_amd64.deb -o ../atomic.deb
printf '%s  ../atomic.deb\n' "$atomic" | sha256sum --check - >&2
dpkg-deb --extract ../atomic.deb atomic
cat > Dockerfile <<EOF
FROM $base
COPY atomic/ /
ADD node.tar.xz /opt/
ENV PATH=/opt/node-$node-linux-x64/bin:/usr/local/bin:/usr/bin:/bin
LABEL org.nodejs.archive.sha256=$checksum
EOF
docker build --pull=false --network=none --iidfile "$scratch/id" . >&2
npm_id=$(cat "$scratch/id")
[[ $npm_id =~ ^sha256:[a-f0-9]{64}$ ]]
probe() {
  docker run --rm --pull=never --network=none --read-only --cap-drop=ALL \
    --security-opt=no-new-privileges --user 65534:65534 --tmpfs /tmp:rw,nosuid,nodev,size=64m \
    --env HOME=/tmp --entrypoint /bin/sh "$1" -ec "$2"
}
probe "$uv_id" 'command -v cp && python3 --version && uv --version' >&2
probe "$npm_id" "command -v cp && test \"\$(node --version)\" = '$node' && npm --version" >&2
printf '%s\n' "$npm_id" "$uv_id"
