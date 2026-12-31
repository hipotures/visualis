//! Shared static assets, private-network operator API, and HomeStack health.
use crate::App;
use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post},
};
use laravel::http::middleware::TrustHosts;
use laravel::prelude::{Application, Router as LaravelRouter};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::LazyLock;
use std::sync::atomic::Ordering;

const FAVICON: &[u8] = include_bytes!("../../../web/assets/favicon.svg");
const LOGO: &[u8] = include_bytes!("../../../web/assets/logo.svg");
const LIVE_HTML: &str = include_str!("../../../web/live/index.html");
static UI_REVISION: LazyLock<String> = LazyLock::new(|| {
    let mut revision = DefaultHasher::new();
    LIVE_HTML.hash(&mut revision);
    for asset in [
        include_bytes!("../../../web/live/app.js").as_slice(),
        include_bytes!("../../../web/assets/shell.js").as_slice(),
        include_bytes!("../../../web/assets/shell.css").as_slice(),
        FAVICON,
        LOGO,
        include_bytes!("../../../web/renderer/renderer.js").as_slice(),
        include_bytes!("../../../web/renderer/renderer.css").as_slice(),
        include_bytes!("../../../web/vendor/echarts.min.js").as_slice(),
        include_bytes!("../../../web/vendor/the-mechanics/the-mechanics.js").as_slice(),
        include_bytes!("../../../web/vendor/the-mechanics/the-mechanics.css").as_slice(),
        include_bytes!("../../../web/vendor/the-mechanics/fonts.css").as_slice(),
    ] {
        asset.hash(&mut revision);
    }
    format!("{:016x}", revision.finish())
});
struct ApiError(StatusCode, String);
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        eprintln!("database: {e}");
        Self(StatusCode::INTERNAL_SERVER_ERROR, "database error".into())
    }
}
impl From<serde_json::Error> for ApiError {
    fn from(e: serde_json::Error) -> Self {
        eprintln!("stored JSON: {e}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "stored JSON invalid".into(),
        )
    }
}
type Api = std::result::Result<Json<Value>, ApiError>;
fn bad(msg: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsPatch {
    poll_seconds: u64,
}
async fn get_settings(State(a): State<App>) -> Api {
    Ok(Json(json!({
        "poll_seconds": a.poll_seconds.load(Ordering::Relaxed)
    })))
}
async fn update_settings(State(a): State<App>, Json(patch): Json<SettingsPatch>) -> Api {
    if !(1..=3600).contains(&patch.poll_seconds) {
        return Err(bad("Poll interval must be between 1 and 3600 seconds"));
    }
    sqlx::query(
        "INSERT INTO settings(key,value) VALUES('poll_seconds',?) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
    )
    .bind(patch.poll_seconds.to_string())
    .execute(&a.db)
    .await?;
    a.poll_seconds.store(patch.poll_seconds, Ordering::Relaxed);
    a.poll_notify.notify_one();
    Ok(Json(json!({ "poll_seconds": patch.poll_seconds })))
}
async fn source_list(State(a): State<App>) -> Api {
    let rows = sqlx::query(
        "SELECT id,name,url,enabled,last_success,last_error FROM sources ORDER BY name,id",
    )
    .fetch_all(&a.db)
    .await?;
    Ok(Json(
        json!({"sources":rows.into_iter().map(|r|json!({"id":r.get::<String,_>("id"),"name":r.get::<String,_>("name"),"url":r.get::<String,_>("url"),"enabled":r.get::<i64,_>("enabled")!=0,"last_success":r.get::<Option<String>,_>("last_success"),"last_error":r.get::<Option<String>,_>("last_error")})).collect::<Vec<_>>()}),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceInput {
    name: String,
    url: String,
    token: Option<String>,
}
impl SourceInput {
    fn validate(&self) -> Result<String, ApiError> {
        let url = reqwest::Url::parse(&self.url).map_err(|_| bad("Invalid source URL"))?;
        if !["http", "https"].contains(&url.scheme())
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
        {
            return Err(bad(
                "Use an HTTP or HTTPS origin without a path or credentials",
            ));
        }
        if self.name.trim().is_empty() || self.name.len() > 128 {
            return Err(bad("Provide a name up to 128 bytes"));
        }
        if self.token.as_ref().is_some_and(|t| {
            !(32..=256).contains(&t.len()) || !t.bytes().all(|b| b.is_ascii_graphic())
        }) {
            return Err(bad(
                "Use a source token of 32–256 printable ASCII characters without spaces",
            ));
        }
        Ok(url.origin().ascii_serialization())
    }
}
async fn add_source(State(a): State<App>, Json(s): Json<SourceInput>) -> Api {
    let url = s.validate()?;
    let token = s.token.ok_or_else(|| bad("Source token required"))?;
    let id = uuid::Uuid::new_v4().to_string();
    let result=sqlx::query("INSERT INTO sources(id,name,url,token) SELECT ?,?,?,? WHERE (SELECT count(*) FROM sources)<64 ON CONFLICT(url) DO NOTHING").bind(&id).bind(s.name.trim()).bind(url).bind(token).execute(&a.db).await?;
    if result.rows_affected() == 0 {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "Source already exists or limit of 64 reached".into(),
        ));
    }
    Ok(Json(json!({"id":id})))
}
async fn edit_source(
    State(a): State<App>,
    Path(id): Path<String>,
    Json(s): Json<SourceInput>,
) -> Api {
    let url = s.validate()?;
    // Never forward an existing secret to a different origin.
    let result=sqlx::query("UPDATE OR IGNORE sources SET name=?,url=?,token=coalesce(?,token),last_success=NULL,last_error=NULL WHERE id=? AND (url=? OR ? IS NOT NULL)")
        .bind(s.name.trim()).bind(&url).bind(&s.token).bind(id).bind(&url).bind(&s.token).execute(&a.db).await?;
    if result.rows_affected() == 0 {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "Check source, duplicate URL or missing new token for changed URL".into(),
        ));
    }
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enable {
    enabled: bool,
}
async fn set_enabled(State(a): State<App>, Path(id): Path<String>, Json(s): Json<Enable>) -> Api {
    let result = sqlx::query("UPDATE sources SET enabled=? WHERE id=?")
        .bind(if s.enabled { 1i64 } else { 0 })
        .bind(id)
        .execute(&a.db)
        .await?;
    if result.rows_affected() == 0 {
        return Err(ApiError(StatusCode::NOT_FOUND, "source not found".into()));
    }
    Ok(Json(json!({"ok":true})))
}
async fn remove_source(State(a): State<App>, Path(id): Path<String>) -> Api {
    sqlx::query("DELETE FROM sources WHERE id=?")
        .bind(id)
        .execute(&a.db)
        .await?;
    Ok(Json(json!({"ok":true})))
}
async fn experiments(State(a): State<App>) -> Api {
    let rows = sqlx::query(
        "SELECT d.experiment_id, d.version, d.payload->>'title' AS title, d.payload->>'description' AS description,
                d.payload->'session' AS session,
                d.payload->'run' AS run,
                d.payload->'continuation' AS continuation,
                EXISTS(SELECT 1 FROM archived_experiments x WHERE x.experiment_id=d.experiment_id) AS archived,
                (SELECT m.payload->'datasets'->s.dataset
                 FROM snapshots s JOIN measurements m ON m.experiment_id=s.experiment_id AND m.id=s.id
                 WHERE s.experiment_id=d.experiment_id AND s.dataset IN ('trial-identity-v2','trial-identity')
                 ORDER BY (s.dataset='trial-identity-v2') DESC,s.observed_ms DESC,s.id DESC LIMIT 1) AS trial_identity,
                (SELECT m.payload->'datasets'->'summary'
                 FROM snapshots s JOIN measurements m ON m.experiment_id=s.experiment_id AND m.id=s.id
                 WHERE s.experiment_id=d.experiment_id AND s.dataset='summary'
                 ORDER BY s.observed_ms DESC,s.id DESC LIMIT 1) AS trial_summary,
                (SELECT m.payload->'datasets'->s.dataset
                 FROM snapshots s JOIN measurements m ON m.experiment_id=s.experiment_id AND m.id=s.id
                 WHERE s.experiment_id=d.experiment_id AND s.dataset IN ('rank-reference-v2','rank-reference')
                 ORDER BY (s.dataset='rank-reference-v2') DESC,s.observed_ms DESC,s.id DESC LIMIT 1) AS rank_reference,
                -- Older rank dashboards only emitted append rows. Read the two
                -- indexed endpoints, never scan a run or ship its history.
                CASE WHEN instr(d.payload,'\"best\"') THEN (
                  SELECT CASE w.value->>'$.datasets[0]'
                    WHEN 'progress' THEN json_object(
                      'shape',last.payload->>'$.datasets.progress[#-1].shape',
                      'start_rank',first.payload->>'$.datasets.progress[0].best',
                      'best_rank',last.payload->>'$.datasets.progress[#-1].best',
                      'target',last.payload->>'$.datasets.progress[#-1].target')
                    WHEN 'search' THEN json_object(
                      'start_rank',first.payload->>'$.datasets.search[0].best',
                      'best_rank',last.payload->>'$.datasets.search[#-1].best')
                    END
                  FROM json_each(d.payload,'$.widgets') w
                  JOIN measurements first ON first.seq=(SELECT seq FROM measurements
                    WHERE experiment_id=d.experiment_id ORDER BY observed_ms,id LIMIT 1)
                  JOIN measurements last ON last.seq=(SELECT seq FROM measurements
                    WHERE experiment_id=d.experiment_id ORDER BY observed_ms DESC,id DESC LIMIT 1)
                  WHERE w.value->>'kind'='kpi' AND w.value->>'field'='best' AND w.value->>'reduce'='last'
                    AND ((w.value->>'$.datasets[0]'='progress'
                          AND json_type(last.payload,'$.datasets.progress[#-1].shape')='text'
                          AND json_type(last.payload,'$.datasets.progress[#-1].lower')='integer'
                          AND json_type(last.payload,'$.datasets.progress[#-1].target') IS NOT NULL)
                      OR (w.value->>'$.datasets[0]'='search' AND w.value->>'title'='Verified upper bound'
                          AND json_type(last.payload,'$.datasets.search[#-1].flips')='integer'
                          AND json_type(last.payload,'$.datasets.search[#-1].walks')='integer'))
                  LIMIT 1
                ) END AS rank_progress,
                (SELECT m.payload->'datasets'->'plan-progress'
                 FROM snapshots s JOIN measurements m ON m.experiment_id=s.experiment_id AND m.id=s.id
                 WHERE s.experiment_id=d.experiment_id AND s.dataset='plan-progress'
                 ORDER BY s.observed_ms DESC,s.id DESC LIMIT 1) AS plan_progress,
                (SELECT m.payload->'datasets'->'budget-state'
                 FROM snapshots s JOIN measurements m ON m.experiment_id=s.experiment_id AND m.id=s.id
                 WHERE s.experiment_id=d.experiment_id AND s.dataset='budget-state'
                 ORDER BY s.observed_ms DESC,s.id DESC LIMIT 1) AS budget_state,
                coalesce(h.samples,0) AS count, h.latest,
                (SELECT observed_ms FROM measurements m WHERE m.experiment_id=d.experiment_id
                 ORDER BY observed_ms,id LIMIT 1) AS started,
                (SELECT m.payload->>'status' FROM measurements m
                 WHERE m.experiment_id=d.experiment_id AND m.observed_ms=h.latest
                 ORDER BY m.id DESC LIMIT 1) AS status
         FROM definitions d LEFT JOIN history h USING(experiment_id)
         WHERE d.version=(SELECT MAX(x.version) FROM definitions x WHERE x.experiment_id=d.experiment_id)
         ORDER BY started DESC,d.experiment_id",
    )
    .fetch_all(&a.db)
    .await?;
    let mut result = Vec::new();
    for r in rows {
        let json_field=|name:&str| -> Result<Value,ApiError> {
            match r.try_get::<Option<String>,_>(name)? {
                Some(raw)=>Ok(serde_json::from_str(&raw)?),None=>Ok(Value::Null)
            }
        };
        // Read explicit trial identity, summary and reference datasets for any experiment that publishes them.
        let experiment_id=r.get::<String,_>("experiment_id");
        result.push(json!({
            "id":experiment_id,"version":r.get::<i64,_>("version"),
            "title":r.get::<String,_>("title"),"description":r.get::<Option<String>,_>("description"),"count":r.get::<i64,_>("count"),
            "session":json_field("session")?, "run":json_field("run")?, "archived":r.get::<i64,_>("archived")!=0,
            "continuation":json_field("continuation")?,
            "trial_identity":json_field("trial_identity")?,
            "trial_summary":json_field("trial_summary")?,
            "rank_progress":json_field("rank_progress")?,
            "rank_reference":json_field("rank_reference")?,
            "plan_progress":json_field("plan_progress")?,
            "budget_state":json_field("budget_state")?,
            "started":r.get::<Option<i64>,_>("started"),"latest":r.get::<Option<i64>,_>("latest"),"status":r.get::<Option<String>,_>("status")
        }));
    }
    Ok(Json(json!({"experiments":result})))
}

// Payload estimates exclude SQLite indexes, page overhead and free pages.
async fn maintenance_stats(State(a): State<App>) -> Api {
    let mut tx = a.db.begin().await?;
    let rows = sqlx::query("SELECT experiment_id, sum(bytes) AS bytes FROM (
        SELECT experiment_id, length(CAST(payload AS BLOB)) AS bytes FROM measurements
        UNION ALL SELECT experiment_id, length(CAST(payload AS BLOB)) FROM definitions
        ) GROUP BY experiment_id")
        .fetch_all(&mut *tx).await?;
    let bytes = rows.into_iter().map(|r| (r.get::<String,_>("experiment_id"), r.get::<i64,_>("bytes")))
        .collect::<std::collections::BTreeMap<_,_>>();
    let database_bytes = sqlx::query_scalar::<_, i64>(
        "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()")
        .fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"database_bytes":database_bytes,"experiment_bytes":bytes})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchiveState {
    archived: bool,
}

