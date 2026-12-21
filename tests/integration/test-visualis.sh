#!/usr/bin/env bash
# Publish a short, clearly marked Linux test to the selected source spool.
set -euo pipefail
umask 077
: "${VISUALIS_SPOOL:?Set VISUALIS_SPOOL to the spool directory used by visualis-source}"
samples=${1:-3}
if [[ $# -gt 1 || ! "$samples" =~ ^[1-9][0-9]{0,2}$ || ! -d "$VISUALIS_SPOOL" ]]; then
  echo 'Usage: VISUALIS_SPOOL=/path/to/spool tests/integration/test-visualis.sh [sample-count (1–999)]' >&2
  exit 2
fi
root=$(cd "$(dirname "$0")/../.." && pwd)
validator=${VISUALIS_VALIDATOR:-"$root/target/release/visualis-protocol"}
experiment="test-process-states-$(cat /proc/sys/kernel/random/uuid)"
run="$VISUALIS_SPOOL/$experiment"
mkdir "$run" "$run/definitions" "$run/pending"
sync "$run" "$VISUALIS_SPOOL"

tmp=
trap 'if [[ -n "$tmp" ]]; then rm -f -- "$tmp"; fi' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
publish() {
  local destination=$1
  sync "$tmp"
  ln -T -- "$tmp" "$destination"
  sync "$(dirname "$destination")"
  rm -- "$tmp"
  tmp=
}
definition="$run/definitions/00000001.json"
tmp=$(mktemp "$run/definitions/.definition.XXXXXXXX")
labels='{"R":"R — Running","S":"S — Sleeping","D":"D — Uninterruptible sleep","Z":"Z — Zombie","T":"T — Stopped or traced","I":"I — Idle","other":"Other"}'
jq -n --arg id "$experiment" --argjson labels "$labels" '{
  protocol_version:1, experiment_id:$id, version:1,
  title:"[TEST] Process states",
  description:"On-demand count of Linux processes by the state shown in top, sampled every 30 seconds.",
  datasets:[{id:"processes",mode:"append",dimensions:[
    {id:"time",type:"time",domain:"temporal"},
    ($labels | to_entries[] | {id:.key,label:.value,type:"integer",domain:"discrete",min:0})
  ]}],
  widgets:[{id:"states",title:"Processes by state",kind:"chart",datasets:["processes"],
    option:{xAxis:{type:"time"},yAxis:{type:"value",min:0,minInterval:1,name:"Processes"},
      series:[$labels | to_entries[] | {type:"line",name:.value,encode:{x:"time",y:.key}}]}
  }],
  layout:[{title:"Linux processes",panels:[{title:"30-second observations",columns:1,widgets:["states"]}]}]
}' > "$tmp"
"$validator" "$tmp" >/dev/null
publish "$definition"
printf 'Publishing %s to %s\n' "$experiment" "$run"

started=$SECONDS
for ((step=1; step<=samples; step++)); do
  # Capture the sampler PID before exec so ps does not count itself as running.
  processes=$(printf '%s\n' "$BASHPID"; LC_ALL=C exec ps -e -o pid=,s=)
  states=$(awk 'NR == 1 { sampler = $1; next } $1 != sampler && NF == 2 { print $2 }' <<<"$processes" |
    jq -Rcn --argjson labels "$labels" '
      reduce (inputs | if .=="t" then "T" else . end) as $state
        ($labels | map_values(0); .[if $labels|has($state) then $state else "other" end] += 1)
    ')
  time=$(date -u +%Y-%m-%dT%H:%M:%S.%3NZ)
  id=$(cat /proc/sys/kernel/random/uuid)
  status=running
  if ((step == samples)); then status=completed; fi
  tmp=$(mktemp "$run/pending/.sample.XXXXXXXX")
  jq -n --arg exp "$experiment" --arg id "$id" --arg time "$time" \
    --arg status "$status" --argjson states "$states" '{
      protocol_version:1, experiment_id:$exp, measurement_id:$id, definition_version:1,
      observed_at:$time,status:$status,datasets:{processes:[{time:$time} + $states]}
    }' > "$tmp"
  "$validator" "$definition" "$tmp" >/dev/null
  publish "$run/pending/$id.json"
  printf '%s  %s\n' "$time" "$(jq -r 'to_entries | map("\(.key)=\(.value)") | join(" ")' <<<"$states")"
  if ((step < samples)); then
    remaining=$((started + 30 * step - SECONDS))
    if ((remaining > 0)); then sleep "$remaining"; fi
  fi
done
