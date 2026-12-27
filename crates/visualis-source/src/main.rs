//! Immutable-file spool transport with local experiment resource readings.
mod host_hw;
mod host_monitor;
mod sandbox;
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::{Path as RoutePath, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use clap::{Parser, Subcommand};
use visualis_protocol::{MAX_BATCH_BYTES, MAX_BATCH_FILES, MAX_FILE_BYTES, valid_id};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const MAX_POLL_LOG: usize = 100;
#[derive(Parser)]
#[command(name = "visualis-source")]
struct Settings {
    #[command(subcommand)]
    command: Option<Commands>,
    #[arg(long, env = "VISUALIS_SPOOL")]
    spool: Option<PathBuf>,
    #[arg(long, env = "VISUALIS_SOURCE_BIND", default_value = "127.0.0.1:8790")]
    bind: std::net::SocketAddr,
    #[arg(long, env = "VISUALIS_SOURCE_TOKEN", hide_env_values = true)]
    token: Option<String>,
    /// Host sampling interval; zero disables host monitoring.
    #[arg(long, env = "VISUALIS_HOST_MONITOR_SECONDS", default_value_t = 30)]
    host_monitor_seconds: u64,
    /// Remove empty idle experiment directories older than this many hours (0 disables).
    #[arg(long, env = "VISUALIS_SPOOL_GC_HOURS", default_value_t = 24)]
    spool_gc_hours: u64,
    /// Override Linux resctrl root or mon_data directory (defaults to /sys/fs/resctrl or /mnt/resctrl).
    #[arg(long, env = "VISUALIS_RESCTRL_DIR")]
    resctrl_dir: Option<PathBuf>,
}
#[derive(Subcommand)]
enum Commands {
    /// Stream standalone host hardware telemetry into the spool without a compute job.
    Sandbox(sandbox::SandboxArgs),
}
#[derive(Clone)]
struct App {
    root: PathBuf,
    token: Arc<str>,
    resources: host_monitor::History,
    resource_period: Duration,
    inventory_delivery: Arc<Mutex<std::collections::BTreeMap<String, InventoryDelivery>>>,
    poll_log: Arc<Mutex<PollLog>>,
}
#[derive(Default)]
struct PollLog {
    last: Option<Instant>,
    entries: VecDeque<Value>,
}
fn record_poll(poll_log: &Mutex<PollLog>, experiments: usize, pending: usize, rejected: usize) {
    let now_mono = Instant::now();
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut log = poll_log.lock().unwrap_or_else(|e| e.into_inner());
    let dt_s = log
        .last
        .replace(now_mono)
        .map(|prev| ((now_mono.saturating_duration_since(prev)).as_secs_f64() * 10.0).round() / 10.0);
    if log.entries.len() >= MAX_POLL_LOG {
        log.entries.pop_front();
    }
    log.entries.push_back(json!({
        "at": at,
        "dt_s": dt_s,
        "experiments": experiments,
        "pending": pending,
        "rejected": rejected,
    }));
}
async fn polls(State(a): State<App>, h: HeaderMap) -> Api {
    authorize(&a, &h)?;
    let entries: Vec<Value> = a
        .poll_log
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entries
        .iter()
        .cloned()
        .collect();
    Ok(Json(json!({"max": MAX_POLL_LOG, "polls": entries})))
}
#[derive(Default)]
struct InventoryDelivery {
    confirmed: Option<Value>,
    offered: Option<(String, Value)>,
}
struct Error(StatusCode, String);
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
type Api = std::result::Result<Json<Value>, Error>;
fn bad(e: impl ToString) -> Error {
    Error(StatusCode::BAD_REQUEST, e.to_string())
}
fn authorize(a: &App, h: &HeaderMap) -> std::result::Result<(), Error> {
    let s = h
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if s.len() == a.token.len()
        && s.bytes()
            .zip(a.token.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
    {
        Ok(())
    } else {
        Err(Error(StatusCode::UNAUTHORIZED, "unauthorized".into()))
    }
}
fn directory(p: &Path) -> Result<()> {
    let m = fs::symlink_metadata(p)?;
    ensure!(
        m.is_dir() && !m.file_type().is_symlink(),
        "not a regular directory"
    );
    Ok(())
}
fn experiment(a: &App, id: &str) -> Result<PathBuf> {
    ensure!(valid_id(id), "invalid experiment ID");
    let p = a.root.join(id);
    directory(&p)?;
    Ok(p)
}
fn read_json(p: &Path) -> Result<Value> {
    let m = fs::symlink_metadata(p)?;
    ensure!(
        m.is_file() && !m.file_type().is_symlink() && m.len() <= MAX_FILE_BYTES as u64,
        "invalid or oversized JSON file"
    );
    let mut bytes = Vec::new();
    fs::File::open(p)?
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_FILE_BYTES, "oversized JSON file");
    Ok(visualis_protocol::parse_json(&bytes)?)
}
fn versions(p: &Path, rejected: &mut usize) -> Result<Vec<u64>> {
    directory(p)?;
    let mut versions = Vec::new();
    for e in fs::read_dir(p)? {
        let path = e?.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|x| x.to_str())
            .unwrap_or_default();
        if let Ok(n) = stem.parse::<u64>()
            && n > 0
            && n <= 99_999_999
            && stem == format!("{n:08}")
        {
            versions.push(n);
        } else {
            eprintln!("invalid definition filename {path:?}");
            *rejected += 1;
        }
    }
    versions.sort_unstable();
    Ok(versions)
}
async fn blocking(f: impl FnOnce() -> Result<Value> + Send + 'static) -> Api {
    let value = tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "worker failure".into()))?
        .map_err(|e| {
            eprintln!("spool error: {e:#}");
            Error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "spool entry invalid or inaccessible".into(),
            )
        })?;
    Ok(Json(value))
}
async fn health(State(a): State<App>) -> Response {
    match tokio::task::spawn_blocking(move || fs::read_dir(a.root).map(|_| ())).await {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({"status":"pass"}))).into_response(),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"status":"fail"})),
        )
            .into_response(),
    }
}
fn has_pending_json(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .path()
            .extension()
            .is_some_and(|ext| ext == "json")
    })
}
async fn inventory(State(a): State<App>, h: HeaderMap) -> Api {
    authorize(&a, &h)?;
    blocking(move || {
        directory(&a.root)?;
        let mut out = Vec::new();
        let mut rejected = 0;
        for entry in fs::read_dir(&a.root)? {
            let candidate = (|| -> Result<()> {
                let entry = entry?;
                let ft = entry.file_type()?;
                if !ft.is_dir() {
                    ensure!(!ft.is_symlink(), "symlink at spool root");
                    return Ok(());
                }
                let name = entry.file_name();
                let id = name.to_str().unwrap_or_default();
                ensure!(valid_id(id), "invalid experiment directory {name:?}");
                let dir = entry.path().join("definitions");
                // A producer can be creating a directory before its first definition.
                if !dir.try_exists()? {
                    return Ok(());
                }
                let versions = versions(&dir, &mut rejected)?;
                if !versions.is_empty() {
                    let has_pending = has_pending_json(&entry.path().join("pending"));
                    out.push(json!({"id":id,"versions":versions,"has_pending":has_pending}));
                }
                Ok(())
            })();
            if let Err(e) = candidate {
                rejected += 1;
                eprintln!("inventory entry: {e:#}");
            }
        }
        out.sort_by(|x, y| x["id"].as_str().cmp(&y["id"].as_str()));
        let pending = out.iter().filter(|x| x["has_pending"] == true).count();
        record_poll(&a.poll_log, out.len(), pending, rejected);
        Ok(json!({"experiments":out,"rejected":rejected}))
    })
    .await
}
async fn definition(
    State(a): State<App>,
    RoutePath((id, v)): RoutePath<(String, u64)>,
    h: HeaderMap,
) -> Api {
    authorize(&a, &h)?;
    if !valid_id(&id) || v == 0 || v > 99_999_999 {
        return Err(bad("invalid experiment or version"));
    }
    blocking(move || {
        let dir = experiment(&a, &id)?.join("definitions");
        directory(&dir)?;
        let x = read_json(&dir.join(format!("{v:08}.json")))?;
        ensure!(
            x["experiment_id"].as_str() == Some(id.as_str()) && x["version"].as_u64() == Some(v),
            "definition identity mismatch"
        );
        Ok(x)
    })
    .await
}
#[derive(Deserialize)]
struct BatchQuery {
    limit: Option<usize>,
    after: Option<String>,
}

