//! Pure-Rust Linux/AMD/Intel host hardware telemetry read from `/proc` and `/sys`.
//! Discovers L3/CCD topology, hwmon CPU temperature sensors, and powercap RAPL
//! zones dynamically with zero external commands and graceful degradation.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

const SYS_CPU: &str = "/sys/devices/system/cpu";
const SYS_HWMON: &str = "/sys/class/hwmon";
const SYS_POWERCAP: &str = "/sys/class/powercap";
const SYS_RESCTRL_MON: &str = "/sys/fs/resctrl/mon_data";
const MNT_RESCTRL_MON: &str = "/mnt/resctrl/mon_data";
const PROC_STAT: &str = "/proc/stat";

/// Max plausible power reading (W) to reject counter resets or suspend glitches.
const MAX_PLAUSIBLE_WATTS: f64 = 10_000.0;
/// Max plausible CPU temperature (°C) to reject unplugged/corrupt sensors.
const MAX_PLAUSIBLE_TEMP_C: f64 = 250.0;
/// Max plausible per-CCD memory bandwidth (MB/s) to reject counter glitches.
const MAX_PLAUSIBLE_MB_S: f64 = 1_000_000.0;
/// Max number of sensors/domains emitted per map to keep wire payloads bounded.
const MAX_MAP_ENTRIES: usize = 64;

/// Discovered L3 cache / CCD domain metadata stored in host inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct L3DomainInfo {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub l3_size_kib: Option<u64>,
    pub physical_cores: usize,
    pub logical_cpus: usize,
}

/// Internal L3 cache / CCD domain topology with CPU membership.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct L3Domain {
    pub cache_id: u32,
    pub info: L3DomainInfo,
    /// All logical CPU IDs sharing this L3 cache (physical + SMT siblings).
    pub logical_cpu_ids: Vec<usize>,
    /// One canonical logical CPU ID per unique physical core in this domain.
    pub physical_core_ids: Vec<usize>,
}

/// Optional host hardware readings attached to a resource sample.
/// All fields omit cleanly when unavailable so legacy consumers are unaffected.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct HwSample {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ccd_util_pct: Option<BTreeMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ccd_freq_mhz: Option<BTreeMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ccd_l3_used_mib: Option<BTreeMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ccd_mbm_mb_s: Option<BTreeMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_temp_c: Option<BTreeMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pkg_watt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cor_watt: Option<f64>,
}

#[cfg(test)]
impl HwSample {
    pub fn is_empty(&self) -> bool {
        self.ccd_util_pct.is_none()
            && self.ccd_freq_mhz.is_none()
            && self.ccd_l3_used_mib.is_none()
            && self.ccd_mbm_mb_s.is_none()
            && self.cpu_temp_c.is_none()
            && self.pkg_watt.is_none()
            && self.cor_watt.is_none()
    }
}

/// Per-CPU `/proc/stat` cumulative ticks `(total, idle_plus_iowait)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuStatTicks {
    pub total: u64,
    pub idle: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RaplReading {
    energy_uj: u64,
    at: Instant,
}

