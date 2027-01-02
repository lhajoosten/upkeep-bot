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
[[ "$revision" == "07b9f78b2ac308e1276bb674a77d9ebc1be90b95" ]]
[[ $(git -C "$provider" rev-parse HEAD) == "$revision" ]]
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
git remote rename origin protected-source
git remote add origin "$canonical"
node "$root/examples/integrations/source-release-plan.mjs" "$provider" "$root"
check_main protected-source
