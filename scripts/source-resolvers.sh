#!/usr/bin/env bash
# Build resolver images on Linux amd64 from upstream archives. No registry,
# repository checkout, user Docker configuration or package credentials needed.
set -euo pipefail
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export DOCKER_CONFIG="$scratch/anonymous"
mkdir "$DOCKER_CONFIG" "$scratch"/{npm,python}
cd "$scratch"
docker() { command docker --host unix:///var/run/docker.sock "$@"; }
test "$(docker info --format '{{.OSType}}/{{.Architecture}}')" = linux/x86_64

fetch() {
  curl -q --proto '=https' --proto-redir '=https' --fail --silent --show-error \
    --location --max-redirs 3 --max-time 120 "$3" -o "$1"
  printf '%s  %s\n' "$2" "$1" | sha256sum --check - >&2
}

# Debian Official Image trixie-20261218-slim, linux/amd64 OCI layer.
fetch npm/rootfs.tar.gz 95e67d9a68c49a4851abf3fb57c4ce47e2062edebb16dd0a4bd711b40f37a13b \
  https://raw.githubusercontent.com/debuerreotype/docker-debian-artifacts/487d9833dca11a746bb161bf9c7d7277a17c41b3/trixie/slim/oci/blobs/rootfs.tar.gz
ln npm/rootfs.tar.gz python/rootfs.tar.gz
fetch npm/node.tar.xz 382e7f8a496c242fcfa2063d23d7904cb5b0629a6cb059e26548f047511e41ae \
  https://nodejs.org/dist/v26.15.1/node-v26.15.1-linux-x64.tar.xz
fetch atomic.deb 212b399aae2f7299203d261a57e49372e09565a9a5ea971905f94a3960366c05 \
  https://deb.debian.org/debian/pool/main/g/gcc-14/libatomic1_14.2.0-19_amd64.deb
dpkg-deb --extract atomic.deb npm/atomic
fetch python/cpython.tar.gz af8720bd1e0d71d84f3da6cbf0d8ac93fc1bc381e868f173c880a3f134bd0b19 \
  https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.14.11%2B20261215-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz
fetch uv.whl 58264a947daa2a6da71cd7d63542c0cb3369e70aec905fa13d936d7c67c93b28 \
  https://files.pythonhosted.org/packages/3c/02/3b4eb5ec9e7fa1dc7d195a09e46dbc828ba671f728d7fe257ae6ec77c7b5/uv-0.13.15-py3-none-manylinux2014_x86_64.manylinux_2_17_x86_64.whl
unzip -p uv.whl uv-0.13.15.data/scripts/uv > python/uv
chmod 755 python/uv

cat > npm/Dockerfile <<'EOF'
FROM scratch
ADD rootfs.tar.gz /
COPY atomic/ /
ADD node.tar.xz /opt/
ENV PATH=/opt/node-v26.15.1-linux-x64/bin:/usr/local/bin:/usr/bin:/bin
EOF
cat > python/Dockerfile <<'EOF'
FROM scratch
ADD rootfs.tar.gz /
ADD cpython.tar.gz /opt/
COPY uv /usr/local/bin/uv
ENV PATH=/opt/python/bin:/usr/local/bin:/usr/bin:/bin
EOF

build() {
  local id
  docker build --pull=false --network=none --iidfile "$1.id" "$1" >&2
  id=$(cat "$1.id")
  [[ $id =~ ^sha256:[a-f0-9]{64}$ ]]
  docker run --rm --pull=never --network=none --read-only --cap-drop=ALL \
    --security-opt=no-new-privileges --user 65534:65534 --tmpfs /tmp:rw,nosuid,nodev,size=64m \
    --env HOME=/tmp --entrypoint /bin/sh "$id" -ec "$2" >&2
}
build npm 'command -v cp && node --version && npm --version'
build python 'command -v cp && python3 --version && uv --version'
printf '%s\n' "$(cat npm.id)" "$(cat python.id)"