#[derive(Debug, Clone)]
struct RaplZone {
    kind: RaplKind,
    path: PathBuf,
    previous: Option<RaplReading>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RaplKind {
    Package,
    Core,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MbmReading {
    bytes: u64,
    at: Instant,
}

/// Stateful pure-Rust hardware telemetry sampler for a single host.
pub struct HwMonitor {
    domains: Vec<L3Domain>,
    prev_cpu_ticks: Option<BTreeMap<usize, CpuStatTicks>>,
    prev_mbm: BTreeMap<String, MbmReading>,
    rapl_zones: Vec<RaplZone>,
    rapl_discovered: bool,
    resctrl_dir: Option<PathBuf>,
}

impl HwMonitor {
    pub fn new() -> Self {
        Self::with_resctrl_dir(None)
    }

    pub fn with_resctrl_dir(resctrl_dir: Option<PathBuf>) -> Self {
        let domains = discover_l3_domains(Path::new(SYS_CPU));
        let rapl_zones = discover_rapl_zones(Path::new(SYS_POWERCAP));
        Self {
            domains,
            prev_cpu_ticks: None,
            prev_mbm: BTreeMap::new(),
            rapl_zones,
            rapl_discovered: true,
            resctrl_dir,
        }
    }

    /// Return serializable L3 domain inventory metadata, if any domain was discovered.
    pub fn l3_inventory(&self) -> Option<Vec<L3DomainInfo>> {
        if self.domains.is_empty() {
            None
        } else {
            Some(self.domains.iter().map(|d| d.info.clone()).collect())
        }
    }

    /// Sample hardware telemetry using the caller's `/proc/stat` text (when already read)
    /// and current monotonic timestamp. Never panics or logs permission denials.
    pub fn sample(&mut self, proc_stat: Option<&str>, now: Instant) -> HwSample {
        let mut out = HwSample::default();

        // Re-discover topology if initially empty (e.g. hotplug or late sysfs mount).
        if self.domains.is_empty() {
            self.domains = discover_l3_domains(Path::new(SYS_CPU));
        }

        // 1. Per-CCD utilization deltas from /proc/stat.
        if let Some(stat_text) = proc_stat {
            let current = parse_per_cpu_stat(stat_text);
            if let Some(prev) = self.prev_cpu_ticks.as_ref() {
                out.ccd_util_pct = compute_ccd_util(&self.domains, prev, &current);
            }
            if !current.is_empty() {
                self.prev_cpu_ticks = Some(current);
            }
        }

        // 2. Per-CCD effective frequency (MHz) averaged over unique physical cores.
        out.ccd_freq_mhz = read_ccd_freq_mhz(Path::new(SYS_CPU), &self.domains);

        // 3. Per-CCD L3 cache occupancy (MiB) and memory bandwidth (MB/s) via resctrl (native or mounted).
        let resctrl_mon = self
            .resctrl_dir
            .as_deref()
            .map(resolve_resctrl_mon_dir)
            .unwrap_or_else(default_resctrl_mon_dir);
        let (l3_used, mbm_bw) =
            sample_resctrl(&resctrl_mon, &self.domains, &mut self.prev_mbm, now);
        out.ccd_l3_used_mib = l3_used;
        out.ccd_mbm_mb_s = mbm_bw;

        // 4. CPU temperatures (°C) via hwmon (k10temp -> zenpower -> coretemp).
        out.cpu_temp_c = read_cpu_temps(Path::new(SYS_HWMON));

        // 5. CPU power (W) via powercap RAPL energy_uj deltas.
        if !self.rapl_discovered {
            self.rapl_zones = discover_rapl_zones(Path::new(SYS_POWERCAP));
            self.rapl_discovered = true;
        }
        let (pkg, cor) = sample_rapl_zones(&mut self.rapl_zones, now);
        out.pkg_watt = pkg;
        out.cor_watt = cor;

        out
    }

    /// Convenience wrapper that reads `/proc/stat` directly.
    #[allow(dead_code)]
    pub fn sample_now(&mut self) -> HwSample {
        let stat = fs::read_to_string(PROC_STAT).ok();
        self.sample(stat.as_deref(), Instant::now())
    }
}

impl Default for HwMonitor {
    fn default() -> Self {
        Self::new()
    }
}

/// Parse a Linux CPU list such as `"0,16"` or `"0-3,16-19"` into sorted unique CPU IDs.
pub fn parse_cpu_list(text: &str) -> Vec<usize> {
    let mut ids = BTreeSet::new();
    for part in text.trim().split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((start_s, end_s)) = part.split_once('-') {
            if let (Ok(start), Ok(end)) = (start_s.trim().parse::<usize>(), end_s.trim().parse::<usize>())
                && start <= end
                && end - start <= 1024
            {
                for id in start..=end {
                    ids.insert(id);
                }
            }
        } else if let Ok(id) = part.parse::<usize>() {
            ids.insert(id);
        }
    }
    ids.into_iter().collect()
}

/// Parse Linux cache size strings like `"98304K"`, `"32M"`, `"1G"`, or plain bytes into KiB.
pub fn parse_cache_size_kib(text: &str) -> Option<u64> {
    let s = text.trim();
    if s.is_empty() {
        return None;
    }
    let last = s.as_bytes().last().copied()?;
    let (digits, mult) = match last {
        b'K' | b'k' => (&s[..s.len() - 1], 1u64),
        b'M' | b'm' => (&s[..s.len() - 1], 1024u64),
        b'G' | b'g' => (&s[..s.len() - 1], 1024u64 * 1024),
        b'0'..=b'9' => (s, 0u64),
        _ => return None,
    };
    let n = digits.trim().parse::<u64>().ok()?;
    if mult == 0 {
        Some(n / 1024)
    } else {
        n.checked_mul(mult)
    }
}

fn format_l3_size(kib: u64) -> String {
    if kib >= 1024 && kib % 1024 == 0 {
        format!("{} MiB", kib / 1024)
    } else if kib >= 1024 {
        format!("{:.1} MiB", kib as f64 / 1024.0)
    } else {
        format!("{kib} KiB")
    }
}

/// Discover L3 cache domains (CCDs) dynamically from `sys_cpu_root` (e.g. `/sys/devices/system/cpu`).
pub fn discover_l3_domains(sys_cpu_root: &Path) -> Vec<L3Domain> {
    let Ok(entries) = fs::read_dir(sys_cpu_root) else {
        return Vec::new();
    };
    let mut cpu_ids = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(rest) = name.strip_prefix("cpu")
            && !rest.is_empty()
            && rest.bytes().all(|b| b.is_ascii_digit())
            && let Ok(id) = rest.parse::<usize>()
        {
            cpu_ids.push(id);
        }
    }
    cpu_ids.sort_unstable();
    if cpu_ids.is_empty() {
        return Vec::new();
    }

    // Group logical CPUs by cache/index3/id. If no CPU exposes index3, fall back to one domain.
    struct RawDomain {
        cache_id: u32,
        l3_size_kib: Option<u64>,
        logical: BTreeSet<usize>,
        physical: BTreeSet<usize>,
    }

    let mut by_cache: BTreeMap<u32, RawDomain> = BTreeMap::new();
    let mut saw_index3 = false;
    let mut fallback_logical = BTreeSet::new();
    let mut fallback_physical = BTreeSet::new();

    for cpu_id in cpu_ids {
        let cpu_dir = sys_cpu_root.join(format!("cpu{cpu_id}"));
        let phys_rep = fs::read_to_string(cpu_dir.join("topology/core_cpus_list"))
            .or_else(|_| fs::read_to_string(cpu_dir.join("topology/thread_siblings_list")))
            .ok()
            .and_then(|s| parse_cpu_list(&s).into_iter().next())
            .unwrap_or(cpu_id);

        fallback_logical.insert(cpu_id);
        fallback_physical.insert(phys_rep);

        let index3 = cpu_dir.join("cache/index3");
        if let Ok(id_str) = fs::read_to_string(index3.join("id"))
            && let Ok(cache_id) = id_str.trim().parse::<u32>()
        {
            saw_index3 = true;
            let size_kib = fs::read_to_string(index3.join("size"))
                .ok()
                .and_then(|s| parse_cache_size_kib(&s));
            let dom = by_cache.entry(cache_id).or_insert_with(|| RawDomain {
                cache_id,
                l3_size_kib: None,
                logical: BTreeSet::new(),
                physical: BTreeSet::new(),
            });
            if dom.l3_size_kib.is_none() {
                dom.l3_size_kib = size_kib;
            }
            dom.logical.insert(cpu_id);
            dom.physical.insert(phys_rep);
        }
    }

