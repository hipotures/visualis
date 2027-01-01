#!/usr/bin/env bash
# Isolated end-to-end test. Never touches a production spool or database.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
mkdir -p tmp
work="$(mktemp -d "$root/tmp/visualis-smoke.XXXXXX")"
source_pid="" server_pid=""
cleanup() {
  [[ -z "$source_pid" ]] || kill "$source_pid" 2>/dev/null || true
  [[ -z "$server_pid" ]] || kill "$server_pid" 2>/dev/null || true
  [[ -z "$source_pid" ]] || wait "$source_pid" 2>/dev/null || true
  [[ -z "$server_pid" ]] || wait "$server_pid" 2>/dev/null || true
  rm -rf -- "$work"
}
trap cleanup EXIT
trap 'cat "$work/source.log" "$work/server.log" >&2 || true' ERR
source_token="$(openssl rand -hex 32)"
bin="target/${VISUALIS_PROFILE:-release}"
exp=demo-tensor
id=sample-000001
spool="$work/spool/$exp"
mkdir -p "$spool/definitions" "$spool/pending"
cp protocol/examples/demo-tensor/definition.json "$spool/definitions/00000001.json"
cp protocol/examples/demo-tensor/measurement.json "$spool/pending/$id.json"
wait_for(){ for _ in {1..30}; do if "$@"; then return 0; fi; sleep 1; done; return 1; }
source_get(){ curl -fsS --max-time 3 -H "Authorization: Bearer $source_token" "$source_url/api/v1/$1"; }
server_get(){ curl -fsS --max-time 3 "$server_url/api/v1/$1"; }
server_json(){ local method="$1" path="$2" payload="$3";curl -fsS --max-time 3 -X "$method" -H 'Content-Type: application/json' --data "$payload" "$server_url/api/v1/$path"; }
source_health(){ curl -fsS --max-time 3 "$source_url/health" >/dev/null 2>&1; }
server_health(){ curl -fsS --max-time 3 "$server_url/health/ready" >/dev/null 2>&1; }
start_server(){
  # Discard the previous listener address before forking the replacement.
  : >"$work/server.log"
  VISUALIS_DATA_DIR="$work/state" VISUALIS_BIND=127.0.0.1:0 HOMESTACK_HEARTBEAT_SECONDS=10 "$bin/visualis-server" >"$work/server.log" 2>&1 &
  server_pid=$!
  wait_for grep -q 'listening on' "$work/server.log"
  server_url="http://$(awk '/listening on/{print $NF;exit}' "$work/server.log")"
  wait_for server_health
}
VISUALIS_HOST_MONITOR_SECONDS=0 VISUALIS_SOURCE_TOKEN="$source_token" VISUALIS_SPOOL="$work/spool" VISUALIS_SOURCE_BIND=127.0.0.1:0 "$bin/visualis-source" >"$work/source.log" 2>&1 &
source_pid=$!
wait_for grep -q 'listening on' "$work/source.log"
source_url="http://$(awk '/listening on/{print $NF;exit}' "$work/source.log")"
wait_for source_health
[[ "$(curl -s -o /dev/null -w '%{http_code}' "$source_url/api/v1/experiments")" == 401 ]]
source_get "experiments/$exp/measurements" | jq -e '.measurements|length==1'
source_get "experiments/$exp/measurements" | jq -e '.measurements|length==1'
test -f "$spool/pending/$id.json"
start_server
server_get settings | jq -e '.poll_seconds==10'
[[ "$(curl -s -o /dev/null -w '%{http_code}' -X PATCH -H 'Content-Type: application/json' --data '{"poll_seconds":0}' "$server_url/api/v1/settings")" == 400 ]]
[[ "$(curl -s -o /dev/null -w '%{http_code}' -X PATCH -H 'Content-Type: application/json' --data '{"poll_seconds":3601}' "$server_url/api/v1/settings")" == 400 ]]
server_json PATCH settings '{"poll_seconds":1}' | jq -e '.poll_seconds==1'
curl -fsS --max-time 3 "$server_url/" > "$work/live.html"
revision=$(sed -n 's/^<meta name="visualis-ui-revision" content="\([0-9a-f]\{16\}\)">$/\1/p' "$work/live.html")
[[ $revision =~ ^[0-9a-f]{16}$ ]]
curl -fsS --max-time 3 -D "$work/response.headers" -o /dev/null "$server_url/api/v1/experiments"
tr -d '\r' < "$work/response.headers" | grep -Fx "x-visualis-ui-revision: $revision"
curl -fsS "$server_url/" > "$work/home.html"
grep -q 'data-shell="live"' "$work/home.html"
curl -fsS "$server_url/live/lists.js" | cmp - web/live/lists.js
curl -fsS "$server_url/assets/shell.js" > "$work/shell.js"
grep -q 'visualis-brand-icon' "$work/shell.js"
curl -fsS "$server_url/assets/shell.css" > "$work/shell.css"
curl -fsS "$server_url/assets/favicon.svg" -o "$work/favicon.svg" -w "%{content_type}\n" | grep -Fx "image/svg+xml"
cmp web/assets/favicon.svg "$work/favicon.svg"
curl -fsS "$server_url/assets/logo.svg" -o "$work/logo.svg" -w "%{content_type}\n" | grep -Fx "image/svg+xml"
cmp web/assets/logo.svg "$work/logo.svg"
grep -q 'tm-content-narrow' "$work/shell.css"
created="$(server_json POST sources "$(jq -nc --arg url "$source_url" --arg token "$source_token" '{name:"CI fixture",url:$url,token:$token}')")"
source_id="$(jq -er .id <<< "$created")"
gone(){ test ! -f "$spool/pending/$id.json"; }
wait_for gone
server_get "archives/$exp" | jq -e '.measurements|length==1'
# Lost ACK/retry simulation: same payload reappears, archive stays unique.
cp protocol/examples/demo-tensor/measurement.json "$spool/pending/$id.tmp"
mv "$spool/pending/$id.tmp" "$spool/pending/$id.json"
wait_for gone
server_get "archives/$exp" | jq -e '.measurements|length==1'
# A reused ID with different payload must not be deleted.
jq '.datasets.progress[0].rank=999' protocol/examples/demo-tensor/measurement.json > "$spool/pending/$id.tmp"
mv "$spool/pending/$id.tmp" "$spool/pending/$id.json"
rejected(){ server_get sources | jq -e '.sources[0].last_error != null' >/dev/null; }
wait_for rejected
test -f "$spool/pending/$id.json"
server_get "archives/$exp" | jq -e '.measurements[0].datasets.progress[0].rank != 999'
# Window after the only observation includes its original snapshot baseline.
server_get "archives/$exp?since_ms=1796991000000" | jq -e '.measurements|length<=1'
server_json DELETE "sources/$source_id" '{}' | jq -e .ok
server_get "archives/$exp" | jq -e '.measurements|length==1'
server_get settings | jq -e '.poll_seconds==1'
server_json PATCH settings '{"poll_seconds":10}' | jq -e '.poll_seconds==10'
server_json PUT "experiments/$exp/tags/review" '{}' | jq -e '.tags==["review"]'
kill "$server_pid"; wait "$server_pid"; server_pid=""
start_server
server_get "archives/$exp" | jq -e '.measurements|length==1'
server_get experiments | jq -e '.experiments[0].tags==["review"] and .experiments[0].session_tags==[]'
server_get settings | jq -e '.poll_seconds==10'
curl -fsS "$server_url/.well-known/homestack/status" | jq -e '.schema==3 and .status=="pass" and .process_rss_bytes>0'
echo "PASS: immutable reads, durable ACK, deduplication, conflict retention, source removal, restart, HomeStack status"
