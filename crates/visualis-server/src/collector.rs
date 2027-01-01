//! Poll sources independently. A page is atomic for storage errors, while
//! malformed or conflicting items never acquire permission to ACK.
use crate::App;
mod continuation;
pub(crate) use continuation::has_successor;
use anyhow::{Context, Result, ensure};
use visualis_protocol::{
    MAX_BATCH_BYTES, MAX_FILE_BYTES, compatible, id, parse_json, time_ms, validate_definition,
    validate_measurement, version,
};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    time::Duration,
};

struct Source {
    id: String,
    url: String,
    token: String,
}
impl Source {
    async fn current(&self, db: &SqlitePool) -> Result<()> {
        sqlx::query("SELECT 1 FROM sources WHERE id=? AND url=? AND token=? AND enabled=1")
            .bind(&self.id)
            .bind(&self.url)
            .bind(&self.token)
            .fetch_one(db)
            .await
            .context("source settings changed")?;
        Ok(())
    }
}

async fn request(
    a: &App,
    s: &Source,
    path: &str,
    body: Option<Value>,
    limit: usize,
) -> Result<Value> {
    s.current(&a.db).await?;
    let url = format!("{}{}", s.url, path);
    let req = if let Some(body) = body {
        a.client.post(url).json(&body)
    } else {
        a.client.get(url)
    };
    let mut response = req
        .bearer_auth(&s.token)
        .header("X-Visualis-Resource-Telemetry", "2")
        .header("X-Visualis-Host-Hw-Telemetry", "2")
        .send()
        .await?
        .error_for_status()?;
    ensure!(response.status().is_success(), "unexpected HTTP status");
    ensure!(
        response.content_length().is_none_or(|n| n <= limit as u64),
        "response too large"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= limit, "response too large");
        bytes.extend_from_slice(&chunk);
    }
    Ok(parse_json(&bytes)?)
}

async fn deleted(db: &SqlitePool, exp: &str) -> Result<bool> {
    Ok(sqlx::query_scalar::<_, i64>("SELECT EXISTS(SELECT 1 FROM deleted_experiments WHERE experiment_id=?)")
        .bind(exp).fetch_one(db).await? != 0)
}

async fn import_definition(a: &App, s: &Source, exp: &str, ver: u64) -> Result<()> {
    let v = request(
        a,
        s,
        &format!("/api/v1/experiments/{exp}/definitions/{ver}"),
        None,
        MAX_FILE_BYTES,
    )
    .await?;
    ensure!(
        v["experiment_id"] == exp && v["version"] == ver,
        "definition identity mismatch"
    );
    validate_definition(&v)?;
    s.current(&a.db).await?;
    // Check even the originating source. A replaced definition must not
    // authorize importing pending data against a different archived version.
    let saved = sqlx::query_scalar::<_, String>(
        "SELECT payload FROM definitions WHERE experiment_id=? AND version=?",
    )
    .bind(exp)
    .bind(ver as i64)
    .fetch_optional(&a.db)
    .await?;
    if let Some(raw) = saved {
        ensure!(
            serde_json::from_str::<Value>(&raw)? == v,
            "definition version reused with different content"
        );
        return Ok(());
    }
    let mut tx = a.db.begin_with("BEGIN IMMEDIATE").await?;
    if sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM deleted_experiments WHERE experiment_id=?)",
    )
    .bind(exp)
    .fetch_one(&mut *tx)
    .await?
        != 0
    {
        return Ok(());
    }
    let mut layouts = Vec::new();
    {
        use tokio_stream::StreamExt;
        let mut existing = sqlx::query_scalar::<_, String>(
            "SELECT payload FROM definitions WHERE experiment_id=?",
        )
        .bind(exp)
        .fetch(&mut *tx);
        while let Some(raw) = existing.try_next().await? {
            let old: Value = serde_json::from_str(&raw)?;
            if old["version"] == ver {
                ensure!(old == v, "concurrent definition conflict");
                return Ok(());
            }
            compatible(&old, &v)?;
            // A link can arrive before or after an earlier unlinked layout.
            // Already linked versions have passed the same ancestor checks.
            if old.get("continuation").is_some() != v.get("continuation").is_some() {
                layouts.push(old);
            }
        }
    }
    continuation::check_link(&mut tx, &v, &layouts).await?;
    sqlx::query("INSERT INTO definitions(experiment_id,version,payload,source_id) VALUES(?,?,?,?) ON CONFLICT(experiment_id,version) DO NOTHING")
        .bind(exp).bind(ver as i64).bind(serde_json::to_string(&v)?).bind(&s.id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

struct Pending<'a> {
    exp: &'a str,
    verified: BTreeSet<u64>,
    after: Option<String>,
}

