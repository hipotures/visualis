//! Standalone host-only telemetry sandbox emitter (`visualis sandbox`).
//! Writes a valid host-only definition and live hardware-enriched measurement
//! files through the normal Visualis spool pipeline without any compute job.
use crate::{host_hw::HwMonitor, host_monitor};
use anyhow::{Context, Result, ensure};
use chrono::{SecondsFormat, Utc};
use clap::Args;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use visualis_protocol::{valid_id, validate_definition, validate_measurement};

const DEFAULT_ID: &str = "sandbox-host";
const DEFAULT_SESSION_ID: &str = "sandbox";
const DEFAULT_TITLE: &str = "Host Telemetry Sandbox";
const DEFAULT_GROUP_ID: &str = "host-telemetry";
const DEFAULT_GROUP_TITLE: &str = "Host telemetry";
const MIN_INTERVAL_MS: u64 = 100;

#[derive(Debug, Clone, Args)]
pub struct SandboxArgs {
    /// Experiment ID in the spool (reused by default to avoid clutter).
    #[arg(long, default_value = DEFAULT_ID)]
    pub id: String,
    /// Session ID grouping sandbox runs in the Sessions tab (one-click archive).
    #[arg(long, default_value = DEFAULT_SESSION_ID)]
    pub session: String,
    /// Session display title (defaults to "Host Telemetry Sandbox" or includes --session).
    #[arg(long)]
    pub session_title: Option<String>,
    /// Experiment display title (defaults to "Host Telemetry Sandbox" or includes --id).
    #[arg(long)]
    pub title: Option<String>,
    /// Optional duration in seconds; omit to stream continuously until Ctrl-C/SIGTERM.
    #[arg(long)]
    pub secs: Option<u64>,
    /// Sampling interval in milliseconds (minimum 100 ms).
    #[arg(long, default_value_t = 1000)]
    pub interval_ms: u64,
    /// Append to an existing sandbox session instead of resetting it on startup.
    #[arg(long)]
    pub append: bool,
    /// Override spool path (defaults to VISUALIS_SPOOL or ~/.config/visualis/source.env).
    #[arg(long)]
    pub spool: Option<PathBuf>,
    /// Override Linux resctrl root or mon_data directory (defaults to VISUALIS_RESCTRL_DIR, source.env, /sys/fs/resctrl or /mnt/resctrl).
    #[arg(long, env = "VISUALIS_RESCTRL_DIR")]
    pub resctrl_dir: Option<PathBuf>,
}

impl SandboxArgs {
    pub fn resolved_title(&self) -> String {
        if let Some(title) = self.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return title.to_owned();
        }
        if self.id == DEFAULT_ID {
            DEFAULT_TITLE.to_owned()
        } else {
            format!("{DEFAULT_TITLE} ({})", self.id)
        }
    }

    pub fn resolved_session_title(&self) -> String {
        if let Some(title) = self
            .session_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return title.to_owned();
        }
        if self.session == DEFAULT_SESSION_ID {
            DEFAULT_TITLE.to_owned()
        } else {
            format!("{DEFAULT_TITLE} ({})", self.session)
        }
    }
}

/// Build the minimal valid host-only definition for a sandbox run grouped under a session.
/// Contains only real session counters (samples, elapsed_s); all hardware charts
/// are supplied by the renderer's shared **Host resources** section.
pub fn build_definition(
    experiment_id: &str,
    session_id: &str,
    session_title: &str,
    title: &str,
) -> Value {
    json!({
        "protocol_version": 1,
        "experiment_id": experiment_id,
        "version": 1,
        "title": title,
        "description": "Standalone host hardware telemetry stream.",
        "session": {
            "id": session_id,
            "title": session_title,
            "group_id": DEFAULT_GROUP_ID,
            "group_title": DEFAULT_GROUP_TITLE
        },
        "datasets": [{
            "id": "sandbox",
            "mode": "snapshot",
            "dimensions": [
                { "id": "time", "label": "Time", "type": "time", "domain": "temporal" },
                { "id": "samples", "label": "Samples", "type": "integer", "domain": "discrete", "min": 1 },
                { "id": "elapsed_s", "label": "Elapsed", "unit": "s", "type": "number", "domain": "continuous", "min": 0, "precision": 1 }
            ]
        }],
        "widgets": [
            { "id": "samples", "title": "Samples", "kind": "kpi", "datasets": ["sandbox"], "field": "samples", "reduce": "last" },
            { "id": "elapsed", "title": "Elapsed", "kind": "kpi", "datasets": ["sandbox"], "field": "elapsed_s", "reduce": "last" }
        ],
        "layout": [{
            "title": "Sandbox session",
            "panels": [{
                "title": "Session",
                "columns": 2,
                "widgets": ["samples", "elapsed"]
            }]
        }]
    })
}

