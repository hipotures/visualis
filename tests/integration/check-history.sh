#!/usr/bin/env bash
# Seed an isolated pre-migration database and exercise the real HTTP API.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
cleanup() {
  if [[ -n ${pid:-} ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" || true; fi
  rm -rf "$work"
}
trap cleanup EXIT
trap 'cat "$work/server.log" >&2' ERR
db=$work/seed.sqlite3
sqlite3 -bail "$db" <<'SQL'
CREATE TABLE definitions(experiment_id TEXT,version INTEGER,payload TEXT,source_id TEXT,PRIMARY KEY(experiment_id,version));
INSERT INTO definitions VALUES('demo-tensor',1,CAST(readfile('protocol/examples/demo-tensor/definition.json') AS TEXT),'private');
CREATE TABLE measurements(experiment_id TEXT,id TEXT,version INTEGER,observed_ms INTEGER,payload TEXT,source_id TEXT,PRIMARY KEY(experiment_id,id));
CREATE INDEX measurements_time ON measurements(experiment_id,observed_ms,id);
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<10001)
INSERT INTO measurements
 SELECT 'demo-tensor',printf('m%05d',i),1,1000*i,
 json_set(CAST(readfile('protocol/examples/demo-tensor/measurement.json') AS TEXT),
 '$.measurement_id',printf('m%05d',i),'$.observed_at',strftime('%Y-%m-%dT%H:%M:%SZ',i,'unixepoch')),'private' FROM n;
SQL
export VISUALIS_TEST_SOURCE_TOKEN
VISUALIS_TEST_SOURCE_TOKEN=$(openssl rand -hex 32)
sqlite3 -bail "$db" ".backup '$work/visualis.sqlite3'"
db=$work/visualis.sqlite3
VISUALIS_BIND=127.0.0.1:0 VISUALIS_DATA_DIR="$work" "target/${VISUALIS_PROFILE:-release}/visualis-server" >"$work/server.log" 2>&1 &
pid=$!
for _ in {1..300}; do grep -q 'listening on' "$work/server.log" && break; sleep .1; done
base=http://$(awk '/listening on/{print $NF;exit}' "$work/server.log")/api/v1
api() { curl -fsS --max-time 30 "$base/$1" "${@:2}"; }
api experiments | jq -e '.experiments[0] | .count==10001 and .started==1000 and .latest==10001000 and .status=="running" and .session==null'
path=archives/demo-tensor
[[ $(api "$path" -s -o /dev/null -w '%{http_code}' 2>/dev/null || true) == 413 ]]
api "$path?since_ms=10001000" -D "$work/headers" |
  jq -e '[.measurements[].measurement_id] == ["m10000","m10001"]'
cursor=$(awk 'tolower($1)=="x-visualis-cursor:"{print $2}' "$work/headers" | tr -d '\r')
[[ $cursor == 10001 ]]
# A late snapshot wins the predecessor tie by ID, without advancing latest.
sqlite3 -bail "$db" "INSERT INTO measurements(experiment_id,id,version,observed_ms,payload,source_id)
  SELECT experiment_id,'z',version,observed_ms,json_set(payload,'$.measurement_id','z'),source_id FROM measurements WHERE id='m10000'"
api "$path?since_ms=10001000&after_seq=$cursor" | jq -e '[.measurements[].measurement_id]==["z"]'
api "$path?since_ms=10001000&latest_snapshots=true" |
  jq -e '[.measurements[].measurement_id]==["m10001"]'
api "$path?since_ms=10001000&after_seq=$cursor&latest_snapshots=true" |
  jq -e '.measurements==[]'
# A snapshot-only series retains its latest values without transferring old
# versions of its rows, while a mixed measurement stays whole.
sqlite3 -bail "$db" <<'SQL'
INSERT INTO measurements(experiment_id,id,version,observed_ms,payload,source_id)
SELECT 'demo-tensor', 'snapshot-new', version, 10002000,
 json_set(json_remove(payload,'$.datasets.progress'),'$.measurement_id','snapshot-new','$.observed_at','1970-01-01T02:46:42Z'), source_id
FROM measurements WHERE id='m10001';
SQL
api "$path?since_ms=10000000&after_seq=$cursor&latest_snapshots=true" |
  jq -e '([.measurements[].measurement_id]|sort)==["snapshot-new","z"]'
api "$path?since_ms=10002000&latest_snapshots=true" |
  jq -e '[.measurements[].measurement_id]==["snapshot-new"]'
api exports/demo-tensor -o "$work/all.json"
jq -e '(.measurements|length)==10003 and .measurements[-3].measurement_id=="z" and (.definitions|length)==1' "$work/all.json"
if grep -q '"source_id"' "$work/all.json"; then
  echo 'Unexpected source ID in raw archive' >&2
  exit 1
fi
api sources --json "$(jq -nc '{name:"First",url:"http://127.0.0.1:1",token:env.VISUALIS_TEST_SOURCE_TOKEN}')" >"$work/added"
id=$(jq -er .id "$work/added")
api "sources/$id" -X PATCH --json '{"enabled":false}' | jq -e .ok
api "sources/$id" -X PUT --json '{"name":"Edited","url":"http://127.0.0.1:1"}' | jq -e .ok
[[ $(api "sources/$id" -X PUT --json '{"name":"Moved","url":"http://127.0.0.1:2"}' -o /dev/null -w '%{http_code}' 2>/dev/null || true) == 409 ]]
api sources | jq -e '.sources[0] | .name=="Edited" and (.enabled|not) and (has("token")|not)'
# A newly registered producer with an empty startup measurement is visible.
sqlite3 -bail "$db" <<'SQL'
INSERT INTO definitions SELECT 'new-run',version,json_set(payload,'$.experiment_id','new-run'),source_id FROM definitions WHERE experiment_id='demo-tensor';
INSERT INTO measurements(experiment_id,id,version,observed_ms,payload,source_id)
SELECT 'new-run','startup',version,20000000,json_set(payload,'$.experiment_id','new-run','$.measurement_id','startup','$.observed_at','1970-01-01T05:33:20Z','$.status','running','$.datasets',json('{}')),source_id
FROM measurements WHERE experiment_id='demo-tensor' AND id='m00001';
SQL
api experiments | jq -e '.experiments[0] | .id=="new-run" and .started==20000000 and .latest==20000000 and .status=="running" and .count==1'
sqlite3 -bail "$db" <<'SQL'
UPDATE measurements SET payload=json_set(payload,'$.resources',
  json('{"sampled_at":"1970-01-01T05:33:20Z","gpus":{},"inventory":{"cpu_model":"Fixture CPU","logical_cpus":16,"physical_cores":8,"ram_total_gib":64,"gpus":{}}}'))
WHERE experiment_id='new-run' AND id='startup';
SQL
api 'archives/new-run?since_ms=20000001&latest_snapshots=true' |
  jq -e '.measurements|length==1 and .[0].resources.inventory.cpu_model=="Fixture CPU"'
# The API retains start order. The viewer sorts by the latest observation.
sqlite3 -bail "$db" <<'SQL'
INSERT INTO measurements(experiment_id,id,version,observed_ms,payload,source_id)
SELECT experiment_id,'late-completion',version,30000000,json_set(payload,'$.measurement_id','late-completion','$.observed_at','1970-01-01T08:20:00Z','$.status','completed'),source_id
FROM measurements WHERE experiment_id='demo-tensor' AND id='m00001';
SQL
api experiments | jq -e '.experiments[0].id=="new-run" and .experiments[1].started==1000 and .experiments[1].latest==30000000 and .experiments[1].status=="completed"'
# Session metadata is opt-in. The old definition remains unassigned.
sqlite3 -bail "$db" <<'SQL'
INSERT INTO definitions SELECT 'ats-session-test',version,json_set(payload,'$.experiment_id','ats-session-test','$.session',json('{"id":"s1","title":"ML Evaluation","group_id":"g1","group_title":"Screening"}')),source_id
FROM definitions WHERE experiment_id='demo-tensor';
SQL
api experiments | jq -e '(.experiments[]|select(.id=="ats-session-test")|.session.id=="s1") and (.experiments[]|select(.id=="demo-tensor")|.session==null)'
# A session summary includes only session members, all append batches and
# the latest snapshot. Empty registrations and unrelated archives remain distinct.
sqlite3 -bail "$db" <<'SQL'
INSERT INTO definitions SELECT 'ats-session-other',version,json_set(payload,'$.experiment_id','ats-session-other'),source_id FROM definitions WHERE experiment_id='ats-session-test';
INSERT INTO measurements(experiment_id,id,version,observed_ms,payload,source_id)
SELECT 'ats-session-test',id,version,observed_ms,json_set(payload,'$.experiment_id','ats-session-test'),source_id FROM measurements WHERE experiment_id='demo-tensor' AND id='m00001';
INSERT INTO measurements(experiment_id,id,version,observed_ms,payload,source_id)
SELECT 'ats-session-test','summary-end',version,2000,json_set(payload,'$.experiment_id','ats-session-test','$.measurement_id','summary-end','$.observed_at','1970-01-01T00:00:02Z','$.status','completed','$.datasets.distribution[0].count',17),source_id FROM measurements WHERE experiment_id='demo-tensor' AND id='m00001';
SQL
# Tags are workspace metadata. Repeated edits are safe and never change exports.
api sessions/s1/tags/Pinned -X PUT | jq -e '.tags==["pinned"]'
api sessions/s1/tags/pinned -X PUT | jq -e '.tags==["pinned"]'
api experiments/ats-session-test/tags/test -X PUT | jq -e '.tags==["test"]'
api experiments/ats-session-test/tags/alpha -X PUT | jq -e '.tags==["alpha","test"]'
api experiments/ats-session-test/tags/test -X DELETE | jq -e '.tags==["alpha"]'
api experiments/ats-session-test/tags/test -X DELETE | jq -e '.tags==["alpha"]'
for path in sessions/s1/tags/bad%20name experiments/ats-session-test/tags/123456789012345678901234567890123; do
  [[ $(api "$path" -X PUT -o /dev/null -w '%{http_code}' 2>/dev/null || true) == 400 ]]
done
[[ $(api sessions/unknown/tags/test -X PUT -o /dev/null -w '%{http_code}' 2>/dev/null || true) == 404 ]]
api experiments | jq -e '(.experiments | INDEX(.id)) |
  .["ats-session-test"].tags==["alpha"] and .["ats-session-test"].session_tags==["pinned"] and
  .["ats-session-other"].tags==[] and .["ats-session-other"].session_tags==["pinned"] and
  .["demo-tensor"].tags==[] and .["demo-tensor"].session_tags==[]'
api exports/ats-session-test | jq -e '[..|objects|select(has("tags") or has("session_tags"))]|length==0'
api session-exports/s1 -o "$work/session.json"
jq -e '[..|objects|select(has("tags") or has("session_tags"))]|length==0' "$work/session.json"
jq -e '.kind=="visualis-session-summary" and .session.id=="s1" and (.experiments|length)==2 and
  (.experiments[]|select(.id=="ats-session-test")|.measurement_count==2 and .status=="completed" and
    (.append.progress|length)==2 and .snapshots.distribution.rows[0].count==17) and
  (.experiments[]|select(.id=="ats-session-other")|.measurement_count==0 and .status==null)' "$work/session.json"
if grep -q '"source_id"' "$work/session.json"; then
  echo 'Unexpected source ID in session summary' >&2
  exit 1
fi
[[ $(api session-exports/unknown -o /dev/null -w '%{http_code}' 2>/dev/null || true) == 404 ]]
# A new layout can retire both an append dataset and a snapshot. Older
# measurements must stay interpretable in the same session summary.
sqlite3 -bail "$db" <<'SQL'
INSERT INTO definitions
SELECT experiment_id,2,json_set(payload,'$.version',2,'$.title','Distribution only',
  '$.datasets',json_array(json_extract(payload,'$.datasets[1]')),
  '$.widgets',json_array(json_extract(payload,'$.widgets[4]')),
  '$.layout',json('[{"title":"Latest","panels":[{"title":"Distribution","columns":1,"widgets":["dist"]}]}]')),
  source_id FROM definitions WHERE experiment_id='ats-session-test';
INSERT INTO measurements(experiment_id,id,version,observed_ms,payload,source_id)
SELECT experiment_id,'empty',2,3000,
  json_set(payload,'$.definition_version',2,'$.measurement_id','empty',
    '$.observed_at','1970-01-01T00:00:03Z','$.datasets',json('{"distribution":[]}')),
  source_id FROM measurements WHERE experiment_id='ats-session-test' AND id='summary-end';
SQL
api exports/ats-session-test -o "$work/changes.json"
"target/${VISUALIS_PROFILE:-release}/visualis-protocol" "$work/changes.json"
api session-exports/s1 | jq -e --slurpfile previous "$work/session.json" '
  ($previous[0].experiments[]|select(.id=="ats-session-test")) as $old |
  .experiments[]|select(.id=="ats-session-test")|
  .definition_version==2 and .title=="Distribution only" and .measurement_count==3 and
  [.dataset_definitions[].id]==["distribution","progress","branches"] and
  .append.progress==$old.append.progress and .snapshots.branches==$old.snapshots.branches and
  .snapshots.distribution.rows==[] and .snapshots.distribution.measurement_id=="empty"'
# Non-ats experiment IDs and v2 identity/reference snapshot datasets are returned universally.
sqlite3 -bail "$db" <<'SQL'
INSERT INTO definitions SELECT 'fmm-kw5-v2-test',version,json_set(payload,'$.experiment_id','fmm-kw5-v2-test','$.run',json('{"budget_s":7200,"cadence_s":5}')),source_id FROM definitions WHERE experiment_id='demo-tensor';
INSERT INTO measurements(experiment_id,id,version,observed_ms,payload,source_id)
SELECT 'fmm-kw5-v2-test','m-v2',version,40000000,json_set(payload,
  '$.experiment_id','fmm-kw5-v2-test',
  '$.measurement_id','m-v2',
  '$.observed_at','1970-01-01T11:06:40Z',
  '$.status','completed',
  '$.datasets.trial-identity-v2',json('[{"tensor":"kw5","start_rank":54,"target_rank":53,"policies":"fmm-f2"}]'),
  '$.datasets.summary',json('[{"policy":"fmm-f2","start_rank":54,"best_rank":53,"target":53}]'),
  '$.datasets.rank-reference-v2',json('[{"catalog_zt":55,"naive_rank":100}]')
),source_id FROM measurements WHERE experiment_id='demo-tensor' AND id='m00001';
INSERT INTO snapshots(experiment_id,dataset,id,observed_ms) VALUES
  ('fmm-kw5-v2-test','trial-identity-v2','m-v2',40000000),
  ('fmm-kw5-v2-test','summary','m-v2',40000000),
  ('fmm-kw5-v2-test','rank-reference-v2','m-v2',40000000);
SQL
api experiments | jq -e '.experiments[]|select(.id=="fmm-kw5-v2-test") | .run.budget_s==7200 and .run.cadence_s==5 and .trial_identity[0].tensor=="kw5" and .trial_summary[0].best_rank==53 and .rank_reference[0].catalog_zt==55'
# Archive visibility is independent of producer status and measurements.
api experiments/ats-session-test -X PATCH --json '{"archived":true}' | jq -e '.archived'
api experiments | jq -e '.experiments[]|select(.id=="ats-session-test")|.archived and .status=="completed" and .count==3'
api sessions/s1 -X PATCH --json '{"archived":true}' | jq -e '.archived and (.ids|length)==2'
api experiments | jq -e '[.experiments[]|select(.session.id=="s1" and .archived)]|length==2'
api sessions/s1 -X PATCH --json '{"archived":false}' | jq -e '.archived==false'
api experiments | jq -e '[.experiments[]|select(.archived)]|length==0'
api experiments/demo-tensor -X PATCH --json '{"archived":true}' | jq -e '.archived'
# Maintenance counts payload bytes and removes every related row atomically.
sqlite3 -bail "$db" "INSERT INTO definitions SELECT experiment_id,2,json_set(payload,'$.version',2),source_id FROM definitions WHERE experiment_id='demo-tensor'"
bytes=$(sqlite3 -bail "$db" "SELECT (SELECT sum(length(CAST(payload AS BLOB))) FROM definitions WHERE experiment_id='demo-tensor') + (SELECT sum(length(CAST(payload AS BLOB))) FROM measurements WHERE experiment_id='demo-tensor')")
api maintenance | jq -e --argjson bytes "$bytes" '.database_bytes>0 and .experiment_bytes["demo-tensor"]==$bytes'
api experiments/demo-tensor -X DELETE | jq -e '.deleted==["demo-tensor"]'
api sessions/s1 -X DELETE | jq -e '(.deleted|sort)==["ats-session-other","ats-session-test"]'
[[ $(sqlite3 -bail "$db" 'SELECT count(*) FROM record_tags') == 0 ]]
for table in definitions measurements history snapshots archived_experiments; do
  [[ $(sqlite3 -bail "$db" "SELECT count(*) FROM $table WHERE experiment_id IN ('demo-tensor','ats-session-test','ats-session-other')") == 0 ]]
done
[[ $(sqlite3 -bail "$db" "SELECT count(*) FROM deleted_experiments") == 3 ]]
api experiments | jq -e '([.experiments[].id]|sort)==["fmm-kw5-v2-test","new-run"]'
api sources | jq -e '.sources|length==1'
api maintenance/vacuum --json '{}' | jq -e '.before_bytes>.after_bytes and .after_bytes>0 and .checkpoint_complete'
api archives/new-run | jq -e '.measurements|length==1'
# Append-only rank dashboards have no trial snapshots. Insert the endpoints
# out of arrival order and include an unrelated generic "best" KPI.
sqlite3 -bail "$db" <<'SQL'
INSERT INTO definitions VALUES
  ('rank',1,'{"widgets":[{"kind":"kpi","field":"best","reduce":"last","datasets":["progress"]}]}','private'),
  ('walk',1,'{"widgets":[{"kind":"kpi","field":"best","reduce":"last","datasets":["search"],"title":"Verified upper bound"}]}','private'),
  ('other',1,'{"widgets":[{"kind":"kpi","field":"best","reduce":"last","datasets":["search"],"title":"Best score"}]}','private');
INSERT INTO measurements(experiment_id,id,version,observed_ms,payload,source_id) VALUES
  ('rank','b',1,20,'{"datasets":{"progress":[{"shape":"12×9×12","lower":12,"best":29,"target":28}]}}','private'),
  ('rank','a',1,10,'{"datasets":{"progress":[{"shape":"12×9×12","lower":12,"best":36,"target":null}]}}','private'),
  ('walk','b',1,20,'{"datasets":{"search":[{"walks":8,"flips":100,"best":30}]}}','private'),
  ('walk','a',1,10,'{"datasets":{"search":[{"walks":0,"flips":0,"best":36}]}}','private'),
  ('other','a',1,10,'{"datasets":{"search":[{"walks":2,"flips":3,"best":5}]}}','private');
SQL
api experiments | jq -e '.experiments | INDEX(.id) |
  .rank.rank_progress == {shape:"12×9×12",start_rank:36,best_rank:29,target:28} and
  .walk.rank_progress == {start_rank:36,best_rank:30} and .other.rank_progress == null'
# Count experiments, including registrations without samples, once per ID.
sqlite3 -bail "$db" <<'SQL'
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1000)
INSERT INTO definitions
SELECT printf('member-%d',i),1,json_set(payload,'$.experiment_id',printf('member-%d',i),
  '$.session',json('{"id":"many","title":"Runs","group_id":"g","group_title":"Group"}')),source_id
