#!/usr/bin/env bash
# Invoked only from the pinned provider checkout, with operator-supplied environment.
set -euo pipefail
set +x
mkdir -p "$REPORT_DIR"
stage=target
finish() {
  local code=$?
  if (( code != 0 )) && [[ ! -f "$REPORT_DIR/summary.json" ]]; then
    jq -n --arg stage "$stage" --argjson code "$code" '{status:"failed",stage:$stage,exit_code:$code}' > "$REPORT_DIR/summary.json"
  fi
}
trap finish EXIT
[[ "$EXPECTED_ID" =~ ^[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}$ ]]
[[ "${EXPECTED_ID,,}" == "${REPOSITORY_ID,,}" ]]
[[ "$SOURCE_BRANCH" == refs/heads/main && "$PRODUCER_BRANCH" == "$SOURCE_BRANCH" ]]
[[ "$PRODUCER_RUN" =~ ^[1-9][0-9]*$ ]]
[[ "$SOURCE_SHA" =~ ^[0-9a-f]{40}$ && "$PRODUCER_SHA" == "$SOURCE_SHA" ]]
[[ "$(git -C "$CHECKOUT" rev-parse HEAD)" == "$SOURCE_SHA" ]]
stage=runtime
[[ "$UPKEEP_IMAGE" =~ ^((ghcr|docker)\.io/)?lhajoosten/upkeep-bot@sha256:[0-9a-f]{64}$ ]]
[[ "$OPERATION" == report_only || "$OPERATION" == publish ]]
# Inputs are a restricted artifact. Prevent paths from escaping its mount and
# require the target and checkout to be the operator-owned fixed locations.
stage=evidence
[[ -d "$ARTIFACT" && ! -L "$ARTIFACT" ]]
[[ -z "$(find "$ARTIFACT" -mindepth 1 -maxdepth 1 ! -type f -print -quit)" ]]
[[ -f "$ARTIFACT/run.json" && $(stat -c %s "$ARTIFACT/run.json") -le 1048576 ]]
[[ ! -L "$CHECKOUT/.upkeep" && ! -L "$CHECKOUT/.upkeep/azure.json" ]]
[[ -f "$CHECKOUT/.upkeep/azure.json" && $(stat -c %s "$CHECKOUT/.upkeep/azure.json") -le 65536 ]]
jq -e --arg id "${REPOSITORY_ID,,}" '.repository_id | ascii_downcase == $id' "$CHECKOUT/.upkeep/azure.json" >/dev/null
jq -e '.branch == "main"' "$CHECKOUT/.upkeep/azure.json" >/dev/null
jq -e '
  (.target == "/workspace/.upkeep/azure.json") and (.path == "/workspace") and
  (.creation_budget | type == "number" and floor == . and . >= 0 and . <= 100) and
  (.candidates | type == "array" and length <= 100 and all(.[ ];
    (.report | type == "string" and test("\\A/evidence/[a-zA-Z0-9][a-zA-Z0-9._-]*\\z")) and
    (.patch | type == "string" and test("\\A/evidence/[a-zA-Z0-9][a-zA-Z0-9._-]*\\z"))))
' "$ARTIFACT/run.json" >/dev/null
while IFS= read -r path; do
  file="$ARTIFACT/${path#/evidence/}"
  [[ -f "$file" && ! -L "$file" && $(stat -c %s "$file") -le 16777216 ]]
done < <(jq -r '.candidates[] | .report, .patch' "$ARTIFACT/run.json")
while IFS= read -r path; do
  file="$ARTIFACT/${path#/evidence/}"
  [[ $(stat -c %s "$file") -le 1048576 ]]
  jq -e --arg sha "$SOURCE_SHA" '.base_revision == $sha and (.files | type == "object" and any(.[]; .content != null))' "$file" >/dev/null
done < <(jq -r '.candidates[].report' "$ARTIFACT/run.json")
jq -n --arg repository "$REPOSITORY_ID" --arg revision "$SOURCE_SHA" --arg branch "$SOURCE_BRANCH" --arg producer "$PRODUCER_RUN" --arg image "$UPKEEP_IMAGE" --arg operation "$OPERATION" '{repository:$repository,revision:$revision,branch:$branch,producer_run:$producer,image:$image,operation:$operation}' > "$REPORT_DIR/runtime.json"
stage=pull
docker pull "$UPKEEP_IMAGE"
stage=run
runner_uid="$(id -u)"
[[ "$runner_uid" != 0 ]]
# Keep owner-only prepared evidence readable without changing its permissions.
args=(run --rm --user "$runner_uid:$(id -g)" --pull=never --read-only --cap-drop ALL --security-opt no-new-privileges --memory 768m --cpus 2 --pids-limit 64 --tmpfs /tmp:rw,noexec,nosuid,size=128m --mount "type=bind,src=$CHECKOUT,dst=/workspace,readonly" --mount "type=bind,src=$ARTIFACT,dst=/evidence,readonly")
command=(azure-run --run /evidence/run.json)
if [[ "$OPERATION" == publish ]]; then
  : "${UPKEEP_AZURE_TOKEN:?token required for publication}"
  args+=(--env UPKEEP_AZURE_TOKEN --env UPKEEP_AZURE_REPOSITORY_ID --env UPKEEP_AZURE_TARGET_REF --env UPKEEP_AZURE_BOT_ID)
  command+=(--publish)
else
  args+=(--network=none)
fi
code=0
docker "${args[@]}" "$UPKEEP_IMAGE" "${command[@]}" > "$REPORT_DIR/output.tmp" 2> "$REPORT_DIR/diagnostics.log" || code=$?
if jq -se --arg mode "$OPERATION" 'length == 1 and (.[0] | .mode == $mode and (.candidates | type == "array"))' "$REPORT_DIR/output.tmp" >/dev/null; then
  mv -- "$REPORT_DIR/output.tmp" "$REPORT_DIR/summary.json"
else
  rm -f -- "$REPORT_DIR/output.tmp"
  if (( code == 0 )); then code=1; fi
fi
exit "$code"