async fn change_history(a: App, id: String, session: bool, archive: Option<bool>) -> Api {
    if !visualis_protocol::valid_id(&id) { return Err(bad("invalid ID")); }
    let mut tx = a.db.begin_with("BEGIN IMMEDIATE").await?;
    let ids = if session {
        sqlx::query_scalar::<_, String>("SELECT DISTINCT experiment_id FROM definitions WHERE payload->>'$.session.id'=?")
            .bind(&id).fetch_all(&mut *tx).await?
    } else {
        sqlx::query_scalar::<_, String>("SELECT DISTINCT experiment_id FROM definitions WHERE experiment_id=?")
            .bind(&id).fetch_all(&mut *tx).await?
    };
    if ids.is_empty() { return Err(missing()); }
    if !session && archive.is_none() && crate::collector::has_successor(&mut tx, &id).await? {
        return Err(ApiError(StatusCode::CONFLICT, "Remove later continuations first".into()));
    }
    for exp in &ids {
        if let Some(archived) = archive {
            let sql = if archived { "INSERT OR IGNORE INTO archived_experiments VALUES(?)" }
                else { "DELETE FROM archived_experiments WHERE experiment_id=?" };
            sqlx::query(sql).bind(exp).execute(&mut *tx).await?;
            continue;
        }
        // Sources retain definitions after ACK. Remember deleted identities to
        // prevent the collector from recreating them, including in-flight pages.
        sqlx::query("INSERT OR IGNORE INTO deleted_experiments VALUES(?)")
            .bind(exp).execute(&mut *tx).await?;
        for sql in [
            "DELETE FROM archived_experiments WHERE experiment_id=?",
            "DELETE FROM snapshots WHERE experiment_id=?",
            "DELETE FROM history WHERE experiment_id=?",
            "DELETE FROM measurements WHERE experiment_id=?",
            "DELETE FROM definitions WHERE experiment_id=?",
        ] {
            sqlx::query(sql).bind(exp).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(Json(match archive { Some(archived) => json!({"archived":archived,"ids":ids}), None => json!({"deleted":ids}) }))
}

async fn delete_experiment(State(a): State<App>, Path(id): Path<String>) -> Api {
    change_history(a,id,false,None).await
}

async fn delete_session(State(a): State<App>, Path(id): Path<String>) -> Api {
    change_history(a,id,true,None).await
}

async fn archive_experiment(State(a): State<App>, Path(id): Path<String>, Json(state): Json<ArchiveState>) -> Api {
    change_history(a,id,false,Some(state.archived)).await
}

async fn archive_session(State(a): State<App>, Path(id): Path<String>, Json(state): Json<ArchiveState>) -> Api {
    change_history(a,id,true,Some(state.archived)).await
}

async fn vacuum(State(a): State<App>, Json(_): Json<serde_json::Map<String, Value>>) -> Api {
    static VACUUM: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = VACUUM.try_lock().map_err(|_| ApiError(StatusCode::CONFLICT, "VACUUM already running".into()))?;
    let mut conn = a.db.acquire().await?;
    let size = "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()";
    let before = sqlx::query_scalar::<_, i64>(size).fetch_one(&mut *conn).await?;
    sqlx::query("PRAGMA temp_store=FILE").execute(&mut *conn).await?;
    sqlx::query("VACUUM").execute(&mut *conn).await?;
    let after = sqlx::query_scalar::<_, i64>(size).fetch_one(&mut *conn).await?;
    let checkpoint = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").fetch_one(&mut *conn).await?;
    Ok(Json(json!({"before_bytes":before,"after_bytes":after,"checkpoint_complete":checkpoint.get::<i64,_>(0)==0})))
}

// Manual, credential-free refresh from one fixed public repository.
async fn rank_catalog(State(a): State<App>) -> Api {
    const URL:&str="https://raw.githubusercontent.com/hipotures/rad/main/matrix-multiplication-flip-graph/rank-catalog.json";
    let unavailable=||ApiError(StatusCode::BAD_GATEWAY,"Public rank catalog unavailable; existing results are unchanged".into());
    let mut response=a.client.get(URL).send().await.map_err(|_|unavailable())?;
    if !response.status().is_success() || response.content_length().is_some_and(|n|n>4*1024*1024){return Err(unavailable());}
    let mut bytes=Vec::new();
    while let Some(chunk)=response.chunk().await.map_err(|_|unavailable())?{
        if bytes.len()+chunk.len()>4*1024*1024{return Err(unavailable());}
        bytes.extend_from_slice(&chunk);
    }
    let raw:Value=visualis_protocol::parse_json(&bytes).map_err(|_|unavailable())?;
    let formats=raw["formats"].as_object().ok_or_else(unavailable)?;
    let mut records=serde_json::Map::new();
    for (op,sizes) in formats {
        if op.len()!=2||!op.bytes().all(|b|b.is_ascii_lowercase()){return Err(unavailable());}
        for (n,c) in sizes.as_object().ok_or_else(unavailable)? {
            if n.parse::<u32>().ok().filter(|n|(1..=128).contains(n)).is_none(){return Err(unavailable());}
            let rank=|v:&Value|v.as_u64().filter(|r|*r>0&&*r<=9007199254740991);
            let naive=rank(&c["naive"]).ok_or_else(unavailable)?;
            let zt=rank(&c["best_zt"]["rank"]);let overall=rank(&c["best_overall"]["rank"]);
            if zt.is_some_and(|r|r>naive)||overall.is_some_and(|r|r>naive)||matches!((overall,zt),(Some(a),Some(b)) if a>b){return Err(unavailable());}
            records.insert(format!("{op}{n}"),json!({"naive":naive,"zt":zt,"overall":overall,"ring":c["best_overall"]["ring"]}));
        }
    }
    if records.is_empty(){return Err(unavailable());}
    Ok(Json(json!({"records":records,"head_commit":raw["head_commit"],"updated_utc":raw["updated_utc"],"fetched_utc":chrono::Utc::now().to_rfc3339()})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchiveQuery {
    limit: Option<i64>,
    since_ms: Option<i64>,
    before_ms: Option<i64>,
    after_seq: Option<i64>,
    latest_snapshots: Option<bool>,
}
fn too_large() -> ApiError {
    ApiError(
        StatusCode::PAYLOAD_TOO_LARGE,
        "Choose a smaller window or download the complete archive".into(),
    )
}
fn append_json(body: &mut String, item: &str) -> Result<(), ApiError> {
    if body.len() + item.len() + 8 > 16 * 1024 * 1024 {
        return Err(too_large());
    }
    if !body.ends_with('[') {
        body.push(',');
    }
    body.push_str(item);
    Ok(())
}
fn prefix(id: &str) -> String {
    format!(r#"{{"protocol_version":1,"experiment_id":"{id}","definitions":["#)
}
fn missing() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "Experiment not found".into())
}
// Keep the slot until the transport releases the buffer, including slow peers.
struct WindowBody(String, tokio::sync::SemaphorePermit<'static>);
impl AsRef<[u8]> for WindowBody {
    fn as_ref(&self) -> &[u8] {
        let Self(body, _slot) = self;
        body.as_bytes()
    }
}
async fn archive(
    State(a): State<App>,
    Path(id): Path<String>,
    Query(q): Query<ArchiveQuery>,
) -> Result<Response, ApiError> {
    use tokio_stream::StreamExt;
    if !visualis_protocol::valid_id(&id) {
        return Err(bad("invalid experiment ID"));
    }
    static WINDOWS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let slot = WINDOWS.try_acquire().map_err(|_| {
        ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Archive busy, retry shortly".into(),
        )
    })?;
    let limit = q.limit.unwrap_or(10000);
    if !(1..=10000).contains(&limit) {
        return Err(bad("limit must be 1..10000"));
    }
    let since = q.since_ms.unwrap_or(i64::MIN);
    let before = q.before_ms.unwrap_or(i64::MAX);
    if since > before {
        return Err(bad("inverted time window"));
    }
    let mut tx = a.db.begin().await?;
    let cursor = sqlx::query_scalar::<_, i64>("SELECT cursor FROM history WHERE experiment_id=?")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or(0);
    let after = q.after_seq.unwrap_or(0);
    if !(0..=cursor).contains(&after) {
        return Err(bad("invalid cursor"));
    }
    let mut body = prefix(&id);
    let mut latest = None;
    {
        let mut defs = sqlx::query_scalar::<_, String>(
            "SELECT payload FROM definitions WHERE experiment_id=? ORDER BY version",
        )
        .bind(&id)
        .fetch(&mut *tx);
        while let Some(d) = defs.try_next().await? {
            append_json(&mut body, &d)?;
            latest = Some(d);
        }
    }
    let latest = latest.ok_or_else(missing)?;
    body.push_str("],\"measurements\":[");
    let compact = q.latest_snapshots.unwrap_or(false);
    let mut baseline = std::collections::BTreeSet::new();
    let mut append_paths = Vec::new();
    if compact {
        append_paths.push("$.resources".to_owned());
    }
    if compact || q.since_ms.is_some() {
        let cutoff = if compact { before } else { since.saturating_sub(1) };
        let previous_inventory = sqlx::query_scalar::<_, String>(
            "SELECT id FROM measurements INDEXED BY measurement_inventory WHERE experiment_id=?
             AND observed_ms<=? AND json_type(payload,'$.resources.inventory')='object'
             ORDER BY observed_ms DESC,id DESC LIMIT 1",
        )
        .bind(&id).bind(cutoff).fetch_optional(&mut *tx).await?;
        baseline.extend(previous_inventory);
    }
    if compact || q.since_ms.is_some() {
        let d: Value = serde_json::from_str(&latest)?;
        for ds in d["datasets"].as_array().into_iter().flatten() {
            if ds["mode"] == "append" {
                if let Some(dataset) = ds["id"].as_str() {
                    append_paths.push(format!("$.datasets.{dataset}"));
                }
                continue;
            }
            let query = if compact {
                "SELECT id FROM snapshots WHERE experiment_id=? AND dataset=? AND observed_ms<=? ORDER BY observed_ms DESC,id DESC LIMIT 1"
            } else {
                "SELECT id FROM snapshots WHERE experiment_id=? AND dataset=? AND observed_ms<? ORDER BY observed_ms DESC,id DESC LIMIT 1"
            };
            let prior = sqlx::query_scalar::<_, String>(query)
                .bind(&id)
                .bind(ds["id"].as_str())
                .bind(if compact { before } else { since })
                .fetch_optional(&mut *tx)
                .await?;
            if let Some(mid) = prior {
                baseline.insert(mid);
            }
        }
    }
    for mid in &baseline {
        let raw = sqlx::query_scalar::<_, String>(
            "SELECT payload FROM measurements WHERE experiment_id=? AND id=? AND seq>?",
        )
        .bind(&id)
        .bind(mid)
        .bind(after)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(raw) = raw {
            append_json(&mut body, &raw)?;
        }
    }
    if !compact || !append_paths.is_empty() {
        let (index, order) = if q.after_seq.is_some() {
            ("measurements_arrival", "seq")
        } else {
            ("measurements_time", "observed_ms,id")
        };
        let filter = if compact {
            "AND EXISTS (SELECT 1 FROM json_each(?) paths WHERE json_type(payload,paths.value) IS NOT NULL)"
        } else {
            ""
        };
        let sql = format!(
            "SELECT id,payload FROM measurements INDEXED BY {index} WHERE experiment_id=?
             AND observed_ms BETWEEN ? AND ? AND seq>? {filter} ORDER BY {order} LIMIT ?"
        );
        // Only the SQL fragments above are interpolated. IDs, times, paths and
        // limits are bound independently.
        let mut query = sqlx::query_as::<_, (String, String)>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(&id)
            .bind(since)
            .bind(before)
            .bind(after);
        if compact {
            query = query.bind(serde_json::to_string(&append_paths)?);
        }
        let mut rows = query.bind(limit + 1).fetch(&mut *tx);
        let mut n = 0;
        while let Some((mid, raw)) = rows.try_next().await? {
            n += 1;
            if n > limit {
                return Err(too_large());
            }
            if !baseline.contains(&mid) {
                append_json(&mut body, &raw)?;
            }
        }
    }
    tx.commit().await?;
    body.push_str("]}");
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_owned()),
            (
                header::HeaderName::from_static("x-visualis-cursor"),
                cursor.to_string(),
            ),
        ],
        axum::body::Bytes::from_owner(WindowBody(body, slot)),
    )
        .into_response())
}