/// Build a single sandbox measurement with attached host hardware resources.
pub fn build_measurement(
    experiment_id: &str,
    measurement_id: &str,
    observed_at: &str,
    status: &str,
    samples: u64,
    elapsed_s: f64,
    resources: Value,
) -> Value {
    json!({
        "protocol_version": 1,
        "experiment_id": experiment_id,
        "measurement_id": measurement_id,
        "definition_version": 1,
        "observed_at": observed_at,
        "status": status,
        "datasets": {
            "sandbox": [{
                "time": observed_at,
                "samples": samples,
                "elapsed_s": (elapsed_s * 10.0).round() / 10.0
            }]
        },
        "resources": resources
    })
}

fn read_config_value(config_path: &Path, key: &str) -> Option<PathBuf> {
    let prefix = format!("{key}=");
    let text = fs::read_to_string(config_path).ok()?;
    let mut found = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix(&prefix) {
            if found.is_some() || value.is_empty() {
                return None;
            }
            found = Some(PathBuf::from(value));
        }
    }
    found
}

fn resolve_resctrl_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return Some(path.to_path_buf());
    }
    if let Some(env_val) = std::env::var_os("VISUALIS_RESCTRL_DIR").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(env_val));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let config = PathBuf::from(home).join(".config/visualis/source.env");
        return read_config_value(&config, "VISUALIS_RESCTRL_DIR");
    }
    None
}

fn resolve_spool(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return Ok(path.to_path_buf());
    }
    if let Some(env_val) = std::env::var_os("VISUALIS_SPOOL").filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(env_val));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let config = PathBuf::from(home).join(".config/visualis/source.env");
        if let Some(path) = read_config_value(&config, "VISUALIS_SPOOL") {
            return Ok(path);
        }
    }
    anyhow::bail!(
        "could not determine spool path; pass --spool, set VISUALIS_SPOOL, or configure ~/.config/visualis/source.env"
    )
}

