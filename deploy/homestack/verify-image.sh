#!/usr/bin/env bash
# Run only disposable instances. The helper shares the test server's private
# network namespace, never the host's network or a running experiment.
set -euo pipefail
cd "$(dirname "$0")/../.."
oci=${OCI:-podman}
image=${1:?expected server image}
fixture=${2:?expected fixture image}
work=$(mktemp -d)
server="" source_id="" volume=""
cleanup() {
  set +e
  if [[ -n $source_id ]]; then "$oci" stop "$source_id" >/dev/null; "$oci" rm "$source_id" >/dev/null; fi
  if [[ -n $server ]]; then "$oci" stop "$server" >/dev/null; "$oci" rm "$server" >/dev/null; fi
  if [[ -n $volume ]]; then "$oci" volume rm "$volume" >/dev/null; fi
  rm -rf "$work"
}
trap cleanup EXIT
trap 'if [[ -n $server ]]; then "$oci" logs "$server"; fi' ERR
volume=$("$oci" volume create)
mkdir -p "$work/spool/demo-tensor"/{definitions,pending}
export VISUALIS_SOURCE_TOKEN
VISUALIS_SOURCE_TOKEN=$(openssl rand -hex 32)
"$oci" image inspect "$image" | jq -e '.[0] | select(.Os=="linux" and .Architecture=="amd64"
  and .Config.Entrypoint==["/usr/local/bin/visualis-server"] and .Config.ExposedPorts["8080/tcp"]!=null
  and (.Config.Cmd|length)==0 and (.Config.Volumes|length)==0)
  | {Id,Size,Os,Architecture,User:.Config.User,Entrypoint:.Config.Entrypoint}'
# shellcheck disable=SC2016
"$oci" run --rm --entrypoint sh "$image" -ec '
  test -d /home/app && test ! -L /home/app && test -z "$(ls -A /home/app)"
  test -f /etc/alpine-release && test ! -e /usr/local/bin/visualis-source
'
if timeout 10 "$oci" run --rm "$image" > "$work/unmounted" 2>&1; then
  echo 'Started without home volume!' >&2
  exit 1
fi
grep -q 'volume is not mounted' "$work/unmounted"

api() { curl -fsS --max-time 10 "$base/api/v1/$1" "${@:2}"; }
ready() {
  base="http://$("$oci" port "$server" 8080/tcp)"
  curl -fs --retry 10 --retry-connrefused --retry-delay 1 "$base/health/ready" |
    jq -e '.status=="pass" and .checks["database:connection"][0].status=="pass"'
}
start() {
  server=$("$oci" run -d --cpus=1 --memory=256m --memory-swap=256m \
    -e HOMESTACK_HEARTBEAT_SECONDS=1 \
    -v "$volume:/home/app" -p 127.0.0.1::8080 "$image")
  ready
}
stop() {
  "$oci" stop -t 15 "$server" >/dev/null
  [[ $("$oci" inspect -f '{{.State.ExitCode}}' "$server") == 0 ]]
}
start
curl -fsS "$base/" >/dev/null
curl -fsS "$base/vendor/echarts.min.js" >/dev/null
curl -fsS "$base/assets/shell.js" >/dev/null
curl -fsS "$base/assets/shell.css" >/dev/null
[[ $(api sources | jq '.sources | length') == 0 ]]
api settings | jq -e '.poll_seconds==10'
api settings -X PATCH -H 'Content-Type: application/json' --data '{"poll_seconds":1}' | jq -e '.poll_seconds==1'

# Six hours at a 30 s cadence, already published when the source starts.
jq '.session={id:"session-preflight",title:"Planned session",group_id:"group-preflight",group_title:"Screening",planned_trials:24} | .run={budget_s:21600,cadence_s:30}' \
  protocol/examples/demo-tensor/definition.json > "$work/spool/demo-tensor/definitions/00000001.json"
jq -c 'range(720) as $i | ((1735689600 + 30*$i) | strftime("%Y-%m-%dT%H:%M:%S.000Z")) as $time
  | .observed_at=$time | .datasets.progress[0].time=$time | .measurement_id="m\($i)"
  | .datasets.distribution=[range(1;401) | {candidate_rank:.,count:(. % 7)}]' \
  protocol/examples/demo-tensor/measurement.json |
  (i=0; while read -r row; do
    echo "$row" > "$work/spool/demo-tensor/pending/m$i.json"
    i=$((i+1))
  done)
