#!/usr/bin/env bash
# Called by rehearse-monitor.sh with real producer artifacts. No service credentials.
set -euo pipefail
fixture=${1:?missing monitor replay directory}
examples=examples/azure-pipelines
consumer="$examples/monitor-consumer.yml"
manual="$examples/upkeep.yml"
yq -o=json '.' "$consumer" | jq -e '
  .resources.pipelines == [{
    pipeline:"monitoring",source:"upkeep-monitor",branch:"refs/heads/main",
    trigger:{branches:{include:["refs/heads/main"]}}}] and
  (.steps | length == 5) and .steps[0].checkout == "none" and .steps[1].download == "monitoring" and
  .steps[2].env.BUILD_READ_TOKEN == "$(System.AccessToken)" and
  .steps[2].env.PRODUCER_ID == "$(resources.pipeline.monitoring.pipelineID)" and
  .steps[2].env.PRODUCER_RUN == "$(resources.pipeline.monitoring.runID)" and
  .steps[3].env.VERIFIED_ATTEMPT == "$(UpkeepMonitorAttempt)" and
  ([.. | strings | select(contains("System.AccessToken"))] | length == 1) and
  .steps[3].env.PRODUCER_RUN == "$(resources.pipeline.monitoring.runID)" and
  .steps[3].env.PRODUCER_SHA == "$(resources.pipeline.monitoring.sourceCommit)" and
  .steps[3].env.PRODUCER_BRANCH == "$(resources.pipeline.monitoring.sourceBranch)" and
  .steps[3].env.DOWNLOAD == "$(Pipeline.Workspace)/monitoring" and
  .steps[3].env.RECEIPT == .steps[4].publish and .steps[4].condition == "succeeded()" and
  (.steps[3].bash | test("docker|cargo|rustc|UPKEEP_AZURE_TOKEN") | not)
' >/dev/null

