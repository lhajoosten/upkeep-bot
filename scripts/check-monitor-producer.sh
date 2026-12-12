#!/usr/bin/env bash
# Replay the exact Azure build and timeline gate without calling a service.
set -euo pipefail
export REPLAY="$1"
mkdir "$REPLAY"
yq -er '.steps[2].bash' "$2" > "$REPLAY/check.sh"
export COLLECTION=https://dev.azure.com/fixture/ PROJECT_ID=bbbbbbbb-bbbb-cccc-dddd-eeeeeeeeeeee PRODUCER_ID=18
export PATH="$REPLAY:$PATH"
cat > "$REPLAY/curl" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
[[ "$1" == -q && "$*" != *fixture-token* && ! -v BUILD_READ_TOKEN ]]
[[ "$(cat)" == 'Authorization: Bearer fixture-token' ]]
url="https://dev.azure.com/fixture/bbbbbbbb-bbbb-cccc-dddd-eeeeeeeeeeee/_apis/build/builds/53"
case "${!#}" in
  "$url?api-version=7.1") resource=build ;;
  "$url/timeline?api-version=7.1") resource=timeline ;;
  *) exit 1 ;;
esac
[[ " $* " == *' --proto =https --max-redirs 0 '* && " $* " == *' --header @- '* ]]
[[ " $* " != *' --location'* && " $* " != *' -L'* ]]
while [[ "$1" != --output ]]; do shift; done
cp "$REPLAY/$resource" "$2"
echo "$resource" >> "$REPLAY/requests"
printf '%s' "${HTTP_STATUS:-200}"
STUB
chmod +x "$REPLAY/curl"

jq -n --arg repo "$REPOSITORY_ID" --arg sha "$SOURCE_SHA" '
  {id:53, definition:{id:18}, repository:{id:$repo}, sourceBranch:"refs/heads/main",
   sourceVersion:$sha, result:"succeeded", status:"completed"}
' > "$REPLAY/build"
jq -n '{records:[{type:"Stage"}, {type:"Job", name:"Monitor dependencies",
  identifier:"UpkeepMonitor.__default", state:"completed", result:"succeeded", attempt:2}]}' > "$REPLAY/timeline"

verify() {
  BUILD_READ_TOKEN=fixture-token bash "$REPLAY/check.sh" > "$REPLAY/output" 2>&1
}
refuse() {
  if verify; then echo 'Unverified producer was accepted' >&2; exit 1; fi
  if grep -Eq 'fixture-token|task.setvariable' "$REPLAY/output"; then exit 1; fi
}
verify
grep -Fxq '##vso[task.setvariable variable=UpkeepMonitorAttempt;isReadOnly=true]2' "$REPLAY/output"
[[ "$(cat "$REPLAY/requests")" == $'timeline\nbuild' ]]
: > "$REPLAY/requests"
COLLECTION=https://dev.azure.com.invalid/fixture/ refuse
PROJECT_ID=../other refuse
PRODUCER_RUN=53/other refuse
[[ ! -s "$REPLAY/requests" ]]
HTTP_STATUS=302 refuse
HTTP_STATUS=403 refuse
for field in '.status="inProgress"' '.result="failed"' '.definition.id=19' '.id=52' \
             '.repository.id="other"' '.sourceVersion="stale"' '.sourceBranch="refs/heads/dev"'; do
  cp "$REPLAY/build" "$REPLAY/original"
  jq "$field" "$REPLAY/original" > "$REPLAY/build"
  refuse
  mv "$REPLAY/original" "$REPLAY/build"
done
for field in '.records[1].state="inProgress"' '.records[1].result="failed"' \
             '.records[1].identifier="Other"' '.records[1].attempt=null' \
             '.records=[]' '.records += [.records[1]]'; do
  cp "$REPLAY/timeline" "$REPLAY/original"
  jq "$field" "$REPLAY/original" > "$REPLAY/timeline"
  refuse
  mv "$REPLAY/original" "$REPLAY/timeline"
done
