//! Host-wide Linux readings attached to experiment measurements by visualis-source.
use crate::host_hw::HwMonitor;
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use visualis_protocol::GPU_METRICS;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, RwLock},
    thread,
    time::{Duration, Instant},
};

const QUERY: &str = "--query-gpu=index,uuid,utilization.gpu,memory.used,temperature.gpu,power.draw,power.limit,clocks.gr,clocks.mem,fan.speed,pcie.link.gen.current,pcie.link.width.current";
const INVENTORY_QUERY: &str = "--query-gpu=uuid,name,memory.total";
const CSV: &str = "--format=csv,noheader,nounits";

type Samples = VecDeque<(i64, Value)>;
pub type History = Arc<RwLock<Samples>>;

struct Reading {
    index: u32,
    uuid: String,
    values: [Option<f64>; GPU_METRICS.len()],
}

pub(crate) fn gpu_key(uuid: &str) -> String {
    // Normalize NVIDIA UUIDs to a compact, stable key across source restarts.
    let mut suffix: String = uuid
        .chars()
        .rev()
        .filter(|&ch| ch != '-')
        .take(16)
        .collect();
    if suffix.len() == 16 && suffix.bytes().all(|ch| ch.is_ascii_hexdigit()) {
        suffix = suffix
            .chars()
            .rev()
            .collect::<String>()
            .to_ascii_lowercase();
        return format!("GPU-{suffix}");
    }
    uuid.to_owned()
}

pub(crate) fn label(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty() && value != "[N/A]" && value.len() <= 256).then_some(value)
}

fn number(s: &str) -> Option<f64> {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0.0)
}

fn parse_gpu(text: &str) -> Result<Vec<Reading>> {
    let mut devices = Vec::new();
    let mut indices = BTreeSet::new();
    let mut keys = BTreeSet::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let columns: Vec<_> = line.split(',').map(str::trim).collect();
        ensure!(columns.len() == 12, "unexpected NVIDIA CSV columns");
        let index = columns[0].parse::<u32>()?;
        let uuid = columns[1];
        ensure!(
            uuid.starts_with("GPU-") && visualis_protocol::valid_id(uuid),
            "invalid GPU UUID"
        );
        ensure!(
            indices.insert(index) && keys.insert(gpu_key(uuid)),
            "duplicate GPU identity"
        );
        let mut values = [None; GPU_METRICS.len()];
        for (i, value) in columns[2..].iter().enumerate() {
            values[i] = number(value).filter(|n| !GPU_METRICS[i].ends_with("_pct") || *n <= 100.0);
        }
        devices.push(Reading {
            index,
            uuid: uuid.to_owned(),
            values,
        });
    }
    ensure!(devices.len() <= 64, "too many GPUs");
    Ok(devices)
}