    let mut raw: Vec<RawDomain> = if saw_index3 {
        by_cache.into_values().collect()
    } else {
        vec![RawDomain {
            cache_id: 0,
            l3_size_kib: None,
            logical: fallback_logical,
            physical: fallback_physical,
        }]
    };

    // Order domains by their lowest logical CPU ID (then cache ID) for stable CCD0, CCD1, ...
    raw.sort_by_key(|d| (d.logical.iter().next().copied().unwrap_or(usize::MAX), d.cache_id));
    raw.truncate(MAX_MAP_ENTRIES);

    let sizes_differ = {
        let unique: BTreeSet<Option<u64>> = raw.iter().map(|d| d.l3_size_kib).collect();
        raw.len() > 1 && unique.len() > 1 && raw.iter().any(|d| d.l3_size_kib.is_some())
    };
    let single = raw.len() == 1;

    raw.into_iter()
        .enumerate()
        .map(|(idx, dom)| {
            let id = format!("ccd{idx}");
            let label = if single {
                "CPU".to_owned()
            } else if sizes_differ {
                if let Some(kib) = dom.l3_size_kib {
                    format!("CCD{idx} ({})", format_l3_size(kib))
                } else {
                    format!("CCD{idx}")
                }
            } else {
                format!("CCD{idx}")
            };
            let logical_cpu_ids: Vec<usize> = dom.logical.into_iter().collect();
            let physical_core_ids: Vec<usize> = dom.physical.into_iter().collect();
            L3Domain {
                cache_id: dom.cache_id,
                info: L3DomainInfo {
                    id,
                    label,
                    l3_size_kib: dom.l3_size_kib,
                    physical_cores: physical_core_ids.len(),
                    logical_cpus: logical_cpu_ids.len(),
                },
                logical_cpu_ids,
                physical_core_ids,
            }
        })
        .collect()
}

/// Parse per-CPU lines (`cpu0`, `cpu1`, ...) from `/proc/stat`.
pub fn parse_per_cpu_stat(text: &str) -> BTreeMap<usize, CpuStatTicks> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        let Some(suffix) = name.strip_prefix("cpu") else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(cpu_id) = suffix.parse::<usize>() else {
            continue;
        };
        // Take the first 8 columns (user, nice, system, idle, iowait, irq, softirq, steal).
        // guest and guest_nice are already accounted for in user and nice.
        let Ok(values) = parts
            .take(8)
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
        else {
            continue;
        };
        if values.len() < 5 {
            continue;
        }
        let Some(total) = values.iter().try_fold(0u64, |acc, v| acc.checked_add(*v)) else {
            continue;
        };
        let Some(idle) = values[3].checked_add(values[4]) else {
            continue;
        };
        out.insert(cpu_id, CpuStatTicks { total, idle });
    }
    out
}

