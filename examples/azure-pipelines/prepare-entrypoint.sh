#!/usr/bin/env bash
# Run from the pinned provider checkout; all inputs are operator controlled.
set -euo pipefail
set +x
mkdir -p "$REPORT_DIR"
stage=target
container=''
finish() {
  local code=$?
  if [[ -n "$container" ]]; then docker rm -f "$container" >/dev/null 2>&1 || true; fi
  rm -f -- "$REPORT_DIR/upkeep"
  if (( code != 0 )); then
    jq -n --arg stage "$stage" --argjson code "$code" '{status:"failed",stage:$stage,exit_code:$code}' > "$REPORT_DIR/summary.json"
  fi
}
trap finish EXIT
[[ "$EXPECTED_ID" =~ ^[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}$ ]]
[[ "${EXPECTED_ID,,}" == "${REPOSITORY_ID,,}" ]]
[[ "$SOURCE_BRANCH" == refs/heads/main && "$SOURCE_SHA" =~ ^[0-9a-f]{40}$ ]]
[[ "$(git -C "$CHECKOUT" rev-parse HEAD)" == "$SOURCE_SHA" ]]
changes="$(git -c core.fsmonitor=false -C "$CHECKOUT" status --porcelain --untracked-files=all)"
[[ -z "$changes" ]]
[[ ! -L "$CHECKOUT/.upkeep" && ! -L "$CHECKOUT/.upkeep/azure.json" && -f "$CHECKOUT/.upkeep/azure.json" && $(stat -c %s "$CHECKOUT/.upkeep/azure.json") -le 65536 ]]
jq -e --arg id "${REPOSITORY_ID,,}" '(.repository_id | ascii_downcase) == $id and .branch == "main"' "$CHECKOUT/.upkeep/azure.json" >/dev/null
stage=inputs
[[ "$UPKEEP_IMAGE" =~ ^((ghcr|docker)\.io/)?lhajoosten/upkeep-bot@sha256:[0-9a-f]{64}$ ]]
[[ "$RESOLVER_IMAGE" =~ ^[a-zA-Z0-9][a-zA-Z0-9._:/-]*@sha256:[0-9a-f]{64}$ ]]
[[ "${ADVISORY_MODE:-false}" == true || "${ADVISORY_MODE:-false}" == false ]]
if [[ "${ADVISORY_MODE:-false}" == true ]]; then
  [[ "${SCANNER_IMAGE:-}" =~ ^[a-zA-Z0-9][a-zA-Z0-9._:/-]*@sha256:[0-9a-f]{64}$ ]]
fi
[[ "$CREATION_BUDGET" =~ ^(0|[1-9][0-9]?|100)$ ]]
[[ "$CACHE_BRANCH" == refs/heads/main && "$CACHE_RUN" =~ ^[0-9]+$ && "$CACHE_SHA" =~ ^[0-9a-f]{40}$ ]]
[[ -d "$CACHE" && ! -L "$CACHE" && ! -e "$ARTIFACT" ]]
jq -n --arg repository "$REPOSITORY_ID" --arg revision "$SOURCE_SHA" --arg branch "$SOURCE_BRANCH" --arg image "$UPKEEP_IMAGE" --arg resolver "$RESOLVER_IMAGE" --arg cache_run "$CACHE_RUN" --arg cache_revision "$CACHE_SHA" --arg cache_branch "$CACHE_BRANCH" --argjson budget "$CREATION_BUDGET" '{repository:$repository,revision:$revision,branch:$branch,image:$image,resolver_image:$resolver,cache_run:$cache_run,cache_revision:$cache_revision,cache_branch:$cache_branch,creation_budget:$budget}' > "$REPORT_DIR/runtime.json"
stage=pull
if [[ "${ADVISORY_MODE:-false}" == true ]]; then docker pull --platform linux/amd64 "$SCANNER_IMAGE" >/dev/null; fi
docker pull --platform linux/amd64 "$UPKEEP_IMAGE" >/dev/null
docker pull --platform linux/amd64 "$RESOLVER_IMAGE" >/dev/null
for image in "$UPKEEP_IMAGE" "$RESOLVER_IMAGE"; do
  [[ "$(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$image")" == linux/amd64 ]]
done
scanner_id=""
if [[ "${ADVISORY_MODE:-false}" == true ]]; then
  [[ "$(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$SCANNER_IMAGE")" == linux/amd64 ]]
  scanner_id="$(docker image inspect --format '{{.Id}}' "$SCANNER_IMAGE")"
  [[ "$scanner_id" =~ ^sha256:[0-9a-f]{64}$ ]]
  jq --arg image "$SCANNER_IMAGE" --arg id "$scanner_id" '. + {scanner_image:$image,scanner_image_id:$id}' "$REPORT_DIR/runtime.json" > "$REPORT_DIR/runtime.tmp"
  mv -- "$REPORT_DIR/runtime.tmp" "$REPORT_DIR/runtime.json"
fi
resolver_id="$(docker image inspect --format '{{.Id}}' "$RESOLVER_IMAGE")"
[[ "$resolver_id" =~ ^sha256:[0-9a-f]{64}$ ]]
jq --arg resolver_id "$resolver_id" '. + {resolver_image_id:$resolver_id}' "$REPORT_DIR/runtime.json" > "$REPORT_DIR/runtime.tmp"
mv -- "$REPORT_DIR/runtime.tmp" "$REPORT_DIR/runtime.json"
container="$(docker create --platform linux/amd64 "$UPKEEP_IMAGE")"
docker cp "$container:/usr/local/bin/upkeep" "$REPORT_DIR/upkeep"
docker rm "$container" >/dev/null
container=''
chmod 700 "$REPORT_DIR/upkeep"
monitor_args=()
prepare_args=()
if [[ "${ADVISORY_MODE:-false}" == true ]]; then
  stage=scan
  "$REPORT_DIR/upkeep" advisory-scan --path "$CHECKOUT" --scanner-image "$scanner_id" --output "$REPORT_DIR/trivy.json" 2> "$REPORT_DIR/diagnostics.log"
  monitor_args+=(--trivy-report "$REPORT_DIR/trivy.json")
  prepare_args+=(--scanner-image "$scanner_id")
fi
stage=monitor
"$REPORT_DIR/upkeep" monitor --path "$CHECKOUT" --target "$REPOSITORY_ID" "${monitor_args[@]}" > "$REPORT_DIR/monitor.json" 2>> "$REPORT_DIR/diagnostics.log"
jq -e --arg target "$REPOSITORY_ID" '.mode == "report_only" and .target == $target and (.status == "updates_available" or .status == "no_updates") and (.plan | type == "object")' "$REPORT_DIR/monitor.json" >/dev/null
stage=prepare
"$REPORT_DIR/upkeep" azure-prepare-run --path "$CHECKOUT" --plan "$REPORT_DIR/monitor.json" --resolver-image "$resolver_id" --resolver-cache "$CACHE" --creation-budget "$CREATION_BUDGET" --output "$ARTIFACT" "${prepare_args[@]}" >> "$REPORT_DIR/diagnostics.log" 2>&1
[[ -f "$ARTIFACT/run.json" && ! -L "$ARTIFACT/run.json" ]]
rm -f "$REPORT_DIR/upkeep"
jq -n '{status:"success"}' > "$REPORT_DIR/summary.json"
