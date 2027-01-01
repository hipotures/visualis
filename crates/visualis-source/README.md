# visualis-source

Independent Rust HTTP daemon. Build with cargo build --release -p visualis-source.
Configure VISUALIS_SPOOL, VISUALIS_SOURCE_BIND (default 127.0.0.1:8790), and a private
VISUALIS_SOURCE_TOKEN of 32–256 printable non-space ASCII characters. Use a protected service environment;
do not pass tokens on command lines or commit them. Bind only the intended
private interface; use TLS if a credential crosses an untrusted network.
The spool root is trusted local producer storage, not a shared writable
multi-tenant security boundary.

By default, `visualis-source` removes empty, idle experiment directories
(empty `pending/`, only regular numbered definitions such as `00000001.json`, and no
activity for 24 hours) on startup and hourly thereafter. Set
`VISUALIS_SPOOL_GC_HOURS=0` to disable automatic cleanup or adjust the age
threshold. An unexpected entry at any level, including a temporary file or
symlink, prevents cleanup of the entire experiment. Disable cleanup if you
need local predecessor definitions for a later `visualis start --resume`.

Implements the v1 source API. File reads are bounded and run on blocking
workers. GET never deletes. ACK deletes exact requested regular files and
is idempotent. Inspect the rejected count and source logs for malformed
entries. The collector reports semantic validation failures and conflicts
in its own logs. Each poll retries retained files. Preserve the originals
for diagnosis, resolve the cause and use fresh IDs for corrected samples.
Never let another consumer ACK the same spool.

Run `cargo build --locked --release --workspace`, followed by
`bash tests/integration/smoke-telemetry.sh` and `bash tests/integration/check-recovery.sh`
from the repository root. Both tests use isolated temporary storage.


## Install on a compute host

Run as the user that runs experiments (not root):

```bash
git clone https://github.com/hipotures/visualis.git
cd visualis
make install
```

On first install, the first menu option is all IPv4 interfaces (`0.0.0.0:8790`).
Press Enter to accept it, or select a specific UP interface or localhost by
number. Noninteractive installation also defaults to all IPv4 interfaces.
When binding to all interfaces, register
the actual host address reachable from the central server.
Choose Custom IP:PORT for a different listener, or run `make install BIND=192.168.1.10:8790` with your actual address. The
installer builds visualis-source and the visualis-protocol validator, installs the
`visualis` CLI and producer skill, creates the user-owned spool and protected
configuration, installs and starts the systemd user unit, checks its HTTP
health, and attempts to enable user lingering for startup after reboot.
It prints the registration URL and a command to read the token privately.
Register the source once in the central Sources page; do not expose the port
on the Internet. `make install NO_LINGER=1` skips the lingering step.

To update, run `make install` again. It pulls with `git pull --ff-only`.
Use `make install-local` to install the current checkout without pulling. Existing
configuration, token, spool, pending data and compatible unit are preserved;
the executable is replaced atomically and the service restarted. The
installer does not install or modify the central server. It requires Linux,
systemd user services, Rust/Cargo, Make, OpenSSL and curl. The CLI and validator
are installed in `~/.local/bin` (add it to PATH if needed).
Run `visualis doctor` or `make doctor` to check the local installation.
Run `visualis --skill` to print the bundled skill,
`visualis spool` to discover the spool, and
`visualis validate FILES` to validate producer documents. Published JSON
files in definitions/ and pending/ automatically receive identity checks. Use
`visualis validate --check-layout FILES` to require spool paths in a
producer preflight.

Inspect the local queue with `visualis status` or
`visualis status EXPERIMENT_ID --max-age 60`. The command reports
pending file counts, local validation failures (including definitions), the
oldest pending file age in seconds based on modification time, and the number
of overdue files when a maximum age is specified. It returns nonzero for
rejected or overdue files and never mutates the spool. A valid pending file
can be awaiting delivery. Select a maximum age appropriate to the cadence
and collector interval. Use `visualis doctor` for source health.

`systemctl --user status visualis-source.service` and
`journalctl --user -u visualis-source.service -n 50` show service status and logs.

## Experiment resource telemetry