/// Compute per-CCD CPU utilization (`0.0..=100.0`) from consecutive per-CPU `/proc/stat` snapshots.
pub fn compute_ccd_util(
    domains: &[L3Domain],
    prev: &BTreeMap<usize, CpuStatTicks>,
    cur: &BTreeMap<usize, CpuStatTicks>,
) -> Option<BTreeMap<String, f64>> {
    let mut out = BTreeMap::new();
    for dom in domains {
        let mut total_delta = 0u64;
        let mut idle_delta = 0u64;
        let mut matched = 0usize;
        for cpu_id in &dom.logical_cpu_ids {
            let (Some(p), Some(c)) = (prev.get(cpu_id), cur.get(cpu_id)) else {
                continue;
            };
            let (Some(dt), Some(di)) = (c.total.checked_sub(p.total), c.idle.checked_sub(p.idle))
            else {
                continue;
            };
            if di > dt {
                continue;
            }
            total_delta = total_delta.saturating_add(dt);
            idle_delta = idle_delta.saturating_add(di);
            matched += 1;
        }
        if matched > 0 && total_delta > 0 && idle_delta <= total_delta {
            let pct = (100.0 * (total_delta - idle_delta) as f64 / total_delta as f64)
                .clamp(0.0, 100.0);
            if pct.is_finite() {
                out.insert(dom.info.id.clone(), pct);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Read effective frequency (MHz) per CCD across unique physical cores.
pub fn read_ccd_freq_mhz(sys_cpu_root: &Path, domains: &[L3Domain]) -> Option<BTreeMap<String, f64>> {
    let mut out = BTreeMap::new();
    for dom in domains {
        let mut sum_mhz = 0.0f64;
        let mut count = 0usize;
        for cpu_id in &dom.physical_core_ids {
            let cpufreq = sys_cpu_root.join(format!("cpu{cpu_id}/cpufreq"));
            let khz = fs::read_to_string(cpufreq.join("scaling_cur_freq"))
                .or_else(|_| fs::read_to_string(cpufreq.join("cpuinfo_cur_freq")))
                .ok()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|n| n.is_finite() && *n > 0.0);
            if let Some(khz) = khz {
                sum_mhz += khz / 1000.0;
                count += 1;
            }
        }
        if count > 0 {
            let mean = sum_mhz / count as f64;
            if mean.is_finite() && mean >= 0.0 {
                out.insert(dom.info.id.clone(), mean);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Normalize a hwmon sensor label (e.g. `"Tctl"` -> `"tctl"`, `"Package id 0"` -> `"package_id_0"`).
pub fn normalize_sensor_key(label: &str) -> Option<String> {
    let mut key = String::with_capacity(label.len());
    let mut last_underscore = true;
    for ch in label.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            key.push(ch.to_ascii_lowercase());
            last_underscore = false;
        } else if (ch == '-' || ch == '_' || ch.is_ascii_whitespace()) && !last_underscore {
            key.push('_');
            last_underscore = true;
        }
    }
    while key.ends_with('_') {
        key.pop();
    }
    if key.is_empty() || key.len() > 80 {
        None
    } else {
        Some(key)
    }
}

/// Parse all `temp*_label` / `temp*_input` pairs inside a single hwmon directory.
pub fn parse_hwmon_temps(hwmon_dir: &Path, driver: &str) -> Option<BTreeMap<String, f64>> {
    let entries = fs::read_dir(hwmon_dir).ok()?;
    let mut indices = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(mid) = name
            .strip_prefix("temp")
            .and_then(|s| s.strip_suffix("_input"))
            && !mid.is_empty()
            && mid.bytes().all(|b| b.is_ascii_digit())
            && let Ok(idx) = mid.parse::<u32>()
        {
            indices.push(idx);
        }
    }
    indices.sort_unstable();

    let mut parsed: Vec<(String, f64)> = Vec::new();
    for idx in indices {
        let raw = match fs::read_to_string(hwmon_dir.join(format!("temp{idx}_input"))) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let Ok(millideg) = raw.trim().parse::<f64>() else {
            continue;
        };
        let celsius = millideg / 1000.0;
        if !celsius.is_finite() || !(0.0..=MAX_PLAUSIBLE_TEMP_C).contains(&celsius) {
            continue;
        }
        let key = fs::read_to_string(hwmon_dir.join(format!("temp{idx}_label")))
            .ok()
            .and_then(|s| normalize_sensor_key(&s))
            .unwrap_or_else(|| format!("temp{idx}"));
        parsed.push((key, celsius));
    }

    if parsed.is_empty() {
        return None;
    }

    // For Intel coretemp, prefer package sensors when present to avoid dozens of core traces.
    let filter_packages =
        driver == "coretemp" && parsed.iter().any(|(k, _)| k.starts_with("package"));
    let mut out = BTreeMap::new();
    for (key, value) in parsed {
        if filter_packages && !key.starts_with("package") {
            continue;
        }
        if out.len() >= MAX_MAP_ENTRIES {
            break;
        }
        out.entry(key).or_insert(value);
    }
    (!out.is_empty()).then_some(out)
}

/// Scan `sys_hwmon_root` (e.g. `/sys/class/hwmon`) for `k10temp`, falling back to
/// `zenpower` then `coretemp`, and read paired temperature sensors in °C.
pub fn read_cpu_temps(sys_hwmon_root: &Path) -> Option<BTreeMap<String, f64>> {
    let entries = fs::read_dir(sys_hwmon_root).ok()?;
    let mut candidates: Vec<(u8, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(name) = fs::read_to_string(path.join("name")) else {
            continue;
        };
        let name = name.trim();
        let priority = match name {
            "k10temp" => 0,
            "zenpower" => 1,
            "coretemp" => 2,
            _ => continue,
        };
        candidates.push((priority, name.to_owned(), path));
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
    for (_, driver, path) in candidates {
        if let Some(temps) = parse_hwmon_temps(&path, &driver) {
            return Some(temps);
        }
    }
    None
}

/// Discover `intel-rapl:0` and its immediate subzones under `powercap_root`.
fn discover_rapl_zones(powercap_root: &Path) -> Vec<RaplZone> {
    let mut paths = Vec::new();
    let root_zone = powercap_root.join("intel-rapl:0");
    if root_zone.is_dir() {
        paths.push(root_zone);
    }
    if let Ok(entries) = fs::read_dir(powercap_root) {
        let mut subzones = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            // Match immediate subzones `intel-rapl:0:<n>` only (no nested grandchildren).
            if let Some(rest) = name.strip_prefix("intel-rapl:0:")
                && !rest.is_empty()
                && rest.bytes().all(|b| b.is_ascii_digit())
            {
                subzones.push(entry.path());
            }
        }
        subzones.sort();
        paths.extend(subzones);
    }

    let mut zones = Vec::new();
    for path in paths {
        let Ok(raw_name) = fs::read_to_string(path.join("name")) else {
            continue;
        };
        let kind = match raw_name.trim() {
            "package-0" => RaplKind::Package,
            "core" => RaplKind::Core,
            _ => continue,
        };
        // Only keep zones whose energy_uj is currently readable; avoid later error spam.
        if !path.join("energy_uj").is_file() {
            continue;
        }
        zones.push(RaplZone {
            kind,
            path,
            previous: None,
        });
    }
    zones
}

/// Wrap-safe RAPL delta power calculation in Watts.
/// Returns `None` when `dt_us == 0`, `max_range_uj == 0`, or the result is implausible.
pub fn rapl_watts(prev_uj: u64, cur_uj: u64, max_range_uj: u64, dt_us: u128) -> Option<f64> {
    if dt_us == 0 || max_range_uj == 0 {
        return None;
    }
    let delta_uj = if cur_uj >= prev_uj {
        u128::from(cur_uj - prev_uj)
    } else {
        // Counter wrapped around `max_range_uj`.
        if prev_uj > max_range_uj || cur_uj > max_range_uj {
            return None;
        }
        u128::from(max_range_uj - prev_uj) + u128::from(cur_uj)
    };
    let watts = delta_uj as f64 / dt_us as f64;
    (watts.is_finite() && (0.0..=MAX_PLAUSIBLE_WATTS).contains(&watts)).then_some(watts)
}

fn read_u64_file(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse::<u64>().ok()
}

/// Convert an MBM cumulative byte delta over `dt_us` microseconds into decimal MB/s.
/// (1 byte / 1 µs == 1 MB/s.)
pub fn mbm_mb_s(prev_bytes: u64, cur_bytes: u64, dt_us: u128) -> Option<f64> {
    if dt_us == 0 || cur_bytes < prev_bytes {
        return None;
    }
    let delta = u128::from(cur_bytes - prev_bytes);
    let mb_s = delta as f64 / dt_us as f64;
    (mb_s.is_finite() && (0.0..=MAX_PLAUSIBLE_MB_S).contains(&mb_s)).then_some(mb_s)
}

/// Resolve a configured `resctrl` path to its `mon_data` directory.
/// Accepts a `resctrl` root (e.g. `/mnt/resctrl`), a monitoring group
/// (e.g. `/mnt/resctrl/mon_groups/vm`), or a `mon_data` directory directly.
pub fn resolve_resctrl_mon_dir(configured: &Path) -> PathBuf {
    let mon_data = configured.join("mon_data");
    if mon_data.is_dir() {
        mon_data
    } else {
        configured.to_path_buf()
    }
}

/// Default `resctrl` monitoring path: native `/sys/fs/resctrl/mon_data` when present,
/// otherwise mounted `/mnt/resctrl/mon_data` when present, falling back to native.
pub fn default_resctrl_mon_dir() -> PathBuf {
    let native = Path::new(SYS_RESCTRL_MON);
    if native.is_dir() {
        return native.to_path_buf();
    }
    let mounted = Path::new(MNT_RESCTRL_MON);
    if mounted.is_dir() {
        return mounted.to_path_buf();
    }
    native.to_path_buf()
}

/// Sample Linux `resctrl` L3 cache occupancy (MiB) and total memory bandwidth (MB/s)
/// from `<mon_data_root>/mon_L3_*`. Returns `(None, None)` silently when
/// `resctrl` is not mounted or unreadable.
fn sample_resctrl(
    mon_data_root: &Path,
    domains: &[L3Domain],
    prev_mbm: &mut BTreeMap<String, MbmReading>,
    now: Instant,
) -> (Option<BTreeMap<String, f64>>, Option<BTreeMap<String, f64>>) {
    let Ok(entries) = fs::read_dir(mon_data_root) else {
        return (None, None);
    };
    let mut dirs: Vec<(u32, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(rest) = name.strip_prefix("mon_L3_")
            && !rest.is_empty()
            && rest.bytes().all(|b| b.is_ascii_digit())
            && let Ok(cache_id) = rest.parse::<u32>()
        {
            dirs.push((cache_id, entry.path()));
        }
    }
    dirs.sort_by_key(|(id, _)| *id);
    dirs.truncate(MAX_MAP_ENTRIES);

    let mut l3_used = BTreeMap::new();
    let mut mbm_bw = BTreeMap::new();
    for (cache_id, path) in dirs {
        let key = domains
            .iter()
            .find(|d| d.cache_id == cache_id)
            .map(|d| d.info.id.clone())
            .unwrap_or_else(|| format!("ccd{cache_id}"));
        if let Some(bytes) = read_u64_file(&path.join("llc_occupancy")) {
            let mib = bytes as f64 / 1_048_576.0;
            if mib.is_finite() && mib >= 0.0 {
                l3_used.insert(key.clone(), mib);
            }
        }
        if let Some(cur_bytes) = read_u64_file(&path.join("mbm_total_bytes")) {
            if let Some(prev) = prev_mbm.get(&key) {
                let dt_us = now.saturating_duration_since(prev.at).as_micros();
                if let Some(rate) = mbm_mb_s(prev.bytes, cur_bytes, dt_us) {
                    mbm_bw.insert(key.clone(), rate);
                }
            }
            prev_mbm.insert(
                key,
                MbmReading {
                    bytes: cur_bytes,
                    at: now,
                },
            );
        }
    }
    (
        (!l3_used.is_empty()).then_some(l3_used),
        (!mbm_bw.is_empty()).then_some(mbm_bw),
    )
}

fn sample_rapl_zones(zones: &mut [RaplZone], now: Instant) -> (Option<f64>, Option<f64>) {
    let mut pkg_watt = None;
    let mut cor_watt = None;
    for zone in zones.iter_mut() {
        let Some(cur_uj) = read_u64_file(&zone.path.join("energy_uj")) else {
            // PermissionDenied / NotFound / transient read failure — skip silently.
            continue;
        };
        let max_range_uj = read_u64_file(&zone.path.join("max_energy_range_uj")).unwrap_or(0);
        if let Some(prev) = zone.previous {
            let dt_us = now.saturating_duration_since(prev.at).as_micros();
            if let Some(w) = rapl_watts(prev.energy_uj, cur_uj, max_range_uj, dt_us) {
                match zone.kind {
                    RaplKind::Package => pkg_watt = Some(w),
                    RaplKind::Core => cor_watt = Some(w),
                }
            }
        }
        zone.previous = Some(RaplReading {
            energy_uj: cur_uj,
            at: now,
        });
    }
    (pkg_watt, cor_watt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "visualis-host-hw-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cpu_list_and_cache_size_parsing() {
        assert_eq!(parse_cpu_list("0,16\n"), vec![0, 16]);
        assert_eq!(parse_cpu_list("0-2,16-17"), vec![0, 1, 2, 16, 17]);
        assert_eq!(parse_cpu_list("5"), vec![5]);
        assert_eq!(parse_cpu_list(""), Vec::<usize>::new());
        assert_eq!(parse_cache_size_kib("98304K\n"), Some(98304));
        assert_eq!(parse_cache_size_kib("32768K"), Some(32768));
        assert_eq!(parse_cache_size_kib("96M"), Some(98304));
        assert_eq!(parse_cache_size_kib("1G"), Some(1024 * 1024));
        assert_eq!(parse_cache_size_kib("33554432"), Some(32768));
        assert_eq!(parse_cache_size_kib("bad"), None);
    }

    #[test]
    fn proc_stat_per_cpu_delta_and_ccd_grouping() {
        let root = temp_dir("ccd-stat");
        // Synthetic asymmetric 2-CCD layout: 2 physical + 2 SMT per CCD.
        for (cpu, cache_id, size, siblings) in [
            (0, "0", "98304K", "0,4"),
            (1, "0", "98304K", "1,5"),
            (2, "1", "32768K", "2,6"),
            (3, "1", "32768K", "3,7"),
            (4, "0", "98304K", "0,4"),
            (5, "0", "98304K", "1,5"),
            (6, "1", "32768K", "2,6"),
            (7, "1", "32768K", "3,7"),
        ] {
            let cpu_dir = root.join(format!("cpu{cpu}"));
            fs::create_dir_all(cpu_dir.join("cache/index3")).unwrap();
            fs::create_dir_all(cpu_dir.join("topology")).unwrap();
            fs::write(cpu_dir.join("cache/index3/id"), format!("{cache_id}\n")).unwrap();
            fs::write(cpu_dir.join("cache/index3/size"), format!("{size}\n")).unwrap();
            fs::write(
                cpu_dir.join("topology/core_cpus_list"),
                format!("{siblings}\n"),
            )
            .unwrap();
        }
        let domains = discover_l3_domains(&root);
        assert_eq!(domains.len(), 2);
        assert_eq!(domains[0].info.id, "ccd0");
        assert_eq!(domains[0].info.label, "CCD0 (96 MiB)");
        assert_eq!(domains[0].info.physical_cores, 2);
        assert_eq!(domains[0].info.logical_cpus, 4);
        assert_eq!(domains[0].physical_core_ids, vec![0, 1]);
        assert_eq!(domains[0].logical_cpu_ids, vec![0, 1, 4, 5]);
        assert_eq!(domains[1].info.id, "ccd1");
        assert_eq!(domains[1].info.label, "CCD1 (32 MiB)");
        assert_eq!(domains[1].physical_core_ids, vec![2, 3]);
        assert_eq!(domains[1].logical_cpu_ids, vec![2, 3, 6, 7]);

        // Tick 1 and Tick 2: CCD0 runs at 75% busy, CCD1 runs at 25% busy.
        let t1 = "\
cpu  0 0 0 0 0 0 0 0 0 0
cpu0 100 0 0 100 0 0 0 0 5 0
cpu1 100 0 0 100 0 0 0 0 0 0
cpu4 100 0 0 100 0 0 0 0 0 0
cpu5 100 0 0 100 0 0 0 0 0 0
cpu2 100 0 0 100 0 0 0 0 0 0
cpu3 100 0 0 100 0 0 0 0 0 0
cpu6 100 0 0 100 0 0 0 0 0 0
cpu7 100 0 0 100 0 0 0 0 0 0
";
        let t2 = "\
cpu  0 0 0 0 0 0 0 0 0 0
cpu0 175 0 0 125 0 0 0 0 9 0
cpu1 175 0 0 125 0 0 0 0 0 0
cpu4 175 0 0 125 0 0 0 0 0 0
cpu5 175 0 0 125 0 0 0 0 0 0
cpu2 125 0 0 175 0 0 0 0 0 0
cpu3 125 0 0 175 0 0 0 0 0 0
cpu6 125 0 0 175 0 0 0 0 0 0
cpu7 125 0 0 175 0 0 0 0 0 0
";
        let p = parse_per_cpu_stat(t1);
        let c = parse_per_cpu_stat(t2);
        let util = compute_ccd_util(&domains, &p, &c).unwrap();
        assert!((util["ccd0"] - 75.0).abs() < 1e-9);
        assert!((util["ccd1"] - 25.0).abs() < 1e-9);

        // Frequency averages ONLY physical cores (ignores SMT siblings set to 1000 MHz).
        for (cpu, khz, use_fallback) in [
            (0, "4000000", false),
            (1, "5000000", true),
            (4, "1000000", false),
            (5, "1000000", false),
            (2, "3200000", false),
            (3, "3800000", false),
        ] {
            let dir = root.join(format!("cpu{cpu}/cpufreq"));
            fs::create_dir_all(&dir).unwrap();
            let file = if use_fallback {
                "cpuinfo_cur_freq"
            } else {
                "scaling_cur_freq"
            };
            fs::write(dir.join(file), format!("{khz}\n")).unwrap();
        }
        let freq = read_ccd_freq_mhz(&root, &domains).unwrap();
        assert!((freq["ccd0"] - 4500.0).abs() < 1e-9);
        assert!((freq["ccd1"] - 3500.0).abs() < 1e-9);

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn single_ccd_and_uniform_l3_labels() {
        let root = temp_dir("single-l3");
        for cpu in 0..2 {
            let d = root.join(format!("cpu{cpu}"));
            fs::create_dir_all(d.join("cache/index3")).unwrap();
            fs::create_dir_all(d.join("topology")).unwrap();
            fs::write(d.join("cache/index3/id"), "0\n").unwrap();
            fs::write(d.join("cache/index3/size"), "32768K\n").unwrap();
            fs::write(d.join("topology/core_cpus_list"), format!("{cpu}\n")).unwrap();
        }
        let single = discover_l3_domains(&root);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].info.label, "CPU");
        fs::remove_dir_all(&root).unwrap();

        let root2 = temp_dir("uniform-l3");
        for (cpu, cid) in [(0, 0), (1, 1)] {
            let d = root2.join(format!("cpu{cpu}"));
            fs::create_dir_all(d.join("cache/index3")).unwrap();
            fs::create_dir_all(d.join("topology")).unwrap();
            fs::write(d.join("cache/index3/id"), format!("{cid}\n")).unwrap();
            fs::write(d.join("cache/index3/size"), "32768K\n").unwrap();
            fs::write(d.join("topology/core_cpus_list"), format!("{cpu}\n")).unwrap();
        }
        let dual = discover_l3_domains(&root2);
        assert_eq!(dual.len(), 2);
        assert_eq!(dual[0].info.label, "CCD0");
        assert_eq!(dual[1].info.label, "CCD1");
        fs::remove_dir_all(&root2).unwrap();
    }

    #[test]
    fn rapl_wraparound_and_guards() {
        let max_range = 65_532_610_987u64;
        // Normal increment: 100 J over 1 s = 100 W.
        let w = rapl_watts(1_000_000, 101_000_000, max_range, 1_000_000).unwrap();
        assert!((w - 100.0).abs() < 1e-9);
        // Wrap-around: (max_range - prev) + cur = 50_000_000 + 30_000_000 = 80 J over 2 s = 40 W.
        let prev = max_range - 50_000_000;
        let cur = 30_000_000;
        let w = rapl_watts(prev, cur, max_range, 2_000_000).unwrap();
        assert!((w - 40.0).abs() < 1e-9);
        // Zero elapsed time or zero max range rejected.
        assert_eq!(rapl_watts(100, 200, max_range, 0), None);
        assert_eq!(rapl_watts(100, 200, 0, 1_000_000), None);
        // Corrupted prev > max_range on wrap rejected.
        assert_eq!(rapl_watts(max_range + 10, 5, max_range, 1_000_000), None);
        // Implausible spike rejected.
        assert_eq!(rapl_watts(0, 50_000_000_000, max_range, 1_000_000), None);
    }

    #[test]
    fn rapl_zone_sampling_uses_monotonic_elapsed_and_skips_missing() {
        let root = temp_dir("rapl");
        let pkg = root.join("intel-rapl:0");
        let core = root.join("intel-rapl:0:0");
        fs::create_dir_all(&pkg).unwrap();
        fs::create_dir_all(&core).unwrap();
        fs::write(pkg.join("name"), "package-0\n").unwrap();
        fs::write(pkg.join("max_energy_range_uj"), "65532610987\n").unwrap();
        fs::write(pkg.join("energy_uj"), "1000000000\n").unwrap();
        fs::write(core.join("name"), "core\n").unwrap();
        fs::write(core.join("max_energy_range_uj"), "65532610987\n").unwrap();
        // Omit energy_uj for core to verify silent skipping.

        let mut zones = discover_rapl_zones(&root);
        assert_eq!(zones.len(), 1);
        let t0 = Instant::now();
        assert_eq!(sample_rapl_zones(&mut zones, t0), (None, None));
        fs::write(pkg.join("energy_uj"), "1090000000\n").unwrap();
        let (p, c) = sample_rapl_zones(&mut zones, t0 + Duration::from_secs(2));
        assert!((p.unwrap() - 45.0).abs() < 1e-9);
        assert_eq!(c, None);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn k10temp_and_coretemp_parsing() {
        let root = temp_dir("hwmon");
        let other = root.join("hwmon0");
        let k10 = root.join("hwmon5");
        let intel = root.join("hwmon7");
        fs::create_dir_all(&other).unwrap();
        fs::create_dir_all(&k10).unwrap();
        fs::create_dir_all(&intel).unwrap();

        fs::write(other.join("name"), "nvme\n").unwrap();
        fs::write(other.join("temp1_label"), "Composite\n").unwrap();
        fs::write(other.join("temp1_input"), "40000\n").unwrap();

        fs::write(k10.join("name"), "k10temp\n").unwrap();
        fs::write(k10.join("temp1_label"), "Tctl\n").unwrap();
        fs::write(k10.join("temp1_input"), "49125\n").unwrap();
        fs::write(k10.join("temp3_label"), "Tccd1\n").unwrap();
        fs::write(k10.join("temp3_input"), "40500\n").unwrap();
        fs::write(k10.join("temp4_label"), "Tccd2\n").unwrap();
        fs::write(k10.join("temp4_input"), "39750\n").unwrap();

        fs::write(intel.join("name"), "coretemp\n").unwrap();
        fs::write(intel.join("temp1_label"), "Package id 0\n").unwrap();
        fs::write(intel.join("temp1_input"), "62000\n").unwrap();
        fs::write(intel.join("temp2_label"), "Core 0\n").unwrap();
        fs::write(intel.join("temp2_input"), "58000\n").unwrap();

        let temps = read_cpu_temps(&root).unwrap();
        assert_eq!(temps.len(), 3);
        assert!((temps["tctl"] - 49.125).abs() < 1e-9);
        assert!((temps["tccd1"] - 40.5).abs() < 1e-9);
        assert!((temps["tccd2"] - 39.75).abs() < 1e-9);

        // Removing k10temp falls back cleanly to coretemp (package sensor only).
        fs::remove_dir_all(&k10).unwrap();
        let fallback = read_cpu_temps(&root).unwrap();
        assert_eq!(fallback.len(), 1);
        assert!((fallback["package_id_0"] - 62.0).abs() < 1e-9);

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn hw_sample_omits_none_and_deserializes_legacy() {
        let empty: HwSample = serde_json::from_str("{}").unwrap();
        assert!(empty.is_empty());
        assert_eq!(serde_json::to_string(&empty).unwrap(), "{}");

        let partial = HwSample {
            ccd_util_pct: Some(BTreeMap::from([("ccd0".into(), 12.5)])),
            pkg_watt: Some(65.25),
            ..HwSample::default()
        };
        let encoded = serde_json::to_value(&partial).unwrap();
        assert_eq!(encoded["ccd_util_pct"]["ccd0"], 12.5);
        assert_eq!(encoded["pkg_watt"], 65.25);
        assert!(encoded.get("ccd_freq_mhz").is_none());
        assert!(encoded.get("cpu_temp_c").is_none());
        assert!(encoded.get("cor_watt").is_none());
        let decoded: HwSample = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, partial);
    }

    #[test]
    fn resctrl_l3_occupancy_and_mbm_bandwidth() {
        let root = temp_dir("resctrl");
        let l3_0 = root.join("mon_L3_00");
        let l3_1 = root.join("mon_L3_01");
        fs::create_dir_all(&l3_0).unwrap();
        fs::create_dir_all(&l3_1).unwrap();
        fs::write(l3_0.join("llc_occupancy"), "20971520\n").unwrap(); // 20.0 MiB
        fs::write(l3_1.join("llc_occupancy"), "33554432\n").unwrap(); // 32.0 MiB
        fs::write(l3_0.join("mbm_total_bytes"), "1000000\n").unwrap();
        fs::write(l3_1.join("mbm_total_bytes"), "Unavailable\n").unwrap();

        let domains = vec![
            L3Domain {
                cache_id: 0,
                info: L3DomainInfo {
                    id: "ccd0".into(),
                    label: "CCD0 (96 MiB)".into(),
                    l3_size_kib: Some(98304),
                    physical_cores: 8,
                    logical_cpus: 16,
                },
                logical_cpu_ids: vec![],
                physical_core_ids: vec![],
            },
            L3Domain {
                cache_id: 1,
                info: L3DomainInfo {
                    id: "ccd1".into(),
                    label: "CCD1 (32 MiB)".into(),
                    l3_size_kib: Some(32768),
                    physical_cores: 8,
                    logical_cpus: 16,
                },
                logical_cpu_ids: vec![],
                physical_core_ids: vec![],
            },
        ];

        let mut prev = BTreeMap::new();
        let t0 = Instant::now();
        let (occ1, bw1) = sample_resctrl(&root, &domains, &mut prev, t0);
        let occ1 = occ1.unwrap();
        assert!((occ1["ccd0"] - 20.0).abs() < 1e-9);
        assert!((occ1["ccd1"] - 32.0).abs() < 1e-9);
        assert!(bw1.is_none()); // Tick 1 has no delta yet.

        // Tick 2 after 2 s: +500_000_000 bytes -> 250.0 MB/s.
        fs::write(l3_0.join("mbm_total_bytes"), "501000000\n").unwrap();
        let (_, bw2) = sample_resctrl(&root, &domains, &mut prev, t0 + Duration::from_secs(2));
        let bw2 = bw2.unwrap();
        assert!((bw2["ccd0"] - 250.0).abs() < 1e-9);
        assert!(!bw2.contains_key("ccd1"));

        // Counter reset / wrap returns None without panicking.
        assert_eq!(mbm_mb_s(500, 100, 1_000_000), None);
        assert_eq!(mbm_mb_s(100, 200, 0), None);

        // Missing directory degrades silently.
        fs::remove_dir_all(&root).unwrap();
        let (occ3, bw3) = sample_resctrl(&root, &domains, &mut prev, t0 + Duration::from_secs(4));
        assert!(occ3.is_none());
        assert!(bw3.is_none());
    }

    #[test]
    fn resolve_resctrl_accepts_root_group_and_mon_data() {
        let root = temp_dir("resctrl-resolve");
        let root_mon = root.join("mon_data");
        let group = root.join("mon_groups").join("vm");
        let group_mon = group.join("mon_data");
        fs::create_dir_all(&root_mon).unwrap();
        fs::create_dir_all(&group_mon).unwrap();

        assert_eq!(resolve_resctrl_mon_dir(&root), root_mon);
        assert_eq!(resolve_resctrl_mon_dir(&root_mon), root_mon);
        assert_eq!(resolve_resctrl_mon_dir(&group), group_mon);
        assert_eq!(resolve_resctrl_mon_dir(&group_mon), group_mon);

        let missing = root.join("missing");
        assert_eq!(resolve_resctrl_mon_dir(&missing), missing);
        fs::remove_dir_all(&root).unwrap();
    }
}