fn parse_gpu_inventory(text: &str) -> Result<BTreeMap<&str, (&str, Option<u64>)>> {
    let mut inventory = BTreeMap::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let (uuid, fields) = line.split_once(',').context("missing GPU identity")?;
        let (name, capacity) = fields.rsplit_once(',').context("missing GPU capacity")?;
        let uuid = uuid.trim();
        ensure!(
            uuid.starts_with("GPU-") && visualis_protocol::valid_id(uuid),
            "invalid GPU UUID"
        );
        ensure!(
            inventory
                .insert(uuid, (name.trim(), capacity.trim().parse().ok()))
                .is_none(),
            "duplicate GPU identity"
        );
    }
    Ok(inventory)
}
// Linux coreutils timeout bounds even a driver query that stops responding.
// Do not forward the source transport credential to diagnostic subprocesses.
fn nvidia(args: &[&str]) -> Result<String> {
    let out = Command::new("timeout")
        .args(["--kill-after=1s", "5s", "nvidia-smi"])
        .args(args)
        .env("LC_ALL", "C")
        .env_remove("VISUALIS_SOURCE_TOKEN")
        .output()?;
    ensure!(out.status.success(), "NVIDIA query failed ({})", out.status);
    Ok(String::from_utf8(out.stdout)?)
}
fn parse_pcie(text: &str) -> BTreeMap<u32, (Option<f64>, Option<f64>)> {
    // dmon -s t: gpu, rxpci, txpci; NVIDIA documents MB/s, not MiB/s.
    text.lines()
        .filter_map(|line| {
            let parts: Vec<_> = line.split_whitespace().collect();
            if parts.len() != 3 {
                return None;
            }
            Some((parts[0].parse().ok()?, (number(parts[1]), number(parts[2]))))
        })
        .collect()
}
fn gpu_readings() -> Result<Vec<Reading>> {
    // Avoid spawning tools on CPU-only machines. Retry on later samples if a
    // driver is installed or recovers; a missing driver is not zero utilization.
    if !Path::new("/proc/driver/nvidia/gpus").is_dir() && !Path::new("/dev/nvidiactl").exists() {
        return Ok(vec![]);
    }
    let raw = nvidia(&[QUERY, CSV])?;
    let mut cards = parse_gpu(&raw)?;
    if !cards.is_empty() {
        if let Ok(pcie) = nvidia(&["dmon", "-s", "t", "-c", "1"]) {
            let pcie = parse_pcie(&pcie);
            // Verify index-to-UUID association again before accepting index-only dmon.
            if let Ok(map) = nvidia(&["--query-gpu=index,uuid", CSV]) {
                let current: BTreeMap<u32, String> = map
                    .lines()
                    .filter_map(|line| {
                        let (i, id) = line.split_once(',')?;
                        Some((i.trim().parse().ok()?, id.trim().to_owned()))
                    })
                    .collect();
                for card in &mut cards {
                    if current.get(&card.index) == Some(&card.uuid) {
                        if let Some(&(rx, tx)) = pcie.get(&card.index) {
                            card.values[10] = rx;
                            card.values[11] = tx;
                        }
                    }
                }
            }
        }
    }
    Ok(cards)
}

pub(crate) fn cpu_inventory(text: &str) -> (Option<String>, Option<usize>) {
    let mut model = None;
    let mut cores = BTreeSet::new();
    let mut complete = true;
    for block in text.split("\n\n").filter(|block| !block.trim().is_empty()) {
        let fields: BTreeMap<_, _> = block
            .lines()
            .filter_map(|line| {
                let (key, value) = line.split_once(':')?;
                Some((key.trim(), value.trim()))
            })
            .collect();
        if model.is_none() {
            model = fields.get("model name").map(|name| (*name).to_owned());
        }
        if fields.contains_key("processor") {
            match (fields.get("physical id"), fields.get("core id")) {
                (Some(package), Some(core)) => {
                    cores.insert((*package, *core));
                }
                _ => complete = false,
            }
        }
    }
    (
        model,
        (complete && !cores.is_empty()).then_some(cores.len()),
    )
}
pub(crate) fn cpu_ticks(text: &str) -> Option<(u64, u64, usize)> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()
        .ok()?;
    if v.len() < 5 {
        return None;
    }
    // guest and guest_nice are already included in user/nice; exclude them.
    let total = v.iter().try_fold(0u64, |sum, n| sum.checked_add(*n))?;
    let idle = v[3].checked_add(v[4])?;
    let logical = text
        .lines()
        .filter(|l| {
            l.split_whitespace()
                .next()
                .and_then(|s| s.strip_prefix("cpu"))
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        })
        .count();
    Some((total, idle, logical))
}
pub(crate) fn cpu_pct(
    previous: Option<(u64, u64, usize)>,
    current: Option<(u64, u64, usize)>,
) -> Option<f64> {
    let (pt, pi, pn) = previous?;
    let (ct, ci, cn) = current?;
    if pn != cn {
        return None;
    }
    let total = ct.checked_sub(pt)?;
    let idle = ci.checked_sub(pi)?;
    if total == 0 || idle > total {
        return None;
    }
    Some(100.0 * (total - idle) as f64 / total as f64)
}
pub(crate) fn memory(text: &str) -> Option<(u64, u64)> {
    let field = |key: &str| {
        text.lines().find_map(|line| {
            let (k, rest) = line.split_once(':')?;
            if k != key {
                return None;
            }
            rest.split_whitespace().next()?.parse::<u64>().ok()
        })
    };
    let total = field("MemTotal")?;
    let available = field("MemAvailable")?;
    if total == 0 || available > total {
        return None;
    }
    Some((total, total - available))
}
pub(crate) fn load_average(text: &str) -> Option<f64> {
    number(text.split_whitespace().next()?)
}