# Neither side of the handoff should rebuild Upkeep on a cold hosted agent.
if grep -nE '(^|[[:space:]])(cargo|rustc|docker[[:space:]]+(build|buildx))([[:space:]]|$)' \
    "$examples"/*.yml "$examples"/templates/*.yml "$examples"/*-entrypoint.sh; then
  echo 'Unexpected consumer compilation or image build' >&2
  exit 1
fi

# All delivery jobs share an optional read-only Docker service connection.
guard="\${{ if ne(parameters.registryConnection, '') }}"
for file in "$manual" "$examples/templates/prepare.yml" "$examples/templates/run.yml"; do
  yq -o=json '.' "$file" | jq -e --arg guard "$guard" '
    any(.parameters[]; .name == "registryConnection" and .type == "string" and .default == "") and
    ([(.steps // .jobs[0].steps)[] | .[$guard][]?] as $auth |
      [$auth[].inputs.command] == ["login", "logout"] and $auth[1].condition == "always()" and
      all($auth[]; .task == "Docker@2" and .inputs.containerRegistry == "${{ parameters.registryConnection }}"))
  ' >/dev/null
done

yq -o=json '.' "$manual" | jq -e --arg guard "$guard" '
  .steps[3][$guard][0].inputs.command == "login" and
  (.steps[4].bash | contains("docker pull")) and
  .steps[5][$guard][0].inputs.command == "logout" and
  .steps[6].task == "AzureCLI@3" and (.steps[6].inputs.inlineScript | contains("--pull=never"))
' >/dev/null

check="$fixture/consume.sh"
yq -er '.steps[3].bash' "$consumer" > "$check"
export DOWNLOAD="$fixture/download" RECEIPT="$fixture/receipt"
export PRODUCER_RUN=53 PRODUCER_BRANCH=refs/heads/main SOURCE_BRANCH=refs/heads/main
export SOURCE_SHA PRODUCER_SHA REPOSITORY_ID UPKEEP_IMAGE
SOURCE_SHA=$(jq -er '.revision' "$fixture/healthy/runtime.json")
PRODUCER_SHA=$SOURCE_SHA
REPOSITORY_ID=$(jq -er '.repository' "$fixture/healthy/runtime.json")
UPKEEP_IMAGE=$(jq -er '.image' "$fixture/healthy/runtime.json")
bash scripts/check-monitor-producer.sh "$fixture/producer" "$consumer"
export VERIFIED_ATTEMPT=2
mkdir "$DOWNLOAD"
cp -R "$fixture/healthy" "$DOWNLOAD/upkeep-monitor-2"
bash "$check"
jq -e --arg hash "$(sha256sum "$fixture/healthy/summary.json" | cut -d' ' -f1)" '
  .producer_run == "53" and .producer_attempt == 2 and .summary_sha256 == $hash and
  .status == "no_updates" and .mode == "report_only"
' "$RECEIPT/receipt.json" >/dev/null
RECEIPT="$fixture/repeated"
bash "$check"
cmp "$fixture/receipt/receipt.json" "$RECEIPT/receipt.json"

# A failed or incomplete newer attempt cannot silently reuse the earlier success.
latest="$DOWNLOAD/upkeep-monitor-10"
RECEIPT="$fixture/rejected"
reject() {
  if env "$@" bash "$check"; then echo "Unsafe handoff accepted" >&2; exit 1; fi
  [[ ! -e "$RECEIPT" ]]
}
# Only attempt 2 published. A retry failing before publication must not reuse it.
reject VERIFIED_ATTEMPT=3
reject VERIFIED_ATTEMPT=
cp -R "$fixture/healthy" "$latest"
reject  # Newer directory disagrees with Azure.
VERIFIED_ATTEMPT=10
reject PRODUCER_RUN=bad
reject PRODUCER_SHA=1111111111111111111111111111111111111111
reject PRODUCER_BRANCH=refs/heads/other
reject REPOSITORY_ID=aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee
reject UPKEEP_IMAGE="ghcr.io/lhajoosten/upkeep-bot@sha256:$(printf 'a%.0s' {1..64})"
cp "$fixture/missing-lock/summary.json" "$latest/summary.json"
reject
rm "$latest/summary.json"
reject
ln -s "$fixture/healthy/summary.json" "$latest/summary.json"
reject
rm "$latest/summary.json"
truncate -s 16777217 "$latest/summary.json"
reject
cat "$fixture/healthy/summary.json" "$fixture/healthy/summary.json" > "$latest/summary.json"
reject
jq '.plan.entries=[{action:"incomplete"}]' "$fixture/healthy/summary.json" > "$latest/summary.json"
reject
jq '.status="updates_available" | .candidates=1' "$fixture/healthy/summary.json" > "$latest/summary.json"
reject
cp "$fixture/available/"{runtime,summary}.json "$latest/"
reject  # Newer report belongs to a different source commit.
SOURCE_SHA=$(jq -er '.revision' "$latest/runtime.json")
PRODUCER_SHA=$SOURCE_SHA
bash "$check"
jq -e '.producer_attempt == 10 and .status == "updates_available" and .proposals == 1' "$RECEIPT/receipt.json" >/dev/null

# Exercise the exact preflight used before the manual job can access either connection.
check="$fixture/manual.sh"
yq -er '.steps[2].bash' "$manual" > "$check"
export BUILD_REASON=Manual ARTIFACT="$fixture/evidence" CHECKOUT="$fixture/repo"
SOURCE_SHA=$(git -C "$CHECKOUT" rev-parse HEAD)
PRODUCER_SHA=$SOURCE_SHA
RECEIPT="$fixture/unused"
mkdir -p "$ARTIFACT" "$CHECKOUT/.upkeep"
jq -n --arg id "$REPOSITORY_ID" '{repository_id:$id,branch:"main"}' > "$CHECKOUT/.upkeep/azure.json"
echo fixture > "$ARTIFACT/update.patch"
jq -n --arg sha "$SOURCE_SHA" --arg digest "$(sha256sum "$ARTIFACT/update.patch" | cut -d' ' -f1)" \
  '{schema_version:1,base_revision:$sha,patch_sha256:$digest,files:{"package.json":{content:"{}"}}}' > "$ARTIFACT/prepared.json"
bash "$check"
reject BUILD_REASON=Schedule
reject PRODUCER_SHA=1111111111111111111111111111111111111111
reject UPKEEP_IMAGE=ghcr.io/lhajoosten/upkeep-bot:edge
reject REPOSITORY_ID=aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee
echo changed >> "$ARTIFACT/update.patch"
reject
echo 'Monitoring completion and manual delivery handoff checks passed.'
