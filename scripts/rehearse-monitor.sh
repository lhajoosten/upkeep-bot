#!/usr/bin/env bash
# Replay the template job locally. Substitute the candidate image for its unpublished registry ref.
set -euo pipefail
export LOCAL_IMAGE
LOCAL_IMAGE=$(docker image inspect --format '{{.Id}}' "${1:?supply the locally built distribution image}")
export UPKEEP_IMAGE="ghcr.io/lhajoosten/upkeep-bot@$LOCAL_IMAGE"
fixture=$(mktemp -d)
trap 'rm -rf -- "$fixture"' EXIT
job="$fixture/monitor.sh"
caller=examples/azure-pipelines/monitor.yml
[[ "$(yq -r '.resources.repositories | length' "$caller")" == 1 ]]
[[ "$(yq -r '.resources.repositories[0].repository' "$caller")" == upkeep ]]
[[ "$(yq -r '.resources.repositories[0].type' "$caller")" == github ]]
[[ "$(yq -r '.resources.repositories[0].name' "$caller")" == lhajoosten/upkeep-bot ]]
[[ "$(yq -r '.resources.repositories[0].endpoint' "$caller")" == upkeep-provider-github-app ]]
ref=$(yq -r '.resources.repositories[0].ref' "$caller")
[[ "$ref" =~ ^[0-9a-f]{40}$ && ! "$ref" =~ ^0+$ ]]
[[ "$(yq -r '.jobs | length' "$caller")" == 1 ]]
[[ "$(yq -r '.jobs[0].template' "$caller")" == /examples/azure-pipelines/templates/monitor.yml@upkeep ]]
[[ "$(yq -r '.jobs[0].parameters | length' "$caller")" == 1 ]]
expected_id=$(yq -er '.jobs[0].parameters.repositoryId' "$caller")
[[ "$expected_id" =~ ^[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}$ ]]
git cat-file -e "$ref^{commit}"
template="$fixture/template.yml"
git show "$ref:examples/azure-pipelines/templates/monitor.yml" > "$template"
# Exercise the exact legacy GitHub pin and the new provider separately until adoption.
if [[ "$ref" == 74842b40a6a92f6c71654c9c0b6a3ff5e4738c96 ]]; then
    echo "f726bedcfef2bb8061931a16d43ef5950c033498da0e756969042d954b44e103  $template" | sha256sum -c -
    if [[ "$#" == 1 ]]; then
        bash "$0" "$1" --candidate
    else
        [[ "$2" == --candidate ]]
        git show HEAD:examples/azure-pipelines/templates/monitor.yml > "$template"
        cmp "$template" examples/azure-pipelines/templates/monitor.yml
        export UPKEEP_IMAGE="lhajoosten/upkeep-bot@$LOCAL_IMAGE"
    fi
else
    cmp "$template" examples/azure-pipelines/templates/monitor.yml
fi
guard="\${{ if ne(parameters.registryServiceConnection, '') }}"
yq -o=json '.' "$template" > "$fixture/provider.json"
jq -e --arg guard "$guard" '
  def auth($step): .jobs[0].steps[$step][$guard][0];
  .parameters[1] == {"name": "registryServiceConnection", "type": "string", "default": ""} and
  auth(1).inputs.command == "login" and auth(3).inputs.command == "logout" and
  auth(3).condition == "always()" and
  all(auth(1), auth(3); .task == "Docker@2" and .inputs.containerRegistry == "${{ parameters.registryServiceConnection }}")