async fn save_batch(
    db: &SqlitePool,
    s: &Source,
    p: &Pending<'_>,
    values: &[Value],
) -> Result<(Vec<String>, Vec<String>)> {
    let exp = p.exp;
    let mut definitions = HashMap::<u64, Value>::new();
    let mut seen = BTreeSet::new();
    let mut duplicated = BTreeSet::new();
    for v in values {
        if let Ok(mid) = id(&v["measurement_id"])
            && !seen.insert(mid)
        {
            duplicated.insert(mid);
        }
    }
    let mut valid = Vec::new();
    for v in values {
        let ver = v["definition_version"].as_u64().unwrap_or_default();
        if p.verified.contains(&ver)
            && let std::collections::hash_map::Entry::Vacant(slot) = definitions.entry(ver)
        {
            let raw = sqlx::query_scalar::<_, String>(
                "SELECT payload FROM definitions WHERE experiment_id=? AND version=?",
            )
            .bind(exp)
            .bind(ver as i64)
            .fetch_one(db)
            .await?;
            slot.insert(serde_json::from_str(&raw)?);
        }
        let mid = id(&v["measurement_id"]).unwrap_or_default();
        let checked = (|| -> Result<()> {
            ensure!(!duplicated.contains(mid), "duplicate ID in batch");
            let d = definitions
                .get(&ver)
                .context("missing or conflicting definition")?;
            validate_measurement(v, d)?;
            let payload = serde_json::to_string(v)?;
            ensure!(payload.len() <= MAX_FILE_BYTES, "oversized measurement");
            valid.push((mid, ver, time_ms(&v["observed_at"])?, payload, v));
            Ok(())
        })();
        if let Err(e) = checked {
            eprintln!("source {} retained {exp}/{mid}: {e:#}", s.id);
        }
    }
    let mut ack = Vec::new();
    let mut inventory_ack = Vec::new();
    if valid.is_empty() {
        return Ok((ack, inventory_ack));
    }
    s.current(db).await?;
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    if sqlx::query_scalar::<_, i64>("SELECT EXISTS(SELECT 1 FROM deleted_experiments WHERE experiment_id=?)")
        .bind(exp).fetch_one(&mut *tx).await? != 0 {
        return Ok((ack, inventory_ack));
    }
    let bounds = continuation::time_bounds(&mut tx, exp).await?;
    for (mid, ver, observed, payload, v) in valid {
        if !bounds.contains(observed, mid) {
            eprintln!("source {} retained {exp}/{mid}: outside continuation interval", s.id);
            continue;
        }
        let inventory = v["resources"].get("inventory");
        let mut stored_inventory = inventory.is_some();
        let inserted=sqlx::query("INSERT INTO measurements(experiment_id,id,version,observed_ms,payload,source_id) VALUES(?,?,?,?,?,?) ON CONFLICT(experiment_id,id) DO NOTHING")
            .bind(exp).bind(mid).bind(ver as i64).bind(observed).bind(payload).bind(&s.id).execute(&mut *tx).await?;
        if inserted.rows_affected() == 0 {
            let raw = sqlx::query_scalar::<_, String>(
                "SELECT payload FROM measurements WHERE experiment_id=? AND id=?",
            )
            .bind(exp)
            .bind(mid)
            .fetch_one(&mut *tx)
            .await?;
            let mut stored: Value = serde_json::from_str(&raw)?;
            stored_inventory = inventory
                .is_some_and(|snapshot| stored["resources"].get("inventory") == Some(snapshot));
            let mut retry = v.clone();
            // A retry can outlive the source's in-memory sensor history.
            // Preserve the first committed enrichment and compare producer data.
            for measurement in [&mut stored, &mut retry] {
                if let Some(object) = measurement.as_object_mut() {
                    object.remove("resources");
                }
            }
            if stored != retry {
                eprintln!(
                    "source {} retained {exp}/{mid}: measurement ID conflict",
                    s.id
                );
                continue;
            }
        }
        if stored_inventory {
            inventory_ack.push(mid.to_owned());
        }
        ack.push(mid.to_owned());
    }
    // Only the successful FULL synchronous WAL commit releases the IDs.
    tx.commit().await?;
    Ok((ack, inventory_ack))
}