/// Atomically publish a JSON document using a non-.json temporary file + fsync + rename.
fn write_atomic_json(target: &Path, value: &Value) -> Result<()> {
    let dir = target.parent().context("missing parent directory")?;
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid target filename")?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = dir.join(format!(".{name}.{}.{nanos}.tmp", std::process::id()));
    let bytes = serde_json::to_vec(value)?;
    let write_res = (|| -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, target)?;
        #[cfg(unix)]
        fs::File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

fn clear_dir_files(dir: &Path) -> Result<()> {
    if !dir.try_exists()? {
        return Ok(());
    }
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "expected regular directory: {}",
        dir.display()
    );
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        if ft.is_file() || ft.is_symlink() {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// Prepare `<spool>/<id>/{definitions,pending}`.
/// When `append` is false, clears existing definition and pending files so the session starts fresh.
/// Returns the validated definition in use.
pub fn prepare_session(
    spool: &Path,
    id: &str,
    session_id: &str,
    session_title: &str,
    title: &str,
    append: bool,
) -> Result<Value> {
    ensure!(valid_id(id), "invalid sandbox experiment ID: {id}");
    ensure!(valid_id(session_id), "invalid sandbox session ID: {session_id}");
    fs::create_dir_all(spool)?;
    let run_dir = spool.join(id);
    if run_dir.try_exists()? {
        let meta = fs::symlink_metadata(&run_dir)?;
        ensure!(
            meta.is_dir() && !meta.file_type().is_symlink(),
            "sandbox path is not a regular directory: {}",
            run_dir.display()
        );
    }
    let defs_dir = run_dir.join("definitions");
    let pending_dir = run_dir.join("pending");

    if !append {
        clear_dir_files(&defs_dir)?;
        clear_dir_files(&pending_dir)?;
    }

    fs::create_dir_all(&defs_dir)?;
    fs::create_dir_all(&pending_dir)?;

    let def_path = defs_dir.join("00000001.json");
    if append && def_path.is_file() {
        let existing: Value = visualis_protocol::parse_json(&fs::read(&def_path)?)?;
        validate_definition(&existing)?;
        ensure!(
            existing["experiment_id"] == id && existing["version"] == 1,
            "existing sandbox definition does not match id={id} version=1"
        );
        return Ok(existing);
    }

    let definition = build_definition(id, session_id, session_title, title);
    validate_definition(&definition)?;
    write_atomic_json(&def_path, &definition)?;
    Ok(definition)
}

fn format_summary_line(id: &str, observed_at: &str, resources: &Value) -> String {
    let mut parts = vec![id.to_owned(), observed_at.to_owned()];
    if let Some(cpu) = resources["cpu_pct"].as_f64() {
        parts.push(format!("cpu={cpu:.1}%"));
    }
    if let Some(util_map) = resources["ccd_util_pct"].as_object() {
        let freq_map = resources["ccd_freq_mhz"].as_object();
        for (ccd, pct) in util_map {
            let pct_s = pct.as_f64().map(|v| format!("{v:.1}%")).unwrap_or_default();
            if let Some(mhz) = freq_map.and_then(|m| m.get(ccd)).and_then(Value::as_f64) {
                parts.push(format!("{ccd}={pct_s}/{mhz:.0}MHz"));
            } else if !pct_s.is_empty() {
                parts.push(format!("{ccd}={pct_s}"));
            }
        }
    } else if let Some(freq_map) = resources["ccd_freq_mhz"].as_object() {
        for (ccd, mhz) in freq_map {
            if let Some(v) = mhz.as_f64() {
                parts.push(format!("{ccd}={v:.0}MHz"));
            }
        }
    }
    if let Some(temps) = resources["cpu_temp_c"].as_object() {
        for (key, val) in temps {
            if let Some(c) = val.as_f64() {
                let label = if key == "tctl" {
                    "Tctl".to_owned()
                } else if let Some(n) = key.strip_prefix("tccd") {
                    format!("Tccd{n}")
                } else {
                    key.clone()
                };
                parts.push(format!("{label}={c:.1}C"));
            }
        }
    }
    if let Some(pkg) = resources["pkg_watt"].as_f64() {
        parts.push(format!("pkg={pkg:.1}W"));
    }
    if let Some(cor) = resources["cor_watt"].as_f64() {
        parts.push(format!("cor={cor:.1}W"));
    }
    if let Some(l3_map) = resources["ccd_l3_used_mib"].as_object() {
        let vals: Vec<String> = l3_map
            .iter()
            .filter_map(|(k, v)| v.as_f64().map(|m| format!("{k}:{m:.1}")))
            .collect();
        if !vals.is_empty() {
            parts.push(format!("L3={}MiB", vals.join("/")));
        }
    }
    if let Some(bw_map) = resources["ccd_mbm_mb_s"].as_object() {
        let vals: Vec<String> = bw_map
            .iter()
            .filter_map(|(k, v)| v.as_f64().map(|m| format!("{k}:{m:.0}")))
            .collect();
        if !vals.is_empty() {
            parts.push(format!("bw={}MB/s", vals.join("/")));
        }
    }
    if let Some(gpus) = resources["gpus"].as_object() {
        for (i, (_key, g)) in gpus.iter().enumerate() {
            let mut gparts = Vec::new();
            if let Some(u) = g["util_pct"].as_f64() {
                gparts.push(format!("{u:.0}%"));
            }
            if let Some(t) = g["temp_c"].as_f64() {
                gparts.push(format!("{t:.0}C"));
            }
            if let Some(w) = g["power_w"].as_f64() {
                gparts.push(format!("{w:.0}W"));
            }
            if !gparts.is_empty() {
                parts.push(format!("gpu{i}={}", gparts.join("/")));
            }
        }
    }
    parts.join("  ")
}

struct Sampler {
    prev_cpu: Option<(u64, u64, usize)>,
    cpu_info: (Option<String>, Option<usize>),
    hw: HwMonitor,
    gpu: host_monitor::GpuSampler,
}

impl Sampler {
    fn new(resctrl_dir: Option<PathBuf>) -> Self {
        Self {
            prev_cpu: None,
            cpu_info: (None, None),
            hw: HwMonitor::with_resctrl_dir(resctrl_dir),
            gpu: host_monitor::GpuSampler::new(),
        }
    }

    fn prime(&mut self) {
        let now = Instant::now();
        let stat_text = fs::read_to_string("/proc/stat").ok();
        let current = stat_text.as_deref().and_then(host_monitor::cpu_ticks);
        if let Ok(text) = fs::read_to_string("/proc/cpuinfo") {
            self.cpu_info = host_monitor::cpu_inventory(&text);
        }
        self.prev_cpu = current;
        let _ = self.hw.sample(stat_text.as_deref(), now);
    }

    fn sample(&mut self, sampled_at: &str) -> Value {
        let now = Instant::now();
        let stat_text = fs::read_to_string("/proc/stat").ok();
        let current = stat_text.as_deref().and_then(host_monitor::cpu_ticks);
        let cpu_pct = host_monitor::cpu_pct(self.prev_cpu, current);
        if self.prev_cpu.is_none() || self.prev_cpu.map(|c| c.2) != current.map(|c| c.2) {
            if let Ok(text) = fs::read_to_string("/proc/cpuinfo") {
                self.cpu_info = host_monitor::cpu_inventory(&text);
            }
        }
        self.prev_cpu = current;

        let hw_sample = self.hw.sample(stat_text.as_deref(), now);
        let mem = fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|s| host_monitor::memory(&s));
        let load = fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|s| host_monitor::load_average(&s));
        let (gpus_raw, gpu_inventory) = self.gpu.sample();
        let gpus: serde_json::Map<String, Value> = gpus_raw
            .into_iter()
            .map(|(uuid, values)| (host_monitor::gpu_key(&uuid), values))
            .collect();

        let mut inventory = json!({
            "cpu_model": self.cpu_info.0.as_deref().and_then(host_monitor::label),
            "physical_cores": self.cpu_info.1,
            "logical_cpus": current.map(|c| c.2),
            "ram_total_gib": mem.map(|(total, _)| total as f64 / 1048576.0),
            "gpus": gpu_inventory,
        });
        if let Some(l3_domains) = self.hw.l3_inventory() {
            inventory["l3_domains"] = json!(l3_domains);
        }

        let mut reading = json!({
            "sampled_at": sampled_at,
            "cpu_pct": cpu_pct,
            "load_1m": load,
            "ram_used_gib": mem.map(|(_, used)| used as f64 / 1048576.0),
            "ram_pct": mem.map(|(total, used)| 100.0 * used as f64 / total as f64),
            "gpus": gpus,
            "inventory": inventory,
        });
        if let (Some(obj), Ok(Value::Object(hw_fields))) =
            (reading.as_object_mut(), serde_json::to_value(&hw_sample))
        {
            obj.extend(hw_fields);
        }
        reading
    }
}