fn page(
    a: &App,
    dir: &Path,
    exp: &str,
    limit: usize,
    after: Option<&str>,
    extended: bool,
    hw_version: u8,
) -> Result<Value> {
    use std::collections::BTreeSet;
    if !dir.try_exists()? {
        return Ok(json!({"measurements":[],"rejected":0}));
    }
    directory(dir)?;
    // Bound the selection even when an experiment has a large backlog.
    // Filenames are ordered by stem, not extension (e.g. "a" precedes "a-1").
    let mut names = BTreeSet::new();
    let mut rejected = 0;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|x| x.to_str())
            .unwrap_or_default();
        if !valid_id(name) {
            if after.is_none() {
                rejected += 1;
                eprintln!("invalid pending filename {path:?}");
            }
            continue;
        }
        if after.is_some_and(|k| name <= k) {
            continue;
        }
        names.insert(name.to_string());
        if names.len() > limit + 1 {
            names.pop_last();
        }
    }
    let mut out = Vec::new();
    let mut size = 256;
    let mut last = None;
    let mut more = false;
    let resources = a.resources.read().expect("resource history lock").clone();
    let mut sent_inventory = false;
    for (index, name) in names.into_iter().enumerate() {
        if index >= limit {
            more = true;
            break;
        }
        let path = dir.join(format!("{name}.json"));
        let item = read_json(&path).and_then(|x| {
            ensure!(
                x["experiment_id"] == exp && x["measurement_id"] == name,
                "measurement identity mismatch"
            );
            Ok(x)
        });
        match item {
            Ok(mut x) => {
                let enriched = x.get("resources").is_none();
                host_monitor::attach_with_hw(
                    &resources,
                    a.resource_period,
                    extended,
                    hw_version,
                    &mut x,
                );
                let inventory = enriched
                    .then(|| {
                        x.get_mut("resources")
                            .and_then(Value::as_object_mut)
                            .and_then(|resource| resource.remove("inventory"))
                    })
                    .flatten();
                let mut delivery = inventory.as_ref().filter(|_| !sent_inventory).map(|_| {
                    a.inventory_delivery
                        .lock()
                        .expect("inventory delivery lock")
                });
                if let (Some(inventory), Some(delivery)) = (inventory, delivery.as_mut()) {
                    if delivery.get(exp).and_then(|state| state.confirmed.as_ref())
                        != Some(&inventory)
                    {
                        x["resources"]["inventory"] = inventory;
                    }
                }
                let mut bytes = serde_json::to_vec(&x)?.len();
                if enriched && bytes > MAX_FILE_BYTES {
                    if let Some(resources) = x.get_mut("resources").and_then(Value::as_object_mut) {
                        resources.remove("inventory");
                    }
                    bytes = serde_json::to_vec(&x)?.len();
                    if bytes > MAX_FILE_BYTES {
                        x.as_object_mut()
                            .expect("measurement object")
                            .remove("resources");
                        bytes = serde_json::to_vec(&x)?.len();
                    }
                }
                size += bytes + 1;
                if size > MAX_BATCH_BYTES.min(2 * 1024 * 1024) {
                    more = true;
                    break;
                }
                if let (Some(inventory), Some(delivery)) =
                    (x["resources"].get("inventory"), delivery.as_mut())
                {
                    if !delivery.contains_key(exp) && delivery.len() >= 1024 {
                        delivery.pop_first();
                    }
                    delivery.entry(exp.to_owned()).or_default().offered =
                        Some((name.clone(), inventory.clone()));
                    sent_inventory = true;
                }
                out.push(x);
            }
            Err(e) => {
                rejected += 1;
                eprintln!("retained {path:?}: {e:#}");
            }
        }
        last = Some(name);
    }
    Ok(json!({"measurements":out,"rejected":rejected,"next_after":if more{last}else{None}}))
}
async fn measurements(
    State(a): State<App>,
    RoutePath(id): RoutePath<String>,
    Query(q): Query<BatchQuery>,
    h: HeaderMap,
) -> Api {
    authorize(&a, &h)?;
    let extended = h
        .get("X-Visualis-Resource-Telemetry")
        .is_some_and(|version| version == "2");
    let hw_version = if extended {
        h.get("X-Visualis-Host-Hw-Telemetry")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(0)
    } else {
        0
    };
    let limit = q.limit.unwrap_or(100);
    if !valid_id(&id)
        || !(1..=MAX_BATCH_FILES).contains(&limit)
        || q.after.as_deref().is_some_and(|x| !valid_id(x))
    {
        return Err(bad("invalid experiment, continuation or limit"));
    }
    blocking(move || {
        page(
            &a,
            &experiment(&a, &id)?.join("pending"),
            &id,
            limit,
            q.after.as_deref(),
            extended,
            hw_version,
        )
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ack {
    ids: Vec<String>,
    #[serde(default)]
    inventory_ids: Vec<String>,
}
async fn ack(
    State(a): State<App>,
    RoutePath(id): RoutePath<String>,
    h: HeaderMap,
    Json(q): Json<Ack>,
) -> Api {
    authorize(&a, &h)?;
    let unique: std::collections::BTreeSet<_> = q.ids.iter().collect();
    if !valid_id(&id)
        || q.ids.is_empty()
        || q.ids.len() > MAX_BATCH_FILES
        || unique.len() != q.ids.len()
        || q.ids.iter().any(|x| !valid_id(x))
        || q.inventory_ids.len() > q.ids.len()
        || q.inventory_ids.iter().any(|id| !unique.contains(id))
    {
        return Err(bad("invalid ACK"));
    }
    blocking(move || {
        let p = experiment(&a, &id)?.join("pending");
        if p.try_exists()? {
            directory(&p)?;
        }
        for id in &q.ids {
            let f = p.join(format!("{id}.json"));
            match fs::symlink_metadata(&f) {
                Ok(m) => {
                    ensure!(
                        m.is_file() && !m.file_type().is_symlink(),
                        "invalid ACK target"
                    );
                    match fs::remove_file(&f) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        #[cfg(unix)]
        if p.try_exists()? {
            fs::File::open(&p)?.sync_all()?;
        }
        let mut delivery = a
            .inventory_delivery
            .lock()
            .expect("inventory delivery lock");
        if let Some(state) = delivery.get_mut(&id)
            && state
                .offered
                .as_ref()
                .is_some_and(|(mid, _)| q.inventory_ids.contains(mid))
            && let Some((_, inventory)) = state.offered.take()
        {
            state.confirmed = Some(inventory);
        }
        Ok(json!({"acknowledged":q.ids}))
    })
    .await
}
/// Remove idle experiment directories whose `pending/` is empty and whose newest
/// metadata timestamp is older than `max_age`. Uses `remove_dir` so unexpected
/// files or subdirectories are never deleted.
fn gc_spool(root: &Path, max_age: Duration, now: std::time::SystemTime) -> usize {
    let Ok(entries) = fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let Some(id) = name.to_str() else {
            continue;
        };
        if !valid_id(id) {
            continue;
        }
        let exp = entry.path();
        let Ok(exp_meta) = fs::symlink_metadata(&exp) else {
            continue;
        };
        let mut latest = match exp_meta.modified() {
            Ok(t) => t,
            Err(_) => continue,
        };
        let pending = exp.join("pending");
        if let Ok(pmeta) = fs::symlink_metadata(&pending) {
            if !pmeta.is_dir() || pmeta.file_type().is_symlink() {
                continue;
            }
            if let Ok(t) = pmeta.modified()
                && t > latest
            {
                latest = t;
            }
            // Skip if pending/ has ANY entry (including .tmp or malformed files).
            let Ok(mut piter) = fs::read_dir(&pending) else {
                continue;
            };
            if piter.next().is_some() {
                continue;
            }
        }
        let defs = exp.join("definitions");
        let mut def_files = Vec::new();
        let mut safe = true;
        if let Ok(dmeta) = fs::symlink_metadata(&defs) {
            if !dmeta.is_dir() || dmeta.file_type().is_symlink() {
                continue;
            }
            if let Ok(t) = dmeta.modified()
                && t > latest
            {
                latest = t;
            }
            let Ok(diter) = fs::read_dir(&defs) else {
                continue;
            };
            for df in diter.flatten() {
                let dpath = df.path();
                let Ok(dft) = df.file_type() else {
                    safe = false;
                    break;
                };
                // Only remove regular *.json definitions; skip in-flight temp files.
                if !dft.is_file() || dft.is_symlink() || dpath.extension().is_none_or(|e| e != "json")
                {
                    safe = false;
                    break;
                }
                if let Ok(m) = fs::symlink_metadata(&dpath)
                    && let Ok(t) = m.modified()
                    && t > latest
                {
                    latest = t;
                }
                def_files.push(dpath);
            }
        }
        if !safe {
            continue;
        }
        let Ok(age) = now.duration_since(latest) else {
            continue;
        };
        if age < max_age {
            continue;
        }
        for file in def_files {
            if fs::remove_file(&file).is_err() {
                safe = false;
            }
        }
        if !safe {
            continue;
        }
        if pending.is_dir() {
            let _ = fs::remove_dir(&pending);
        }
        if defs.is_dir() {
            let _ = fs::remove_dir(&defs);
        }
        if fs::remove_dir(&exp).is_ok() {
            removed += 1;
        }
    }
    removed
}

async fn shutdown() {
    #[cfg(unix)]
    {
        if let Ok(mut term) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! {_=tokio::signal::ctrl_c()=>{},_=term.recv()=>{}}
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
#[tokio::main]
async fn main() -> Result<()> {
    let settings = Settings::parse();
    if let Some(Commands::Sandbox(args)) = settings.command {
        return sandbox::run(args).await;
    }
    let spool = settings
        .spool
        .ok_or_else(|| anyhow::anyhow!("--spool or VISUALIS_SPOOL is required"))?;
    let token = settings
        .token
        .ok_or_else(|| anyhow::anyhow!("--token or VISUALIS_SOURCE_TOKEN is required"))?;
    ensure!(
        (32..=256).contains(&token.len())
            && token.bytes().all(|b| b.is_ascii_graphic()),
        "source token must have 32–256 printable non-space ASCII characters"
    );
    fs::create_dir_all(&spool)?;
    directory(&spool)?;
    let state = App {
        root: spool.canonicalize()?,
        token: Arc::from(token),
        resources: Default::default(),
        resource_period: Duration::from_secs(settings.host_monitor_seconds.max(5)),
        inventory_delivery: Default::default(),
        poll_log: Default::default(),
    };
    let resources = state.resources.clone();
    let resource_period = state.resource_period;
    let gc_root = state.root.clone();
    let gc_hours = settings.spool_gc_hours;
    let app = Router::new()
        .route("/health", get(health))
        .route("/api/v1/experiments", get(inventory))
        .route("/api/v1/polls", get(polls))
        .route(
            "/api/v1/experiments/{id}/definitions/{version}",
            get(definition),
        )
        .route("/api/v1/experiments/{id}/measurements", get(measurements))
        .route("/api/v1/experiments/{id}/ack", post(ack))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(settings.bind).await?;
    eprintln!("visualis-source listening on {}", listener.local_addr()?);
    let resctrl_dir = settings.resctrl_dir;
    if settings.host_monitor_seconds != 0 {
        std::thread::spawn(move || host_monitor::run(resources, resource_period, resctrl_dir));
    }
    if gc_hours != 0 {
        let max_age = Duration::from_secs(gc_hours.saturating_mul(3600));
        tokio::spawn(async move {
            loop {
                let root = gc_root.clone();
                if let Ok(removed) =
                    tokio::task::spawn_blocking(move || gc_spool(&root, max_age, std::time::SystemTime::now())).await
                    && removed > 0
                {
                    eprintln!("spool gc removed {removed} idle experiment director{}", if removed == 1 { "y" } else { "ies" });
                }
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
        });
    }
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_log_caps_at_100_entries() {
        let log = Mutex::new(PollLog::default());
        for i in 0..(MAX_POLL_LOG + 25) {
            record_poll(&log, i, 1, 0);
        }
        let guard = log.lock().unwrap();
        assert_eq!(guard.entries.len(), MAX_POLL_LOG);
        assert_eq!(guard.entries.front().unwrap()["experiments"], 25);
        assert_eq!(
            guard.entries.back().unwrap()["experiments"],
            MAX_POLL_LOG + 24
        );
        assert!(guard.entries.back().unwrap()["dt_s"].is_number());
    }

    #[test]
    fn spool_gc_removes_only_old_empty_experiments() {
        let root = std::env::temp_dir().join(format!(
            "visualis-gc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let make_exp = |name: &str, with_pending: bool, with_extra: bool| {
            let exp = root.join(name);
            fs::create_dir_all(exp.join("definitions")).unwrap();
            fs::create_dir_all(exp.join("pending")).unwrap();
            fs::write(exp.join("definitions/00000001.json"), "{}").unwrap();
            if with_pending {
                fs::write(exp.join("pending/m1.json"), "{}").unwrap();
            }
            if with_extra {
                fs::write(exp.join("notes.txt"), "keep").unwrap();
            }
            exp
        };
        let old_empty = make_exp("old-empty", false, false);
        let old_pending = make_exp("old-pending", true, false);
        let old_extra = make_exp("old-extra", false, true);
        let fresh_empty = make_exp("fresh-empty", false, false);

        // Advance clock by 25h relative to creation; touch fresh_empty to 24h30m in future.
        let base = std::time::SystemTime::now();
        let fake_now = base + Duration::from_secs(25 * 3600);
        fs::File::open(fresh_empty.join("definitions/00000001.json"))
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(base + Duration::from_secs(24 * 3600)))
            .unwrap();

        let removed = gc_spool(&root, Duration::from_secs(24 * 3600), fake_now);
        assert_eq!(removed, 1);
        assert!(!old_empty.exists());
        assert!(old_pending.exists());
        assert!(old_extra.exists());
        assert!(fresh_empty.exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