async fn page(a: &App, s: &Source, p: &mut Pending<'_>) -> Result<bool> {
    let base = format!("/api/v1/experiments/{}", p.exp);
    let suffix = p
        .after
        .as_deref()
        .map(|k| format!("&after={k}"))
        .unwrap_or_default();
    // Bound decoded page memory even when all registered sources catch up.
    static PAGES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let slot = PAGES.acquire().await?;
    let b = request(
        a,
        s,
        &format!("{base}/measurements?limit=100{suffix}"),
        None,
        MAX_BATCH_BYTES,
    )
    .await?;
    let rows = b["measurements"].as_array().context("invalid batch")?;
    ensure!(rows.len() <= 100, "batch too large");
    let (ids, inventory_ids) = save_batch(&a.db, s, p, rows).await?;
    let rejected = ids.len() != rows.len() || b["rejected"].as_u64().unwrap_or_default() != 0;
    let next_after = b["next_after"].clone();
    drop(b);
    drop(slot);
    if !ids.is_empty() {
        let mut ack = json!({"ids":ids});
        if !inventory_ids.is_empty() {
            ack["inventory_ids"] = json!(inventory_ids);
        }
        let response = request(a, s, &format!("{base}/ack"), Some(ack), MAX_FILE_BYTES).await?;
        let got = response["acknowledged"]
            .as_array()
            .context("invalid ACK response")?;
        let unique: BTreeSet<_> = got.iter().map(|x| x.as_str().unwrap_or("")).collect();
        ensure!(
            got.len() == ids.len() && unique == ids.iter().map(String::as_str).collect(),
            "incomplete ACK"
        );
    }
    p.after = if next_after.is_null() {
        None
    } else {
        let next = id(&next_after)?;
        ensure!(
            p.after.as_deref().is_none_or(|k| k < next),
            "invalid page continuation"
        );
        Some(next.to_owned())
    };
    Ok(rejected)
}