async fn wait_shutdown_signal() {
    #[cfg(unix)]
    {
        if let Ok(mut term) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

pub async fn run(args: SandboxArgs) -> Result<()> {
    ensure!(
        cfg!(target_os = "linux"),
        "visualis sandbox host telemetry requires Linux"
    );
    ensure!(
        valid_id(&args.id),
        "invalid sandbox ID '{}': use 1-80 ASCII letters, digits, hyphens, or underscores",
        args.id
    );
    ensure!(
        valid_id(&args.session),
        "invalid sandbox session ID '{}': use 1-80 ASCII letters, digits, hyphens, or underscores",
        args.session
    );
    ensure!(
        args.interval_ms >= MIN_INTERVAL_MS,
        "--interval-ms must be at least {MIN_INTERVAL_MS}"
    );
    let spool = resolve_spool(args.spool.as_deref())?;
    let title = args.resolved_title();
    let session_title = args.resolved_session_title();
    let definition = prepare_session(&spool, &args.id, &args.session, &session_title, &title, args.append)?;
    let pending_dir = spool.join(&args.id).join("pending");
    let interval = Duration::from_millis(args.interval_ms);
    let deadline = args.secs.map(|s| Instant::now() + Duration::from_secs(s));
    let start = Instant::now();

    println!(
        "Streaming host telemetry to {}/{}/ (session={}, {}, interval={}ms{})",
        spool.display(),
        args.id,
        args.session,
        title,
        args.interval_ms,
        if args.append { ", append" } else { ", fresh" }
    );

    let resctrl_dir = resolve_resctrl_dir(args.resctrl_dir.as_deref());
    let mut sampler = Sampler::new(resctrl_dir);
    sampler.prime();

    let mut seq = 0u64;
    let shutdown = wait_shutdown_signal();
    tokio::pin!(shutdown);

    loop {
        let sleep_dur = match deadline {
            Some(dl) => interval.min(dl.saturating_duration_since(Instant::now())),
            None => interval,
        };
        let interrupted = tokio::select! {
            _ = tokio::time::sleep(sleep_dur) => false,
            _ = &mut shutdown => true,
        };

        let at_deadline = deadline.is_some_and(|dl| Instant::now() >= dl);
        let finishing = interrupted || at_deadline;
        let status = if finishing { "completed" } else { "running" };

        seq += 1;
        let now = Utc::now();
        let observed_at = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let measurement_id = format!("sb-{:013}-{seq:06}", now.timestamp_millis().max(0));
        let elapsed_s = start.elapsed().as_secs_f64();
        let resources = sampler.sample(&observed_at);

        let measurement = build_measurement(
            &args.id,
            &measurement_id,
            &observed_at,
            status,
            seq,
            elapsed_s,
            resources.clone(),
        );
        validate_measurement(&measurement, &definition)?;
        write_atomic_json(&pending_dir.join(format!("{measurement_id}.json")), &measurement)?;
        println!("{}", format_summary_line(&args.id, &observed_at, &resources));

        if finishing {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "visualis-sandbox-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn definition_and_measurement_validate() {
        let def = build_definition(
            "sandbox-host",
            "sandbox",
            "Host Telemetry Sandbox",
            "Host Telemetry Sandbox",
        );
        validate_definition(&def).unwrap();
        assert_eq!(def["session"]["id"], "sandbox");
        assert_eq!(def["session"]["group_id"], "host-telemetry");
        let resources = json!({
            "sampled_at": "2026-12-26T18:00:00.000Z",
            "cpu_pct": 12.5,
            "load_1m": 1.2,
            "ram_used_gib": 8.0,
            "ram_pct": 12.5,
            "gpus": {
                "GPU-9d42ff8eddc05a2d": {
                    "util_pct": 12.0,
                    "vram_used_mib": 512.0,
                    "temp_c": 42.0,
                    "power_w": 45.0
                }
            },
            "ccd_util_pct": { "ccd0": 20.0, "ccd1": 5.0 },
            "ccd_freq_mhz": { "ccd0": 4800.0, "ccd1": 3200.0 },
            "cpu_temp_c": { "tctl": 55.0, "tccd1": 45.0, "tccd2": 40.0 },
            "pkg_watt": 65.0,
            "cor_watt": 32.0,
            "inventory": {
                "cpu_model": "Test CPU",
                "physical_cores": 16,
                "logical_cpus": 32,
                "ram_total_gib": 64.0,
                "gpus": {
                    "GPU-9d42ff8eddc05a2d": {
                        "model": "Test GPU",
                        "vram_total_mib": 24564
                    }
                },
                "l3_domains": [
                    { "id": "ccd0", "label": "CCD0 (96 MiB)", "l3_size_kib": 98304, "physical_cores": 8, "logical_cpus": 16 },
                    { "id": "ccd1", "label": "CCD1 (32 MiB)", "l3_size_kib": 32768, "physical_cores": 8, "logical_cpus": 16 }
                ]
            }
        });
        let m = build_measurement(
            "sandbox-host",
            "sb-0000000000001-000001",
            "2026-12-26T18:00:00.000Z",
            "completed",
            1,
            1.0,
            resources,
        );
        validate_measurement(&m, &def).unwrap();
    }

    #[test]
    fn prepare_session_resets_by_default_and_preserves_on_append() {
        let spool = temp_dir("reset");
        let def1 = prepare_session(
            &spool,
            "sandbox-host",
            "sandbox",
            "Host Telemetry Sandbox",
            "Host Telemetry Sandbox",
            false,
        )
        .unwrap();
        let pending = spool.join("sandbox-host/pending");
        fs::write(pending.join("old-sample.json"), "{}").unwrap();

        // --append preserves existing files and definition.
        let def_append = prepare_session(
            &spool,
            "sandbox-host",
            "sandbox",
            "Ignored Session",
            "Ignored Title",
            true,
        )
        .unwrap();
        assert_eq!(def_append, def1);
        assert!(pending.join("old-sample.json").is_file());

        // Default (append=false) clears prior pending files and rewrites definition cleanly.
        let def_reset = prepare_session(
            &spool,
            "sandbox-host",
            "sandbox",
            "Host Telemetry Sandbox",
            "Fresh Sandbox",
            false,
        )
        .unwrap();
        assert_eq!(def_reset["title"], "Fresh Sandbox");
        assert_eq!(def_reset["session"]["id"], "sandbox");
        assert!(!pending.join("old-sample.json").exists());
        assert!(spool.join("sandbox-host/definitions/00000001.json").is_file());

        // Reject invalid IDs cleanly.
        assert!(prepare_session(&spool, "../escape", "sandbox", "Bad", "Bad", false).is_err());
        assert!(prepare_session(&spool, "sandbox-host", "../bad", "Bad", "Bad", false).is_err());

        fs::remove_dir_all(&spool).unwrap();
    }

    #[test]
    fn resolved_title_defaults() {
        let default_args = SandboxArgs {
            id: "sandbox-host".into(),
            session: "sandbox".into(),
            session_title: None,
            title: None,
            secs: None,
            interval_ms: 1000,
            append: false,
            spool: None,
            resctrl_dir: None,
        };
        assert_eq!(default_args.resolved_title(), "Host Telemetry Sandbox");
        assert_eq!(
            default_args.resolved_session_title(),
            "Host Telemetry Sandbox"
        );

        let named_args = SandboxArgs {
            id: "my-test".into(),
            session: "thermal".into(),
            ..default_args.clone()
        };
        assert_eq!(named_args.resolved_title(), "Host Telemetry Sandbox (my-test)");
        assert_eq!(
            named_args.resolved_session_title(),
            "Host Telemetry Sandbox (thermal)"
        );

        let custom_args = SandboxArgs {
            title: Some("Thermal Check".into()),
            session_title: Some("Thermal Suite".into()),
            ..named_args
        };
        assert_eq!(custom_args.resolved_title(), "Thermal Check");
        assert_eq!(custom_args.resolved_session_title(), "Thermal Suite");
    }
}