FROM n,definitions WHERE experiment_id='new-run' AND version=1;
INSERT INTO definitions SELECT experiment_id,2,json_set(payload,'$.version',2),source_id
FROM definitions WHERE experiment_id='member-1';
SQL
api session-exports/many | jq -e '(.experiments|length)==1000 and .experiments[0].definition_version==2'
sqlite3 -bail "$db" "INSERT INTO definitions SELECT 'extra',1,json_set(payload,'$.experiment_id','extra'),source_id FROM definitions WHERE experiment_id='member-1' AND version=1"
[[ $(api session-exports/many -o /dev/null -w '%{http_code}' 2>/dev/null || true) == 413 ]]
# A session can share an ID with a member and outlive its deletion.
sqlite3 -bail "$db" "UPDATE definitions SET payload=json_set(payload,'$.session.id','same') WHERE experiment_id IN ('extra','member-1');
  INSERT INTO definitions SELECT 'same',1,json_set(payload,'$.experiment_id','same'),source_id FROM definitions WHERE experiment_id='extra';"
api sessions/same/tags/group -X PUT | jq -e '.tags==["group"]'
api experiments/same/tags/single -X PUT | jq -e '.tags==["single"]'
api experiments/same -X DELETE | jq -e '.deleted==["same"]'
api experiments/extra -X DELETE | jq -e '.deleted==["extra"]'
[[ $(sqlite3 -bail "$db" 'SELECT tag FROM record_tags') == group ]]
api experiments/member-1 -X DELETE | jq -e '.deleted==["member-1"]'
[[ $(sqlite3 -bail "$db" 'SELECT count(*) FROM record_tags') == 0 ]]
[[ $(sqlite3 -bail "$db" "PRAGMA integrity_check") == ok ]]
echo 'PASS migration, late snapshots, bounded windows, streaming export, session summaries, start ordering and private source edits'