pub(crate) struct GpuSampler {
    inventory: Map<String, Value>,
    inventory_at: Option<(Instant, BTreeSet<String>)>,
}

impl GpuSampler {
    pub(crate) fn new() -> Self {
        Self {
            inventory: Map::new(),
            inventory_at: None,
        }
    }

    pub(crate) fn sample(&mut self) -> (Map<String, Value>, &Map<String, Value>) {
        let gpus = match gpu_readings() {
            Ok(devices) => {
                let active = devices.iter().map(|card| card.uuid.clone()).collect();
                if self.inventory_at.as_ref().is_none_or(|(time, ids)| {
                    ids != &active
                        || (!devices.is_empty() && time.elapsed() >= Duration::from_secs(600))
                }) {
                    if devices.is_empty() {
                        self.inventory_at = Some((Instant::now(), active));
                    } else {
                        match nvidia(&[INVENTORY_QUERY, CSV]).and_then(|raw| {
                            let inventory = parse_gpu_inventory(&raw)?;
                            ensure!(
                                devices
                                    .iter()
                                    .all(|card| inventory.contains_key(card.uuid.as_str())),
                                "NVIDIA inventory changed during sampling"
                            );
                            for card in &devices {
                                let (name, capacity) = inventory[card.uuid.as_str()];
                                let key = gpu_key(&card.uuid);
                                if self.inventory.len() < 64 || self.inventory.contains_key(&key) {
                                    self.inventory.insert(
                                        key,
                                        json!({
                                            "model": label(name), "vram_total_mib": capacity,
                                        }),
                                    );
                                }
                            }
                            Ok(())
                        }) {
                            Ok(()) => self.inventory_at = Some((Instant::now(), active)),
                            Err(error) => eprintln!("GPU inventory: {error:#}"),
                        }
                    }
                }
                devices
                    .into_iter()
                    .map(|card| {
                        let metrics: Map<String, Value> = GPU_METRICS
                            .into_iter()
                            .zip(card.values)
                            .map(|(field, value)| (field.to_owned(), json!(value)))
                            .collect();
                        (card.uuid, Value::Object(metrics))
                    })
                    .collect::<Map<String, Value>>()
            }
            Err(error) => {
                eprintln!("GPU telemetry: {error:#}");
                self.inventory_at = None;
                Map::new()
            }
        };
        (gpus, &self.inventory)
    }
}