On Linux, visualis-source reads host CPU, load average, RAM, and available NVIDIA
utilization, used VRAM, temperature, board power and limit, graphics and memory
clocks, fan speed, PCIe generation and width, and optional PCIe RX/TX every
30 seconds. Set `VISUALIS_HOST_MONITOR_SECONDS=0` to
disable readings or set a different period (minimum five seconds). Linux CPU
utilization is the interval average from /proc/stat and starts with the second
reading. Load is the one-minute average from /proc/loadavg. Used RAM is MemTotal
minus MemAvailable. On Linux hosts, the source also reads pure-Rust hardware
telemetry directly from `/proc` and `/sys` (no external tools): per-CCD
utilization and effective frequency grouped dynamically by L3 cache domain
(`cache/index3`), L3 cache occupancy and total memory bandwidth from Linux
`resctrl` (`/sys/fs/resctrl/mon_data`, mounted persistently via
`make install-resctrl-mount`, or a mounted share such as `/mnt/resctrl`; override
with `VISUALIS_RESCTRL_DIR` / `--resctrl-dir`, accepting a `resctrl` root, a
`mon_groups/<name>` directory, or `mon_data` directly), CPU temperatures from `hwmon` (`k10temp`,
falling back to `zenpower` or `coretemp`), and CPU package/core power
(`PkgWatt`/`CorWatt`) from `powercap` RAPL when `energy_uj` is readable (run
`make install-rapl-udev` once on Linux hosts to grant group read access without
running the daemon as root).
Unavailable metrics are omitted silently. NVIDIA readings require `timeout` and `nvidia-smi`; they
use stable compact device IDs with collectors that support extended telemetry.
Model, CPU topology, RAM capacity and VRAM capacity are sent as sparse inventory
snapshots attached to the experiment. The readings
describe the whole host and concurrent experiments can share the same reading.

When serving a producer measurement, the source includes the newest retained
reading at or before its observed time, if it is at most one sampling period
old. The producer's file and definition are immutable. Old backlogs or reports
outside retained sensor history may have no readings. Source restarts reset
sensor history. The SQLite measurement stores source readings and experiment
datasets in a single payload. The live dashboard plots both on the experiment
timeline in **Host resources**, including power and clocks over time. Resource
records are saved when an experiment publishes a measurement.

Collectors that predate extended telemetry continue receiving the earlier
CPU, RAM, GPU utilization and used VRAM fields.

### Standalone host-telemetry sandbox

Stream host hardware telemetry directly into the spool without running an
external compute experiment:

```sh
visualis sandbox
visualis sandbox --secs 30 --interval-ms 1000
visualis sandbox --id thermal-check --title "Cooling check" --append
```

The default experiment ID is `sandbox-host`, grouped under session `sandbox`
(`Host Telemetry Sandbox`) so test runs appear in **Sessions** and can be
archived with one click. By default a restart clears only verified pending
sandbox samples. It preserves the immutable definition and all measurements
already collected by the server. Use `--append` to keep pending samples and
reuse the existing sandbox metadata. A reset refuses unexpected entries in
`pending/`. Both modes refuse other producers' definitions.

Use a fresh `--id` for a separate time axis or to change `--title`, `--session`
or `--session-title`. The duration set by `--secs` ends with a `completed`
sample. Without it, the sandbox streams until stopped. Ctrl-C and SIGTERM
end the stream with an `interrupted` sample.

### On-demand process-count test

Run this as the spool owner on the source host after building the release
workspace and updating the server and source:

```sh
VISUALIS_SPOOL=/path/to/source/spool tests/integration/test-visualis.sh
```

The script publishes three observations 30 seconds apart under a fresh
`test-process-states-…` ID with the dashboard title
`[TEST] Process states`. An optional positional argument changes the sample
count. It counts processes by the state column of `top`. One chart shows a
series for each of `R`, `S`, `D`, `Z`, `T`, and `I`, with other codes
counted in an additional series. Traced processes (`t`) count toward `T`.
It needs Linux procps, jq, coreutils and
the `visualis-protocol` validator. Set `VISUALIS_VALIDATOR` to override the release binary
path. The source and collector import it through their normal protocol.