' "$fixture/provider.json" >/dev/null
# Validate the provider's Azure parameter and environment contract before
# substituting local fixture values; no general template expansion is attempted.
[[ "$(yq -r '.parameters | length' "$template")" == 2 ]]
[[ "$(yq -r '.parameters[0].name' "$template")" == repositoryId ]]
[[ "$(yq -r '.parameters[0].type' "$template")" == string ]]
[[ "$(yq -r '[.jobs[0].steps[] | select(.bash)] | length' "$template")" == 1 ]]
env_value() { yq -r ".jobs[0].steps[] | select(.bash) | .env.$1" "$template"; }
[[ "$(env_value EXPECTED_ID)" == '${{ parameters.repositoryId }}' ]]
[[ "$(env_value REPOSITORY_ID)" == '$(Build.Repository.ID)' ]]
[[ "$(env_value SOURCE_SHA)" == '$(Build.SourceVersion)' ]]
[[ "$(env_value SOURCE_BRANCH)" == '$(Build.SourceBranch)' ]]
[[ "$(env_value CHECKOUT)" == '$(Build.SourcesDirectory)' ]]
[[ "$(env_value REPORT_DIR)" == '$(Build.ArtifactStagingDirectory)/upkeep-monitor-$(System.JobAttempt)' ]]
[[ "$(env_value UPKEEP_IMAGE)" == '$(UpkeepImage)' ]]
yq -er '.jobs[0].steps[] | select(.bash) | .bash' "$template" > "$job"
[[ -s "$job" ]]
export CHECKOUT="$fixture/repo" REPORT_DIR SOURCE_SHA
export REPOSITORY_ID="$expected_id" EXPECTED_ID="$expected_id" SOURCE_BRANCH=refs/heads/main
git init --quiet -b main "$CHECKOUT"
commit_fixture() {
    git -C "$CHECKOUT" add .
    git -C "$CHECKOUT" -c user.name=Fixture -c user.email=fixture@example.invalid commit --allow-empty --quiet -m fixture
    SOURCE_SHA=$(git -C "$CHECKOUT" rev-parse HEAD)
}

docker() {
    local -a args=()
    case "$1" in
        pull)
            [[ "$2" == "$UPKEEP_IMAGE" ]] && command docker image inspect "$LOCAL_IMAGE" >/dev/null
            ;;
        run)
            for arg in "$@"; do
                if [[ "$arg" == "$UPKEEP_IMAGE" ]]; then arg=$LOCAL_IMAGE; fi
                args+=("$arg")
            done
            if [[ -n "${RECORDED_CATALOG:-}" ]]; then
                command docker run --network=none -i "${args[@]:1}" --stdin \
                    --as-of 2025-01-01T00:00:00Z < "$RECORDED_CATALOG"
            else
                command docker "${args[@]}"
            fi
            ;;
        *) return 2 ;;
    esac
}
export -f docker

check_run() {
    local label=$1 expected_code=$2 status=$3 code=0
    REPORT_DIR="$fixture/$label"
    bash "$job" || code=$?
    [[ "$code" == "$expected_code" ]]
    jq -e --arg status "$status" '.status == $status' "$REPORT_DIR/summary.json" >/dev/null
    [[ -z "$(git -C "$CHECKOUT" status --porcelain)" ]]
}

commit_fixture
check_run healthy 0 no_updates
jq -e --arg sha "$SOURCE_SHA" --arg image "$UPKEEP_IMAGE" '.revision == $sha and .image == $image' "$REPORT_DIR/runtime.json" >/dev/null
check_run repeat 0 no_updates &
first=$!
check_run overlapping 0 no_updates
wait "$first"
echo '{}' > "$CHECKOUT/package.json"
commit_fixture
check_run missing-lock 4 partial
jq -e '.plan.inventory_diagnostics[0].code == "missing_lockfile"' "$REPORT_DIR/summary.json" >/dev/null
echo '{"dependencies":{"widget":"1.0.0"}}' > "$CHECKOUT/package.json"
echo '{"lockfileVersion":3,"packages":{"":{"dependencies":{"widget":"1.0.0"}},"node_modules/widget":{"version":"1.0.0"}}}' > "$CHECKOUT/package-lock.json"
echo '{"npm":{"widget":{"name":"widget","versions":{"1.0.1":{}},"time":{"1.0.1":"2024-12-01T00:00:00Z"}}}}' > "$fixture/catalog.json"
commit_fixture
RECORDED_CATALOG="$fixture/catalog.json" check_run available 0 updates_available
echo 'broken' > "$CHECKOUT/upkeep.yaml"
commit_fixture
check_run config 3 failed
SOURCE_SHA=0000000000000000000000000000000000000000
check_run wrong-revision 1 failed
jq -e '.stage == "checkout"' "$REPORT_DIR/summary.json" >/dev/null
EXPECTED_ID=bbbbbbbb-bbbb-cccc-dddd-eeeeeeeeeeee
check_run wrong-target 1 failed
jq -e '.stage == "target"' "$REPORT_DIR/summary.json" >/dev/null
bash scripts/check-azure-handoff.sh "$fixture"
echo 'Monitoring pipeline template replay passed.'