pub fn run(history: History, period: Duration, resctrl_dir: Option<PathBuf>) {
    if !cfg!(target_os = "linux") {
        eprintln!("experiment resource monitoring requires Linux");
        return;
    }
    let mut previous = None;
    let mut cpu = (None, None);
    let mut hw = HwMonitor::with_resctrl_dir(resctrl_dir);
    let mut gpu = GpuSampler::new();
    loop {
        let start = Instant::now();
        let now = Utc::now();
        let stat_text = fs::read_to_string("/proc/stat").ok();
        let current = stat_text.as_deref().and_then(cpu_ticks);
        let cpu_pct = cpu_pct(previous, current);
        if previous.is_none() || previous.map(|c| c.2) != current.map(|c| c.2) {
            if let Ok(text) = fs::read_to_string("/proc/cpuinfo") {
                cpu = cpu_inventory(&text);
            }
        }
        previous = current;
        let hw_sample = hw.sample(stat_text.as_deref(), start);
        let mem = fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|s| memory(&s));
        let load = fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|s| load_average(&s));
        let (gpus, gpu_inventory) = gpu.sample();
        let mut inventory = json!({
            "cpu_model": cpu.0.as_deref().and_then(label),
            "physical_cores": cpu.1,
            "logical_cpus": current.map(|c| c.2),
            "ram_total_gib": mem.map(|(total, _)| total as f64 / 1048576.0),
            "gpus": gpu_inventory,
        });
        if let Some(l3_domains) = hw.l3_inventory() {
            inventory["l3_domains"] = json!(l3_domains);
        }
        let mut reading = json!({
            "sampled_at": now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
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
        {
            let mut samples = history.write().expect("resource history lock");
            samples.push_back((now.timestamp_millis(), reading));
            if samples.len() > 120 {
                samples.pop_front();
            }
        }
        thread::sleep(
            period
                .saturating_sub(start.elapsed())
                .max(Duration::from_secs(1)),
        );
    }
}

pub const HOST_HW_FIELDS: [&str; 5] = [
    "ccd_util_pct",
    "ccd_freq_mhz",
    "cpu_temp_c",
    "pkg_watt",
    "cor_watt",
];

pub const RESCTRL_FIELDS: [&str; 2] = ["ccd_l3_used_mib", "ccd_mbm_mb_s"];

#[cfg(test)]
pub fn attach(samples: &Samples, period: Duration, extended: bool, measurement: &mut Value) {
    attach_with_hw(samples, period, extended, if extended { 2 } else { 0 }, measurement);
}