source_id=$("$oci" run -d --network="container:$server" -v "$work/spool:/spool" \
  -e VISUALIS_SPOOL=/spool -e VISUALIS_SOURCE_TOKEN "$fixture")
api sources -H 'Content-Type: application/json' --data \
  "$(jq -nc '{name:"Load test",url:"http://127.0.0.1:8790",token:env.VISUALIS_SOURCE_TOKEN}')" | jq -e .id
for _ in {1..45}; do
  if ! compgen -G "$work/spool/demo-tensor/pending/*.json" >/dev/null; then break; fi
  sleep 1
done
check_data() {
  api settings | jq -e '.poll_seconds==1'
  api sources | jq -e '.sources[0].name=="Load test"'
  api archives/demo-tensor | jq -e '(.measurements|length)==720 and (.definitions|length)==1'
  api experiments | jq -e 'any(.experiments[]; .id=="demo-tensor" and .session.id=="session-preflight" and .session.planned_trials==24 and .run.budget_s==21600 and .run.cadence_s==30)'
}
check_data
"$oci" stop "$source_id" >/dev/null; "$oci" rm "$source_id" >/dev/null
source_id=
export base
# shellcheck disable=SC2016
seq 40 | xargs -P 4 -n 1 bash -c '
  curl -fsS --max-time 10 -o /dev/null -w "%{time_total}\n" \
    "$base/api/v1/archives/demo-tensor"
' _ >"$work/times"
sort -n "$work/times" | awk 'NR==38{print "p95 latency (seconds)",$1}END{print "max latency (seconds)",$1}'
sleep 2
api sources | jq -e '.sources[0].last_error!=null'
curl -fsS -D "$work/headers" "$base/health/ready" | jq -e '
  .status=="pass" and .checks["heartbeat:count"][0].observedValue>=2'
grep -iq '^content-type: application/health+json' "$work/headers"
status="$base/.well-known/homestack/status"
curl -fsS -D "$work/headers" "$status" >"$work/status"
grep -iq '^cache-control: no-store' "$work/headers"
grep -iq '^content-type: application/json' "$work/headers"
rss=$("$oci" exec "$server" cat /proc/1/status | awk '/^VmRSS:/{print $2*1024}')
jq -e --argjson rss "$rss" '.schema==3 and .status=="pass" and .process_rss_bytes>0
  and ((.process_rss_bytes-$rss)|fabs)<1048576' "$work/status"
cat "$work/status"
echo " VmRSS bytes $rss"
# shellcheck disable=SC2016
"$oci" exec "$server" sh -ec '
  cd /sys/fs/cgroup
  cat cpu.max cpu.stat memory.max memory.swap.max memory.peak memory.current memory.events memory.pressure
  grep -q "^oom_kill 0$" memory.events
  test "$(cat memory.swap.max)" = 0
  test "$(cat memory.max)" = 268435456
  du -sk /home/app
  df -k /home/app
'
"$oci" diff "$server"
# Break only the test container's loopback path. Published HTTP stays up.
"$oci" run --rm --cap-add=NET_ADMIN --network="container:$server" --entrypoint ip "$image" addr del 127.0.0.1/8 dev lo
sleep 5
for path in live ready; do
  [[ $(curl -s --max-time 3 -o "$work/health" -w '%{http_code}' "$base/health/$path") == 503 ]]
  jq -e '.status=="fail" and .checks["heartbeat:age"][0].observedValue>=3' "$work/health"
done
curl -fsS "$status" | jq -e '.status=="fail"'
stop
"$oci" start "$server" >/dev/null
ready
check_data
stop
"$oci" rm "$server" >/dev/null
start
check_data
stop
"$oci" run --rm --entrypoint du -v "$volume:/home/app:ro" "$image" -sk /home/app
echo "PASS in ${SECONDS}s: ingest, burst, outage, stalled heartbeat, shutdown, restart and replacement"
