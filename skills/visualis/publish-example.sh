#!/usr/bin/env bash
# Synthetic Linux example. Run from the repository root with a private test spool.
set -euo pipefail
umask 077
: "${VISUALIS_SPOOL:?Set VISUALIS_SPOOL to an existing empty test directory}"
[[ -d "$VISUALIS_SPOOL" && -z $(ls -A -- "$VISUALIS_SPOOL") ]] || exit 1
validator=${VISUALIS_VALIDATOR:-target/debug/visualis-protocol}
fixture=protocol/examples/demo-tensor
experiment="tensor-$(cat /proc/sys/kernel/random/uuid)"
root="$VISUALIS_SPOOL/$experiment"
mkdir "$root" "$root/definitions" "$root/pending"
sync "$root" "$VISUALIS_SPOOL"

publish() {
  local temp=$1 final=$2
  sync "$temp"
  mv -nT -- "$temp" "$final"
  # Some mv versions return success on a no-clobber skip.
  if [[ -e "$temp" ]]; then
    echo "Publication conflict at $final" >&2
    exit 1
  fi
  sync "$(dirname "$final")"
}

definition="$root/definitions/00000001.json"
tmp=$(mktemp "$root/definitions/.definition.XXXXXXXX")
jq --arg id "$experiment" '.experiment_id=$id' "$fixture/definition.json" > "$tmp"
"$validator" "$tmp"
publish "$tmp" "$definition"

# Simulate checkpoints. A real producer reads verified counters from the solver.
for step in 1 2 3; do
  id=$(cat /proc/sys/kernel/random/uuid)
  tmp=$(mktemp "$root/pending/.sample.XXXXXXXX")
  jq --arg exp "$experiment" --arg id "$id" --argjson n "$step" '
    .experiment_id=$exp | .measurement_id=$id
    | .observed_at=((.observed_at | sub("[.]000Z$";"Z") | fromdateiso8601) + 30*($n-1) | todateiso8601)
    | .datasets.progress[0].time=.observed_at
    | .datasets.progress[0].rank=(17-$n)
    | .datasets.progress[0].iterations=($n*100000)
    | .datasets.progress[0].residual=(1/$n)
    | if $n==3 then .status="completed" else . end
  ' "$fixture/measurement.json" > "$tmp"
  "$validator" "$definition" "$tmp"
  publish "$tmp" "$root/pending/$id.json"
done
printf '%s\n' "$root"
