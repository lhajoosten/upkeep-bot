#!/usr/bin/env bash
# Run from the consumer checkout on a disposable Linux runner, on trusted main only.
set -euo pipefail
[[ "${TSS_REPO:?expected Source owner/name}" == lhajoosten/upkeep-bot ]]
[[ $(git symbolic-ref --short HEAD) == main ]]
[[ $(git rev-parse --is-shallow-repository) == false ]]
[[ $(git rev-parse HEAD) == "${RR_EXPECTED_SHA:?expected checkout commit}" ]]
root=$(git rev-parse --show-toplevel)
provider=$(realpath -- "${1:?expected Source extra checkout}")
revision=${2:?expected pinned provider revision}
[[ "$revision" == "fc555a5265bc90d4d0d2b02a8e33540d71f15b2c" ]]
[[ $(git -C "$provider" rev-parse HEAD) == "$revision" ]]
mode=${3:?expected preview, push or publish}
case "$mode" in preview|push|publish) ;; *) exit 2 ;; esac
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
# The installer receives no forge or registry credentials or caller npm configuration.
# Forward the runner's CA bundle paths so isolated HTTPS uses its trust chain.
env -i PATH="$PATH" HOME="$scratch" GIT_TERMINAL_PROMPT=0 \
    NODE_EXTRA_CA_CERTS="${NODE_EXTRA_CA_CERTS:-}" \
    SSL_CERT_FILE="${SSL_CERT_FILE:-/etc/ssl/certs/ca-certificates.crt}" \
    bash -euo pipefail -s "$provider" <<'INSTALL'
provider=$1
registry=https://registry.npmjs.org/
tools="$HOME/tools"
npm install --prefix "$tools" --registry="$registry" --ignore-scripts --no-audit --no-fund \
    @pnpm/exe.linux-x64@12.31.0
binary="$tools/node_modules/@pnpm/exe.linux-x64/pnpm"
printf 'd9d7cef4b3e9292956558252e9a5c354af1fd4eca9ef5f5d2d7cfffb34f8877b  %s\n' "$binary" | sha256sum -c -
[[ $("$binary" --version) == 12.31.0 ]]
cd "$provider"
"$binary" install --prod --ignore-scripts --ignore-pnpmfile --frozen-lockfile --registry="$registry" --reporter=silent
INSTALL
unset GH_TOKEN ROLLING_RELEASE_REGISTRY_AUTHORIZATION ROLLING_RELEASE_SOURCE_OCI_AUTHORIZATION
canonical=https://source.tanstack.com/@lhajoosten/upkeep-bot.git
native=$(git config --get remote.origin.url)
case "$native" in
    http://git.tanstack-source.internal/@lhajoosten/upkeep-bot|http://git.tanstack-source.internal/@lhajoosten/upkeep-bot.git|"$canonical")
        ;;
    *) echo "Unexpected Upkeep checkout origin" >&2; exit 1 ;;
esac

check_main() {
    [[ $(git symbolic-ref --short HEAD) == main ]]
    [[ $(git rev-parse HEAD) == "$RR_EXPECTED_SHA" ]]
    [[ $(git ls-remote --exit-code "$1" refs/heads/main | cut -f1) == "$RR_EXPECTED_SHA" ]]
}

# Keep the protected transport for ref checks. RR uses the canonical URL for
# Git repository identity and its separate Source adapter for live evidence.
check_main origin
if [[ "$mode" == publish ]]; then
    RR_LANDING="$RR_EXPECTED_SHA" node "$provider/scripts/source-publish.mjs" lhajoosten/upkeep-bot
    check_main origin
    exit 0
fi
git remote rename origin protected-source
git remote add origin "$canonical"
if [[ "$mode" == push ]]; then
    export RUSTUP_TOOLCHAIN=1.100.0
    export ROLLING_RELEASE_CARGO_REGISTRY="$scratch/cargo/registry"
    read -r ROLLING_RELEASE_CARGO_SHA256 < "$root/.rolling-release/cargo-registry.sha256"
    export ROLLING_RELEASE_CARGO_SHA256
    [[ "$ROLLING_RELEASE_CARGO_SHA256" =~ ^[a-f0-9]{64}$ ]]
    env -i PATH="$PATH" HOME="$scratch" CARGO_HOME="$scratch/cargo" \
        RUSTUP_HOME="${RUSTUP_HOME:?missing pinned Rust installation}" RUSTUP_TOOLCHAIN=1.100.0 \
        SSL_CERT_FILE="${SSL_CERT_FILE:-/etc/ssl/certs/ca-certificates.crt}" cargo fetch --locked
    HOME="$scratch" node "$provider/scripts/source-self.ts" "$RR_EXPECTED_SHA" push lhajoosten/upkeep-bot
else
    node "$root/examples/integrations/source-release-plan.mjs" "$provider" "$root"
fi
check_main protected-source
