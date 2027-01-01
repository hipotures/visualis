//! Central runtime entrypoint. Laravel Rust provides the web application shell.
mod collector;
mod web;
use anyhow::{Context, Result, ensure};
use clap::Parser;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
const DEFAULT_POLL_SECONDS: u64 = 10;
#[derive(Parser)]
struct Settings {
    #[arg(long, env = "VISUALIS_DATA_DIR", default_value = "./work/visualis")]
    data_dir: PathBuf,
    #[arg(long, env = "VISUALIS_REQUIRE_PERSISTENCE", default_value_t = false)]
    require_persistence: bool,
    #[arg(long, env = "VISUALIS_BIND", default_value = "127.0.0.1:8080")]
    bind: std::net::SocketAddr,
    #[arg(long, env = "HOMESTACK_HEARTBEAT_SECONDS", default_value_t = 60)]
    heartbeat_seconds: u64,
}
#[derive(Clone)]
pub struct App {
    db: SqlitePool,
    client: reqwest::Client,
    heartbeat: Arc<Mutex<Instant>>,
    heartbeat_count: Arc<AtomicU64>,
    heartbeat_seconds: u64,
    poll_seconds: Arc<AtomicU64>,
    poll_notify: Arc<tokio::sync::Notify>,
}
impl App {
    fn age(&self) -> u64 {
        self.heartbeat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed()
            .as_secs()
    }
    fn alive(&self) -> bool {
        self.age() <= self.heartbeat_seconds.saturating_mul(3)
    }
    fn beat(&self) {
        *self.heartbeat.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        self.heartbeat_count.fetch_add(1, Ordering::Relaxed);
    }
}
async fn open_db(dir: &std::path::Path) -> Result<SqlitePool> {
    std::fs::create_dir_all(dir)?;
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "data directory must be a real directory"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let options = SqliteConnectOptions::new()
        .filename(dir.join("visualis.sqlite3"))
        .create_if_missing(true)
        .row_buffer_size(2)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Full)
        .busy_timeout(Duration::from_secs(10));
    let db = SqlitePoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options)
        .await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS sources (id TEXT PRIMARY KEY, name TEXT NOT NULL, url TEXT NOT NULL UNIQUE, token TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1, last_success TEXT, last_error TEXT)").execute(&db).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS definitions (experiment_id TEXT NOT NULL, version INTEGER NOT NULL, payload TEXT NOT NULL, source_id TEXT NOT NULL, PRIMARY KEY(experiment_id,version))").execute(&db).await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS continuation_parent ON definitions(json_extract(payload,'$.continuation.from'))")
        .execute(&db).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS measurements (experiment_id TEXT NOT NULL, id TEXT NOT NULL, version INTEGER NOT NULL, observed_ms INTEGER NOT NULL, payload TEXT NOT NULL, source_id TEXT NOT NULL, PRIMARY KEY(experiment_id,id))").execute(&db).await?;
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    match sqlx::query_scalar::<_, i64>("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await?
    {
        0 => {
            sqlx::raw_sql(include_str!("history.sql"))
                .execute(&mut *tx)
                .await?;
        }
        1 => {}
        _ => anyhow::bail!("unsupported database schema"),
    }
    sqlx::query("CREATE INDEX IF NOT EXISTS measurement_inventory ON measurements(experiment_id, observed_ms, id) WHERE json_type(payload,'$.resources.inventory')='object'")
        .execute(&mut *tx).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS deleted_experiments (experiment_id TEXT PRIMARY KEY)")
        .execute(&mut *tx).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS archived_experiments (experiment_id TEXT PRIMARY KEY)")
        .execute(&mut *tx).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS record_tags (
            kind TEXT NOT NULL, record_id TEXT NOT NULL, tag TEXT NOT NULL,
            PRIMARY KEY(kind,record_id,tag)
        ) WITHOUT ROWID")
        .execute(&mut *tx).await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS definition_session ON definitions(json_extract(payload,'$.session.id'))")
        .execute(&mut *tx).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(db)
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
    let s = Settings::parse();
    ensure!(
        (1..=3600).contains(&s.heartbeat_seconds),
        "invalid intervals"
    );
    if s.require_persistence {
        let mount = std::path::Path::new("/home/app");
        let meta = std::fs::symlink_metadata(mount)?;
        ensure!(
            meta.is_dir() && !meta.file_type().is_symlink() && s.data_dir == mount.join("data"),
            "invalid persistent data path"
        );
        let mounts = std::fs::read_to_string("/proc/self/mountinfo")?;
        ensure!(
            mounts
                .lines()
                .any(|line| line.split_whitespace().nth(4) == Some("/home/app")),
            "persistent /home/app volume is not mounted"
        );
    }
    let db = open_db(&s.data_dir)
        .await
        .context("open persistent database")?;
    let saved_poll = sqlx::query_scalar::<_, String>(
        "SELECT value FROM settings WHERE key='poll_seconds'",
    )
    .fetch_optional(&db)
    .await?
    .and_then(|v| v.trim().parse::<u64>().ok())
    .filter(|n| (1..=3600).contains(n));
    let initial_poll = saved_poll.unwrap_or(DEFAULT_POLL_SECONDS);
    let app = App {
        db: db.clone(),
        client: reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()?,
        heartbeat: Arc::new(Mutex::new(Instant::now())),
        heartbeat_count: Arc::new(AtomicU64::new(0)),
        heartbeat_seconds: s.heartbeat_seconds,
        poll_seconds: Arc::new(AtomicU64::new(initial_poll)),
        poll_notify: Arc::new(tokio::sync::Notify::new()),
    };
    let router = web::router(app.clone()).await?;
    let listener = tokio::net::TcpListener::bind(s.bind).await?;
    let addr = listener.local_addr()?;
    let probe_addr = if addr.ip().is_unspecified() {
        std::net::SocketAddr::new(
            if addr.is_ipv4() {
                std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
            } else {
                std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
            },
            addr.port(),
        )
    } else {
        addr
    };
    let h = app.clone();
    let heartbeat = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(h.heartbeat_seconds));
        loop {
            tick.tick().await;
            if let Ok(r) = h
                .client
                .get(format!("http://{probe_addr}/health/probe"))
                .send()
                .await
                && r.status().is_success()
            {
                h.beat();
            }
        }
    });
    let poller = tokio::spawn(collector::run(app.clone()));
    eprintln!("visualis-server listening on {addr}");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown())
        .await?;
    heartbeat.abort();
    poller.abort();
    let _ = heartbeat.await;
    let _ = poller.await;
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&db)
        .await?;
    db.close().await;
    Ok(())
}