async fn one(a: &App, s: &Source) -> Result<()> {
    let inv = request(a, s, "/api/v1/experiments", None, MAX_BATCH_BYTES).await?;
    let experiments = inv["experiments"].as_array().context("invalid inventory")?;
    let mut pending = VecDeque::new();
    let mut failed = inv["rejected"].as_u64().unwrap_or_default() != 0;
    for experiment in experiments {
        let (Ok(exp), Some(versions)) = (id(&experiment["id"]), experiment["versions"].as_array())
        else {
            failed = true;
            continue;
        };
        if deleted(&a.db, exp).await? { continue; }
        let has_pending = experiment["has_pending"].as_bool().unwrap_or(true);
        let mut verified = BTreeSet::new();
        for v in versions {
            let Ok(ver) = version(v) else {
                failed = true;
                continue;
            };
            if !has_pending {
                let known = sqlx::query_scalar::<_, i64>(
                    "SELECT EXISTS(SELECT 1 FROM definitions WHERE experiment_id=? AND version=?)",
                )
                .bind(exp)
                .bind(ver as i64)
                .fetch_one(&a.db)
                .await?
                    != 0;
                if known {
                    continue;
                }
            }
            match import_definition(a, s, exp, ver).await {
                Ok(()) => {
                    verified.insert(ver);
                }
                Err(e) => {
                    failed = true;
                    eprintln!("source {} {exp} definition {ver}: {e:#}", s.id);
                }
            }
        }
        if has_pending && !verified.is_empty() {
            pending.push_back(Pending {
                exp,
                verified,
                after: None,
            });
        }
    }
    // Round-robin across experiments. Never restart at the first page merely
    // because a whole page was malformed or conflicted with existing history.
    while let Some(mut p) = pending.pop_front() {
        if deleted(&a.db, p.exp).await? { continue; }
        match page(a, s, &mut p).await {
            Ok(rejected) => {
                failed |= rejected;
                if p.after.is_some() {
                    pending.push_back(p);
                }
            }
            Err(e) => {
                failed = true;
                eprintln!("source {} {} batch: {e:#}", s.id, p.exp);
            }
        }
    }
    ensure!(!failed, "one or more entries failed synchronization");
    Ok(())
}
struct Jobs(HashMap<String, tokio::task::JoinHandle<()>>);
impl Drop for Jobs {
    fn drop(&mut self) {
        for job in self.0.values() {
            job.abort();
        }
    }
}
pub async fn run(a: App) {
    use std::sync::atomic::Ordering;
    let mut guard = Jobs(HashMap::new());
    let jobs = &mut guard.0;
    loop {
        let rows = match sqlx::query("SELECT id,url,token FROM sources WHERE enabled=1")
            .fetch_all(&a.db)
            .await
        {
            Ok(rows) => rows,
            Err(e) => {
                eprintln!("source list: {e}");
                let seconds = a.poll_seconds.load(Ordering::Relaxed).clamp(1, 3600);
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(seconds)) => {}
                    _ = a.poll_notify.notified() => {}
                }
                continue;
            }
        };
        let enabled: BTreeSet<String> = rows.iter().filter_map(|r| r.try_get("id").ok()).collect();
        jobs.retain(|id, job| {
            if !enabled.contains(id) {
                job.abort();
                false
            } else {
                !job.is_finished()
            }
        });
        for row in rows {
            let s = Source {
                id: row.get("id"),
                url: row.get("url"),
                token: row.get("token"),
            };
            if jobs.contains_key(&s.id) {
                continue;
            }
            let key = s.id.clone();
            let app = a.clone();
            jobs.insert(key,tokio::spawn(async move{
                let result=one(&app,&s).await;
                let update=if let Err(e)=result{
                    // Persist only a bounded generic error; no URL/token or response body in UI.
                    eprintln!("source {} sync failed: {e:#}",s.id);
                    sqlx::query("UPDATE sources SET last_error='Synchronization failed; check source and server logs' WHERE id=? AND url=? AND token=? AND enabled=1").bind(&s.id).bind(&s.url).bind(&s.token).execute(&app.db).await
                }else{sqlx::query("UPDATE sources SET last_success=?,last_error=NULL WHERE id=? AND url=? AND token=? AND enabled=1").bind(chrono::Utc::now().to_rfc3339()).bind(&s.id).bind(&s.url).bind(&s.token).execute(&app.db).await};
                if let Err(e)=update{eprintln!("source status: {e}");}
            }));
        }
        let seconds = a.poll_seconds.load(Ordering::Relaxed).clamp(1, 3600);
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(seconds)) => {}
            _ = a.poll_notify.notified() => {}
        }
    }
}
