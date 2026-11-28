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
# Resolve the same repository alias, path and immutable commit selected by the caller.
[[ "$(yq -r '.resources.repositories | length' "$caller")" == 1 ]]
[[ "$(yq -r '.resources.repositories[0].repository' "$caller")" == upkeep ]]
[[ "$(yq -r '.resources.repositories[0].type' "$caller")" == github ]]
[[ "$(yq -r '.resources.repositories[0].name' "$caller")" == lhajoosten/upkeep-bot ]]
ref=$(yq -r '.resources.repositories[0].ref' "$caller")
[[ "$ref" =~ ^[0-9a-f]{40}$ && ! "$ref" =~ ^0+$ ]]
template=$(yq -r '.jobs[0].template' "$caller")
[[ "$template" == *@upkeep ]]
path=${template%@upkeep}
[[ "$path" == /examples/azure-pipelines/templates/monitor.yml ]]
path=${path#/}
git cat-file -e "$ref^{commit}"
git show "$ref:$path" > "$fixture/template.yml"
# Validate the narrow Azure parameter and environment contract before substituting
# local fixture values. This does not attempt general Azure template expansion.
[[ "$(yq -r '.jobs | length' "$caller")" == 1 ]]
[[ "$(yq -r '.jobs[0].parameters | length' "$caller")" == 1 ]]
expected_id=$(yq -er '.jobs[0].parameters.repositoryId' "$caller")
[[ "$expected_id" =~ ^[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}$ ]]
[[ "$(yq -r '.parameters | length' "$fixture/template.yml")" == 1 ]]
[[ "$(yq -r '.parameters[0].name' "$fixture/template.yml")" == repositoryId ]]
[[ "$(yq -r '.parameters[0].type' "$fixture/template.yml")" == string ]]
[[ "$(yq -r '[.jobs[0].steps[] | select(.bash)] | length' "$fixture/template.yml")" == 1 ]]
env_value() { yq -r ".jobs[0].steps[] | select(.bash) | .env.$1" "$fixture/template.yml"; }
[[ "$(env_value EXPECTED_ID)" == '${{ parameters.repositoryId }}' ]]
[[ "$(env_value REPOSITORY_ID)" == '$(Build.Repository.ID)' ]]
[[ "$(env_value SOURCE_SHA)" == '$(Build.SourceVersion)' ]]
[[ "$(env_value SOURCE_BRANCH)" == '$(Build.SourceBranch)' ]]
[[ "$(env_value CHECKOUT)" == '$(Build.SourcesDirectory)' ]]
[[ "$(env_value REPORT_DIR)" == '$(Build.ArtifactStagingDirectory)/upkeep-monitor-$(System.JobAttempt)' ]]
[[ "$(env_value UPKEEP_IMAGE)" == '$(UpkeepImage)' ]]
# Changes to the provider job need a new reachable pin before they can be rehearsed.
cmp "$fixture/template.yml" "$path"
yq -er '.jobs[0].steps[] | select(.bash) | .bash' "$fixture/template.yml" > "$job"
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
            command docker "${args[@]}"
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
echo 'broken' > "$CHECKOUT/upkeep.yaml"
commit_fixture
check_run config 3 failed
SOURCE_SHA=0000000000000000000000000000000000000000
check_run wrong-revision 1 failed
jq -e '.stage == "checkout"' "$REPORT_DIR/summary.json" >/dev/null
EXPECTED_ID=bbbbbbbb-bbbb-cccc-dddd-eeeeeeeeeeee
check_run wrong-target 1 failed
jq -e '.stage == "target"' "$REPORT_DIR/summary.json" >/dev/null
echo 'Monitoring pipeline template replay passed.'
