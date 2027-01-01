#!/usr/bin/env bash
# Exercise the installed CLI interface against an isolated source and collector.
set -euo pipefail
cd "$(dirname "$0")/../.."
bin=$PWD/target/${VISUALIS_PROFILE:-release}
tmp=$(mktemp -d)
cleanup() {
  local pid
  for pid in "${collector:-}" "${source_pid:-}"; do
    if [[ -n $pid ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" || true; fi
  done
  rm -rf -- "$tmp"
}
trap cleanup EXIT
trap 'tail -20 "$tmp"/*.log >&2 || true' ERR
export HOME=$tmp/home VISUALIS_SPOOL=$tmp/spool
mkdir -p "$HOME/.local/bin"
ln -s "$bin/visualis-protocol" "$HOME/.local/bin/"
cli() { bash scripts/visualis "$@"; }
reject() {
  if cli "$@" >"$tmp/error.log" 2>&1; then echo "Unexpected acceptance of $*" >&2; exit 1; fi
}
fixture=protocol/examples/demo-tensor
jq '.session={id:"test",title:"Test",group_id:"g",group_title:"Group",planned_trials:2}
  | .run={budget_s:120,work_id:"same-work"}
  | .datasets[0].dimensions+=[{id:"wall",type:"number",unit:"s"}]' "$fixture/definition.json" > "$tmp/template"
x=$(cli start "$tmp/template")
xdef=$VISUALIS_SPOOL/$x/definitions/00000001.json
cp "$xdef" "$tmp/original"
for field in id title group_id group_title planned_trials; do
  jq --arg field "$field" '.session[$field]=(if $field=="planned_trials" then 9 else "bad" end)' "$tmp/template" > "$tmp/bad"
  reject start "$tmp/bad" --resume "$x"
done
reject start "$tmp/template" --resume "$x" --work-id other
reject start "$tmp/template" --resume "$x" --elapsed rank
reject start "$tmp/template" --resume missing
reject start "$tmp/template" --resume "$x" --session different
[[ $(find "$VISUALIS_SPOOL" -mindepth 1 -maxdepth 1 -type d | wc -l) == 1 ]]
jq 'del(.session) | .widgets[0].title="New layout"' "$tmp/template" > "$tmp/next"
y=$(cli start "$tmp/next" --resume "$x" --budget-s 60)
ydef=$VISUALIS_SPOOL/$y/definitions/00000001.json
jq -e --arg x "$x" --slurpfile old "$xdef" '.session==$old[0].session and .continuation=={from:$x,elapsed:["wall"]} and .run.budget_s==60' "$ydef"
cmp "$tmp/original" "$xdef"
jq '.session.id="elsewhere"' "$tmp/template" > "$tmp/other"
other=$(cli start "$tmp/other")
reject link "$other" --resume "$x"
test ! -e "$VISUALIS_SPOOL/$other/definitions/00000002.json"
z=$(cli start "$tmp/template" --resume)
jq -e --arg y "$y" '.continuation.from==$y' "$VISUALIS_SPOOL/$z/definitions/00000001.json"
reject link "$z" --resume "$x"
last=$(cli start "$tmp/template")
cli link "$last" --resume "$z"
jq -e --arg z "$z" '.continuation.from==$z and .version==2' "$VISUALIS_SPOOL/$last/definitions/00000002.json"
reject start "$fixture/definition.json" --resume
reject link "$last" --resume "$x"
# A compatible latest layout cannot hide an older dataset with different units.
mkdir -p "$VISUALIS_SPOOL/retired/definitions"
retired=$VISUALIS_SPOOL/retired/definitions
jq '.experiment_id="retired" | .datasets[2].dimensions[3].unit="s"' "$xdef" >"$retired/00000001.json"
jq 'del(.datasets[2],.widgets[8],.widgets[7],.layout[1].panels[1]) | .version=2' \
  "$retired/00000001.json" >"$retired/00000002.json"
reject link retired --resume "$x"
test ! -e "$retired/00000003.json"
mv "$VISUALIS_SPOOL/retired" "$tmp/retired"
# The collector must check untrusted producers independently of the CLI.
mkdir -p "$VISUALIS_SPOOL/forged"/{definitions,pending}
jq '.experiment_id="forged" | .session.id="illegal"' "$ydef" >"$VISUALIS_SPOOL/forged/definitions/00000001.json"
publish() {
  local exp=$1 status=$2 stamp=$3 elapsed=$4
  jq --arg exp "$exp" --arg status "$status" --arg t "$stamp" --argjson wall "$elapsed" '
    .experiment_id=$exp | .measurement_id=$status | .status=$status | .observed_at=$t
    | .datasets.progress[0].time=$t | .datasets.progress[0].wall=$wall' "$fixture/measurement.json" > "$VISUALIS_SPOOL/$exp/pending/$status.json"
}
publish "$x" running   2026-01-01T10:00:00Z 0
publish "$x" completed 2026-01-01T10:02:00Z 120
publish "$y" running   2026-01-01T11:00:00Z 0
publish "$y" completed 2026-01-01T11:01:00Z 60
publish "$z" running   2026-01-01T12:00:00Z 0
publish "$z" interrupted 2026-01-01T12:00:30Z 30
publish "$last" running   2026-01-01T14:00:00Z 0
publish "$last" completed 2026-01-01T14:02:00Z 120
publish forged completed 2026-01-02T10:00:00Z 120
token=$(openssl rand -hex 32)
VISUALIS_HOST_MONITOR_SECONDS=0 VISUALIS_SOURCE_TOKEN="$token" VISUALIS_SOURCE_BIND=127.0.0.1:0 \
  "$bin/visualis-source" >"$tmp/source.log" 2>&1 &
source_pid=$!
VISUALIS_DATA_DIR="$tmp/state" VISUALIS_BIND=127.0.0.1:0 \
  "$bin/visualis-server" >"$tmp/server.log" 2>&1 &
collector=$!
address() {
  for _ in {1..100}; do grep -q 'listening on' "$1" && break; sleep .05; done
  awk '/listening on/{print $NF;exit}' "$1"
}
base=http://$(address "$tmp/server.log")/api/v1
api() { curl -fsS --max-time 4 "$base/$1" "${@:2}"; }
api settings -X PATCH --json '{"poll_seconds":1}' | jq -e '.poll_seconds==1'
api sources --json "$(jq -nc --arg token "$token" --arg url "http://$(address "$tmp/source.log")" '{name:"Continuations",url:$url,token:$token}')" | jq -e .id
for _ in {1..120}; do
  if api experiments | jq -e --arg id "$last" 'any(.experiments[];.id==$id and .version==2 and .count==2)' >/dev/null; then break; fi
  sleep .1
done
api experiments | jq -e --arg x "$x" --arg y "$y" --arg z "$z" --arg last "$last" '
  (.experiments|length)==5 and all(.experiments[];.id!="forged") and
  any(.experiments[];.id==$x and .count==2 and .continuation==null) and
  any(.experiments[];.id==$y and .continuation.from==$x and .count==2) and
  any(.experiments[];.id==$z and .continuation.from==$y and .count==2) and
  any(.experiments[];.id==$last and .continuation.from==$z and .count==2)'
test -e "$VISUALIS_SPOOL/forged/pending/completed.json"
api "archives/$x" | jq -e '(.definitions|length)==1 and (.measurements|length)==2'
api "archives/$y" | jq -e '.definitions[0].widgets[0].title=="New layout" and (.measurements|length)==2'
[[ $(curl -sS -X DELETE "$base/experiments/$x" -o /dev/null -w '%{http_code}') == 409 ]]
api sessions/test -X DELETE | jq -e '.deleted|length==4'
echo 'PASS: explicit and automatic resume, session inheritance, link once, isolated raw archives and rejection of forged sessions'