pub fn attach_with_hw(
    samples: &Samples,
    period: Duration,
    extended: bool,
    hw_version: u8,
    measurement: &mut Value,
) {
    if measurement.get("resources").is_some() {
        return;
    }
    let Ok(observed) = visualis_protocol::time_ms(&measurement["observed_at"]) else {
        return;
    };
    let Some((_, reading)) = samples.iter().rev().find(|(at, _)| {
        let age = i128::from(observed) - i128::from(*at);
        age >= 0 && age as u128 <= period.as_millis()
    }) else {
        return;
    };
    let mut reading = reading.clone();
    if extended {
        let gpus = reading["gpus"].as_object_mut().expect("GPU map");
        *gpus = std::mem::take(gpus)
            .into_iter()
            .map(|(uuid, values)| (gpu_key(&uuid), values))
            .collect();
    } else {
        reading
            .as_object_mut()
            .expect("resource object")
            .remove("inventory");
        for gpu in reading["gpus"]
            .as_object_mut()
            .expect("GPU map")
            .values_mut()
        {
            gpu.as_object_mut()
                .expect("GPU object")
                .retain(|field, _| GPU_METRICS[..2].contains(&field.as_str()));
        }
    }
    if hw_version < 1 {
        if let Some(obj) = reading.as_object_mut() {
            for field in HOST_HW_FIELDS {
                obj.remove(field);
            }
            if let Some(inv) = obj.get_mut("inventory").and_then(Value::as_object_mut) {
                inv.remove("l3_domains");
            }
        }
    }
    if hw_version < 2 {
        if let Some(obj) = reading.as_object_mut() {
            for field in RESCTRL_FIELDS {
                obj.remove(field);
            }
        }
    }
    measurement["resources"] = reading;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_and_ram() {
        let a = cpu_ticks("cpu  10 0 10 80 0 0 0 0 3 0\ncpu0 0\n");
        let b = cpu_ticks("cpu  40 0 30 130 0 0 0 0 5 0\ncpu0 0\n");
        assert_eq!(cpu_pct(a, b), Some(50.0));
        assert_eq!(cpu_pct(None, b), None);
        assert_eq!(cpu_pct(b, a), None);
        assert_eq!(
            memory("MemTotal: 1024 kB\nMemAvailable: 256 kB\n"),
            Some((1024, 768))
        );
        assert_eq!(memory("MemTotal: 1024 kB\n"), None);
    }

    #[test]
    fn gpu_and_load() -> Result<()> {
        let gpus = parse_gpu(
            "0, GPU-6c849b47-7111-9265-9d42-ff8eddc05a2d, 42, [N/A], 60, 350.77, 480, 2775, 10251, 45, 4, 16",
        )?;
        assert_eq!(gpu_key(&gpus[0].uuid), "GPU-9d42ff8eddc05a2d");
        assert_eq!(
            gpus[0].values[..7],
            [
                Some(42.0),
                None,
                Some(60.0),
                Some(350.77),
                Some(480.0),
                Some(2775.0),
                Some(10251.0)
            ]
        );
        assert_eq!(parse_pcie("0 5 2")[&0], (Some(5.0), Some(2.0)));
        assert_eq!(load_average("16.01 15.92 14.15 1/100 1234"), Some(16.01));
        Ok(())
    }

    #[test]
    fn telemetry_negotiates_without_changing_producer_datasets() -> Result<()> {
        let definition: Value = serde_json::from_str(include_str!(
            "../../../protocol/examples/demo-tensor/definition.json"
        ))?;
        let original: Value = serde_json::from_str(include_str!(
            "../../../protocol/examples/demo-tensor/measurement.json"
        ))?;
        let at = &original["observed_at"];
        let uuid = "GPU-6c849b47-7111-9265-9d42-ff8eddc05a2d";
        let readings = VecDeque::from([(
            visualis_protocol::time_ms(at)?,
            json!({
                "sampled_at": at,
                "gpus": {uuid:{"util_pct":98,"vram_used_mib":1024,"power_w":350.5,"gpu_mhz":2775}},
                "inventory":{"cpu_model":null,"physical_cores":8,"logical_cpus":16,
                    "ram_total_gib":64,"gpus":{"GPU-9d42ff8eddc05a2d":{"model":"Test GPU","vram_total_mib":24564}}}
            }),
        )]);
        let mut extended = original.clone();
        attach(&readings, Duration::from_secs(30), true, &mut extended);
        visualis_protocol::validate_measurement(&extended, &definition)?;
        assert_eq!(extended["experiment_id"], original["experiment_id"]);
        assert_eq!(extended["datasets"], original["datasets"]);
        assert_eq!(
            extended["resources"]["gpus"]["GPU-9d42ff8eddc05a2d"]["power_w"],
            350.5
        );
        assert!(!extended.to_string().contains(uuid));
        let mut legacy = original;
        attach(&readings, Duration::from_secs(30), false, &mut legacy);
        visualis_protocol::validate_measurement(&legacy, &definition)?;
        assert_eq!(
            legacy["resources"]["gpus"][uuid],
            json!({"util_pct":98,"vram_used_mib":1024})
        );
        assert!(
            !legacy["resources"]
                .as_object()
                .unwrap()
                .contains_key("inventory")
        );
        extended["resources"]["gpus"]["GPU-9d42ff8eddc05a2d"]["fan_pct"] = json!(101);
        assert!(visualis_protocol::validate_measurement(&extended, &definition).is_err());
        Ok(())
    }

    #[test]
    fn hw_telemetry_negotiates_independently_and_validates() -> Result<()> {
        let definition: Value = serde_json::from_str(include_str!(
            "../../../protocol/examples/demo-tensor/definition.json"
        ))?;
        let original: Value = serde_json::from_str(include_str!(
            "../../../protocol/examples/demo-tensor/measurement.json"
        ))?;
        let at = &original["observed_at"];
        let hw = crate::host_hw::HwSample {
            ccd_util_pct: Some(BTreeMap::from([("ccd0".into(), 64.2), ("ccd1".into(), 12.8)])),
            ccd_freq_mhz: Some(BTreeMap::from([("ccd0".into(), 5120.5), ("ccd1".into(), 3200.0)])),
            ccd_l3_used_mib: Some(BTreeMap::from([("ccd0".into(), 20.5), ("ccd1".into(), 31.2)])),
            ccd_mbm_mb_s: Some(BTreeMap::from([("ccd0".into(), 1200.0), ("ccd1".into(), 450.5)])),
            cpu_temp_c: Some(BTreeMap::from([
                ("tctl".into(), 58.25),
                ("tccd1".into(), 49.0),
                ("tccd2".into(), 42.5),
            ])),
            pkg_watt: Some(92.4),
            cor_watt: Some(61.1),
        };
        let mut reading = json!({
            "sampled_at": at,
            "cpu_pct": 38.5,
            "load_1m": 4.2,
            "ram_used_gib": 12.0,
            "ram_pct": 18.75,
            "gpus": {},
            "inventory": {
                "cpu_model": "Test CPU",
                "physical_cores": 16,
                "logical_cpus": 32,
                "ram_total_gib": 64.0,
                "gpus": {},
                "l3_domains": [
                    {"id": "ccd0", "label": "CCD0 (96 MiB)", "l3_size_kib": 98304, "physical_cores": 8, "logical_cpus": 16},
                    {"id": "ccd1", "label": "CCD1 (32 MiB)", "l3_size_kib": 32768, "physical_cores": 8, "logical_cpus": 16}
                ]
            }
        });
        reading
            .as_object_mut()
            .unwrap()
            .extend(serde_json::to_value(&hw)?.as_object().unwrap().clone());
        let readings = VecDeque::from([(visualis_protocol::time_ms(at)?, reading)]);

        // Full negotiation (extended GPU + host HW v2 including resctrl).
        let mut full = original.clone();
        attach_with_hw(&readings, Duration::from_secs(30), true, 2, &mut full);
        visualis_protocol::validate_measurement(&full, &definition)?;
        assert_eq!(full["resources"]["ccd_util_pct"]["ccd0"], 64.2);
        assert_eq!(full["resources"]["ccd_l3_used_mib"]["ccd0"], 20.5);
        assert_eq!(full["resources"]["ccd_mbm_mb_s"]["ccd1"], 450.5);
        assert_eq!(full["resources"]["pkg_watt"], 92.4);
        assert_eq!(full["resources"]["inventory"]["l3_domains"][0]["id"], "ccd0");

        // Host HW v1 collector receives CCD/freq/temp/power without resctrl fields.
        let mut hw1 = original.clone();
        attach_with_hw(&readings, Duration::from_secs(30), true, 1, &mut hw1);
        visualis_protocol::validate_measurement(&hw1, &definition)?;
        assert_eq!(hw1["resources"]["ccd_util_pct"]["ccd0"], 64.2);
        assert!(hw1["resources"].get("ccd_l3_used_mib").is_none());
        assert!(hw1["resources"].get("ccd_mbm_mb_s").is_none());

        // Older v2 collector receives inventory & extended GPU, without new host HW fields.
        let mut v2 = original.clone();
        attach_with_hw(&readings, Duration::from_secs(30), true, 0, &mut v2);
        visualis_protocol::validate_measurement(&v2, &definition)?;
        assert!(v2["resources"].get("ccd_util_pct").is_none());
        assert!(v2["resources"].get("pkg_watt").is_none());
        assert!(v2["resources"].get("ccd_l3_used_mib").is_none());
        assert!(v2["resources"]["inventory"].get("l3_domains").is_none());

        // Legacy v1 collector receives minimal fields only.
        let mut v1 = original;
        attach_with_hw(&readings, Duration::from_secs(30), false, 0, &mut v1);
        visualis_protocol::validate_measurement(&v1, &definition)?;
        assert!(v1["resources"].get("inventory").is_none());
        assert!(v1["resources"].get("ccd_freq_mhz").is_none());
        Ok(())
    }
}