// A single, consistent SQLite read snapshot, with backpressure. Abort the
// body on failure so a partial response cannot look like a complete archive.
async fn export(State(a): State<App>, Path(id): Path<String>) -> Result<Response, ApiError> {
    use axum::body::{Body, Bytes};
    use tokio_stream::{StreamExt, wrappers::ReceiverStream};
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    if !visualis_protocol::valid_id(&id) {
        return Err(bad("invalid experiment ID"));
    }
    let permit = SLOT.try_acquire().map_err(|_| {
        ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Another export is running".into(),
        )
    })?;
    let mut tx = a.db.begin().await?;
    if sqlx::query("SELECT 1 FROM definitions WHERE experiment_id=? LIMIT 1")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await?
        .is_none()
    {
        return Err(missing());
    }
    let disposition = format!("attachment; filename=\"{id}.json\"");
    let (send, recv) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(2);
    tokio::spawn(async move {
        let _permit = permit;
        let stream = async {
            let mut chunk = prefix(&id);
            for sql in [
                "SELECT payload FROM definitions WHERE experiment_id=? ORDER BY version",
                "SELECT payload FROM measurements WHERE experiment_id=? ORDER BY observed_ms,id",
            ] {
                let mut rows = sqlx::query_scalar::<_, String>(sql)
                    .bind(&id)
                    .fetch(&mut *tx);
                let mut first = true;
                while let Some(raw) = rows.try_next().await? {
                    if !first {
                        chunk.push(',');
                    }
                    first = false;
                    chunk.push_str(&raw);
                    if chunk.len() >= 65536 {
                        send.send(Ok(std::mem::take(&mut chunk).into())).await?;
                    }
                }
                if sql.contains("definitions") {
                    chunk.push_str("],\"measurements\":[");
                }
            }
            tx.commit().await?;
            chunk.push_str("]}");
            send.send(Ok(chunk.into())).await?;
            Ok::<_, anyhow::Error>(())
        };
        if !matches!(
            tokio::time::timeout(std::time::Duration::from_secs(600), stream).await,
            Ok(Ok(()))
        ) {
            drop(_permit);
            let _ = send
                .send(Err(std::io::Error::other("archive interrupted")))
                .await;
        }
    });
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_owned()),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        Body::from_stream(ReceiverStream::new(recv)),
    )
        .into_response())
}
// Compact analytical session export. A single SQLite read transaction
// keeps status, membership, reference snapshots and trajectories consistent.
// Keep every append batch, but only the latest replacement snapshot per
// dataset. The per-experiment full export remains the raw audit archive.
async fn session_export(State(a): State<App>, Path(id): Path<String>) -> Result<Response, ApiError> {
    use tokio_stream::StreamExt;
    const MAX_OUTPUT: usize = 16 * 1024 * 1024;
    const MAX_INPUT: usize = 64 * 1024 * 1024;
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _slot = SLOT.try_acquire().map_err(|_| ApiError(
        StatusCode::TOO_MANY_REQUESTS, "Another session summary is running".into()))?;
    if !visualis_protocol::valid_id(&id) { return Err(bad("invalid session ID")); }
    let too_large_session = || ApiError(StatusCode::PAYLOAD_TOO_LARGE,
        "Session summary exceeds the size limit; use individual experiment archives".into());
    let mut tx = a.db.begin().await?;
    let definitions = sqlx::query_scalar::<_, String>(
        "SELECT d.payload FROM definitions d
         WHERE json_extract(d.payload,'$.session.id')=? AND
         d.version=(SELECT max(x.version) FROM definitions x WHERE x.experiment_id=d.experiment_id)
         ORDER BY d.experiment_id LIMIT 1001")
        .bind(&id).fetch_all(&mut *tx).await?;
    if definitions.is_empty(){return Err(missing());}
    if definitions.len()>1000{return Err(too_large_session());}
    let mut input_bytes=0usize;
    let mut output_bytes=0usize;
    let mut experiments=Vec::new();
    let mut session_title=Value::Null;
    for raw in definitions {
        input_bytes=input_bytes.saturating_add(raw.len());
        if input_bytes>MAX_INPUT{return Err(too_large_session());}
        let def:Value=serde_json::from_str(&raw)?;
        let eid=def["experiment_id"].as_str().ok_or_else(||bad("invalid stored experiment ID"))?;
        if session_title.is_null(){session_title=def["session"]["title"].clone();}
        let mut snapshots=serde_json::Map::new();
        let mut append=serde_json::Map::new();
        let mut modes=std::collections::BTreeMap::new();
        for ds in def["datasets"].as_array().into_iter().flatten(){
            if let Some(name)=ds["id"].as_str(){
                modes.insert(name.to_owned(),ds["mode"].as_str().unwrap_or("").to_owned());
            }
        }
        let mut first=Value::Null;
        let mut last=Value::Null;
        let mut status=Value::Null;
        let mut count=0u64;
        {
            let mut rows=sqlx::query_scalar::<_,String>(
                "SELECT payload FROM measurements WHERE experiment_id=? ORDER BY observed_ms,id")
                .bind(eid).fetch(&mut *tx);
            while let Some(raw)=rows.try_next().await?{
                input_bytes=input_bytes.saturating_add(raw.len());
                if input_bytes>MAX_INPUT{return Err(too_large_session());}
                let mut m:Value=serde_json::from_str(&raw)?;
                let time=m["observed_at"].clone();
                if count==0{first=time.clone();}
                last=time.clone();status=m["status"].clone();count+=1;
                let mid=m["measurement_id"].clone();
                if let Some(data)=m.get_mut("datasets").and_then(Value::as_object_mut){
                    for (name,values) in std::mem::take(data){
                        let batch=json!({"observed_at":time,"measurement_id":mid,"rows":values});
                        match modes.get(&name).map(String::as_str){
                            Some("snapshot")=>{snapshots.insert(name,batch);}
                            Some("append")=>{
                                let batches=append.entry(name).or_insert_with(||json!([]));
                                batches.as_array_mut().expect("append dataset array").push(batch);
                            }
                            _=>return Err(bad("unknown stored dataset mode")),
                        }
                    }
                }
            }
        }
        let entry=json!({"id":eid,"title":def["title"],"description":def["description"],
            "definition_version":def["version"],"session":def["session"],"status":status,
            "first_observation":first,"last_observation":last,"measurement_count":count,
            "dataset_definitions":def["datasets"],"snapshots":snapshots,"append":append});
        output_bytes=output_bytes.saturating_add(serde_json::to_vec(&entry)?.len());
        if output_bytes>MAX_OUTPUT{return Err(too_large_session());}
        experiments.push(entry);
    }
    tx.commit().await?;
    let body=serde_json::to_vec(&json!({"schema_version":1,"kind":"visualis-session-summary",
        "session":{"id":id,"title":session_title},"exported_at":chrono::Utc::now().to_rfc3339(),
        "coverage":{"append":"all collected batches","snapshots":"latest collected batch per dataset",
            "resources":"omitted","witnesses":"not included","planned_unregistered":"not included as experiments"},
        "experiments":experiments}))?;
    if body.len()>MAX_OUTPUT{return Err(too_large_session());}
    Ok(([(header::CONTENT_TYPE,"application/json".to_owned()),
        (header::CONTENT_DISPOSITION,format!("attachment; filename=\"{id}-summary.json\"")),
        (header::CACHE_CONTROL,"no-store".to_owned())],body).into_response())
}
async fn probe(State(a): State<App>) -> StatusCode {
    match sqlx::query_scalar::<_, i64>("SELECT count(*)>=0 FROM sources")
        .fetch_one(&a.db)
        .await
    {
        Ok(1) => StatusCode::OK,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}
fn health_response(a: &App, ready: Option<bool>) -> Response {
    let live = a.alive();
    let pass = live && ready.unwrap_or(true);
    let status = if pass { "pass" } else { "fail" };
    let mut checks = json!({"heartbeat:age":[{"status":if live{"pass"}else{"fail"},"observedValue":a.age(),"observedUnit":"s"}],"heartbeat:count":[{"status":if live{"pass"}else{"fail"},"observedValue":a.heartbeat_count.load(Ordering::Relaxed)}]});
    if let Some(ok) = ready {
        checks["database:connection"] = json!([{"status":if ok{"pass"}else{"fail"}}]);
    }
    (
        if pass {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        [
            (header::CONTENT_TYPE, "application/health+json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Json(json!({"status":status,"checks":checks})),
    )
        .into_response()
}
async fn live(State(a): State<App>) -> Response {
    health_response(&a, None)
}
async fn ready(State(a): State<App>) -> Response {
    let ok = sqlx::query_scalar::<_, i64>("SELECT count(*)>=0 FROM sources")
        .fetch_one(&a.db)
        .await
        .is_ok();
    health_response(&a, Some(ok))
}
async fn status(State(a): State<App>) -> Response {
    let rss = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|s| s.parse::<u64>().ok())
        })
        .and_then(|n| n.checked_mul(1024))
        .filter(|n| *n > 0);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"schema":3,"status":if a.alive(){"pass"}else{"fail"},"process_rss_bytes":rss})),
    )
        .into_response()
}
fn asset(bytes: &'static [u8], mime: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response()
}
async fn home() -> Response {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        LIVE_HTML.replace("VISUALIS_UI_REVISION", UI_REVISION.as_str()),
    )
        .into_response()
}
async fn live_js() -> Response {
    asset(
        include_bytes!("../../../web/live/app.js"),
        "text/javascript; charset=utf-8",
    )
}
async fn favicon() -> Response {
    asset(FAVICON, "image/svg+xml")
}
async fn logo() -> Response {
    asset(LOGO, "image/svg+xml")
}
async fn shell_js() -> Response {
    asset(
        include_bytes!("../../../web/assets/shell.js"),
        "text/javascript; charset=utf-8",
    )
}
async fn shell_css() -> Response {
    asset(
        include_bytes!("../../../web/assets/shell.css"),
        "text/css; charset=utf-8",
    )
}
async fn renderer_js() -> Response {
    asset(
        include_bytes!("../../../web/renderer/renderer.js"),
        "text/javascript; charset=utf-8",
    )
}
async fn renderer_css() -> Response {
    asset(
        include_bytes!("../../../web/renderer/renderer.css"),
        "text/css; charset=utf-8",
    )
}
async fn echarts() -> Response {
    asset(
        include_bytes!("../../../web/vendor/echarts.min.js"),
        "text/javascript; charset=utf-8",
    )
}
async fn mechanics(Path(path): Path<String>) -> Response {
    match path.as_str() {
        "the-mechanics.js" => asset(
            include_bytes!("../../../web/vendor/the-mechanics/the-mechanics.js"),
            "text/javascript; charset=utf-8",
        ),
        "the-mechanics.css" => asset(
            include_bytes!("../../../web/vendor/the-mechanics/the-mechanics.css"),
            "text/css; charset=utf-8",
        ),
        "fonts.css" => asset(
            include_bytes!("../../../web/vendor/the-mechanics/fonts.css"),
            "text/css; charset=utf-8",
        ),
        "fonts/ibm-plex-sans-latin-400-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-sans-latin-400-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-sans-latin-500-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-sans-latin-500-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-sans-latin-600-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-sans-latin-600-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-sans-latin-700-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-sans-latin-700-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-sans-latin-ext-400-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-sans-latin-ext-400-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-sans-latin-ext-500-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-sans-latin-ext-500-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-sans-latin-ext-600-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-sans-latin-ext-600-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-sans-latin-ext-700-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-sans-latin-ext-700-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-mono-latin-400-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-mono-latin-400-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-mono-latin-500-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-mono-latin-500-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-mono-latin-600-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-mono-latin-600-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-mono-latin-700-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-mono-latin-700-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-mono-latin-ext-400-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-mono-latin-ext-400-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-mono-latin-ext-500-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-mono-latin-ext-500-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-mono-latin-ext-600-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-mono-latin-ext-600-normal.woff2"
            ),
            "font/woff2",
        ),
        "fonts/ibm-plex-mono-latin-ext-700-normal.woff2" => asset(
            include_bytes!(
                "../../../web/vendor/the-mechanics/fonts/ibm-plex-mono-latin-ext-700-normal.woff2"
            ),
            "font/woff2",
        ),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}
