#!/usr/bin/env bash
# Isolated processes, temporary storage and kernel-assigned loopback ports.
set -euo pipefail
cd "$(dirname "$0")/../.."
bin=target/${VISUALIS_PROFILE:-release}
tmp=$(mktemp -d)
cleanup() {
  local pid
  for pid in "${collector:-}" "${first:-}" "${second:-}"; do
    if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" || true; fi
  done
  rm -rf -- "$tmp"
}
trap cleanup EXIT
trap 'tail -20 "$tmp"/*.log >&2 || true' ERR
wait_for() {
  for _ in {1..120}; do if "$@"; then return 0; fi; sleep .1; done
  return 1
}
address() {
  wait_for grep -q 'listening on' "$1"
  awk '/listening on/{print $NF;exit}' "$1"
}
token=$(openssl rand -hex 32)
exp=demo-tensor
fixture=protocol/examples/$exp
a=$tmp/first/$exp
b=$tmp/second/$exp
for dir in "$a" "$b"; do
  mkdir -p "$dir"/{definitions,pending}
  cp "$fixture"/definition.json "$dir"/definitions/00000001.json
done
publish() {
  jq --arg id "$2" ".measurement_id=\$id | ${3:-.}" "$fixture/measurement.json" > "$1/pending/$2.tmp"
  mv "$1/pending/$2.tmp" "$1/pending/$2.json"
}
start_source() {
  : > "$tmp/$1.log"
  VISUALIS_HOST_MONITOR_SECONDS=0 VISUALIS_SPOOL="$tmp/$1" VISUALIS_SOURCE_TOKEN="$token" VISUALIS_SOURCE_BIND="${2:-127.0.0.1:0}" \
    "$bin"/visualis-source > "$tmp/$1.log" 2>&1 &
  printf -v "$1" '%d' "$!"
}
start_server() {
  : > "$tmp/server.log"
  VISUALIS_DATA_DIR="$tmp/state" VISUALIS_BIND=127.0.0.1:0 \
    "$bin"/visualis-server > "$tmp/server.log" 2>&1 &
  collector=$!
  server="http://$(address "$tmp/server.log")/api/v1"
}
api() { curl -fsS --max-time 4 "$server/$1" "${@:2}"; }
register() {
  api sources --json "$(jq -nc --arg token "$token" --arg url "http://$1" '{name:"Recovery",url:$url,token:$token}')" | jq -e .id >/dev/null
}
acked() { [[ ! -e "$1/pending/$2.json" ]]; }
failed() { api sources | jq -e 'any(.sources[]; .last_error!=null)' >/dev/null; }
count() { api "archives/$exp" | jq -e --argjson n "$1" '.measurements|length==$n' >/dev/null; }

# More than one full page of retained files. No invalid file may hide a
# valid one, including lexically later IDs and malformed names/symlinks.
for i in {001..101}; do printf '{' > "$a/pending/a$i.json"; done
for i in {001..101}; do printf '{"experiment_id":"%s","measurement_id":"b%s","definition_version":1}' "$exp" "$i" > "$a/pending/b$i.json"; done
printf '{}' > "$a/pending/bad name.json"
printf '{"experiment_id":"%s","measurement_id":"c","measurement_id":"c"}' "$exp" > "$a/pending/c.json"
ln -s "$fixture/measurement.json" "$a/pending/link.json"
truncate -s 1048577 "$a/pending/large.json"
# Small on disk but larger than both the wire document and page limits after serialization.
awk 'BEGIN {
  printf "{\"experiment_id\":\"demo-tensor\",\"measurement_id\":\"oversize\",\"datasets\":{\"progress\":["
  for (i=0;i<150000;i++) printf "1e12,"
  print "0]}}"
}' > "$a/pending/oversize.json"
cp "$fixture/measurement.json" "$a/pending/wrong.json"
publish "$a" z
publish "$a" z-1
start_source first
addr=$(address "$tmp/first.log")
source_api="http://$addr/api/v1/experiments/$exp"
source_http() { curl -fsS --max-time 4 -H "Authorization: Bearer $token" "$source_api/$1" "${@:2}"; }
source_http 'measurements?limit=100' | jq -e '.rejected>=100 and .next_after=="a100" and .measurements==[]'
# Reject the whole ACK before any deletion if inventory IDs are repeated or outside the batch.
for inventory in '["z","z"]' '["missing"]'; do
  [[ $(source_http ack --json "{\"ids\":[\"z\",\"z-1\"],\"inventory_ids\":$inventory}" \
      -o /dev/null -w '%{http_code}' 2>/dev/null || true) == 400 ]]
  test -f "$a/pending/z.json"
  test -f "$a/pending/z-1.json"
done
source_http 'measurements?after=link&limit=1' |
  jq -e '.rejected==1 and .measurements==[] and .next_after=="oversize"'
# Aborted transfer has no side effects.
if source_http 'measurements?after=b101' --max-filesize 16 >/dev/null 2>&1; then exit 1; fi
test -f "$a/pending/z.json"
start_server
api settings -X PATCH --json '{"poll_seconds":1}' | jq -e '.poll_seconds==1' >/dev/null
register "$addr"
wait_for acked "$a" z-1
wait_for failed
count 2
test "$(find "$a/pending" -name '*.json' | wc -l)" -eq 208
for _ in 1 2; do source_http ack --json '{"ids":["z"]}' | jq -e '.acknowledged==["z"]'; done

# A disconnected source leaves another source free to import.
kill "$first"; wait "$first"; first=""
publish "$b" independent
start_source second
register "$(address "$tmp/second.log")"
wait_for acked "$b" independent
count 3
# Recover after source and collector process loss, including an identical
# replay, a conflicting ID and another valid measurement on the same page.
kill -KILL "$collector"; wait "$collector" 2>/dev/null || true; collector=""
publish "$a" z
publish "$a" z-1 '.status="failed"'
publish "$a" zz
start_source first "$addr"
start_server
wait_for acked "$a" zz
test -f "$a/pending/z-1.json"
test ! -e "$a/pending/z.json"
count 4

# Simulate a producer violating definition immutability on its own source.
# New compatible versions still work, the conflicting one never receives ACK.
jq '.title="Changed"' "$fixture/definition.json" > "$b/definitions/conflict.tmp"
mv "$b/definitions/conflict.tmp" "$b/definitions/00000001.json"
jq '.version=2' "$fixture/definition.json" > "$b/definitions/next.tmp"
mv "$b/definitions/next.tmp" "$b/definitions/00000002.json"
publish "$b" conflict
publish "$b" next '.definition_version=2'
wait_for acked "$b" next
test -f "$b/pending/conflict.json"
count 5
echo "PASS: malformed pages, interrupted read, restart, retries, source isolation and conflicts"

# Archiving retains collection and survives restart.
api "experiments/$exp" -X PATCH --json '{"archived":true}' | jq -e '.archived'
publish "$b" while-archived '.definition_version=2'
wait_for acked "$b" while-archived
count 6
kill "$collector"; wait "$collector"; collector=""
start_server
api experiments | jq -e '.experiments[0].archived and .experiments[0].count==6'
# A deleted experiment must stay deleted after new source data and restart.
api "experiments/$exp" -X DELETE | jq -e --arg exp "$exp" '.deleted==[$exp]'
publish "$b" after-deletion '.definition_version=2'
kill "$collector"; wait "$collector"; collector=""
start_server
sleep 3
api experiments | jq -e '.experiments==[]'
api sources | jq -e 'all(.sources[]; .last_error==null)'
test -f "$b/pending/after-deletion.json"
echo "PASS: deleted identities survive restarts and cannot be reimported"