pub async fn router(a: App) -> Result<Router> {
    // Keep the same Laravel Rust bootstrap as the existing dashboards. Axum
    // owns the typed API extractors and exact embedded asset routes.
    let application = Application::configure()
        .with_routing(|routing, _| {
            routing.routes(|_r: &mut LaravelRouter| {});
        })
        .with_middleware(|middleware, _| {
            middleware.remove::<TrustHosts>();
        })
        .try_create()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    application
        .boot()
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let api = Router::new()
        .route("/", get(home))
        .route("/live/app.js", get(live_js))
        .route("/assets/favicon.svg", get(favicon))
        .route("/assets/logo.svg", get(logo))
        .route("/assets/shell.js", get(shell_js))
        .route("/assets/shell.css", get(shell_css))
        .route("/renderer/renderer.js", get(renderer_js))
        .route("/renderer/renderer.css", get(renderer_css))
        .route("/vendor/echarts.min.js", get(echarts))
        .route("/vendor/the-mechanics/{*path}", get(mechanics))
        .route("/health/probe", get(probe))
        .route("/health/live", get(live))
        .route("/health/ready", get(ready))
        .route("/.well-known/homestack/status", get(status))
        .route("/api/v1/settings", get(get_settings).patch(update_settings))
        .route("/api/v1/sources", get(source_list).post(add_source))
        .route(
            "/api/v1/sources/{id}",
            patch(set_enabled).put(edit_source).delete(remove_source),
        )
        .route("/api/v1/experiments", get(experiments))
        .route("/api/v1/experiments/{id}", delete(delete_experiment).patch(archive_experiment))
        .route("/api/v1/sessions/{id}", delete(delete_session).patch(archive_session))
        .route("/api/v1/maintenance", get(maintenance_stats))
        .route("/api/v1/maintenance/vacuum", post(vacuum))
        .route("/api/v1/rank-catalog", get(rank_catalog))
        .route("/api/v1/archives/{id}", get(archive))
        .route("/api/v1/exports/{id}", get(export))
        .route("/api/v1/session-exports/{id}", get(session_export))
        .layer(axum::extract::DefaultBodyLimit::max(8192))
        .layer(axum::middleware::map_response(|mut response:Response| async move {
            let headers = response.headers_mut();
            headers.insert("x-visualis-ui-revision", header::HeaderValue::from_str(UI_REVISION.as_str()).expect("hex revision"));
            headers.insert(header::CACHE_CONTROL,"no-store".parse().unwrap());
            headers.insert(header::X_CONTENT_TYPE_OPTIONS,"nosniff".parse().unwrap());
            headers.insert(header::CONTENT_SECURITY_POLICY,"default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'none'".parse().unwrap());
            response
        }))
        .with_state(a);
    Ok(application.into_router().merge(api))
}
