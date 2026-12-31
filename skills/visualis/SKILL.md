---
name: visualis
version: "2026-12-31.1 (ef0ba4e5)"
description: Instrument scientific or engineering experiments for Visualis using immutable versioned JSON definitions, ECharts options, and atomic per-measurement files. Use when asked to add live telemetry or publish a static experiment dashboard.
---

# Visualis

Read the canonical [protocol](../../protocol/README.md), its
[schemas](../../protocol/schemas/) and the three [examples](../../protocol/examples/).
The compute-host installer also places these exact versioned files in
`~/.local/share/visualis/protocol/`. Use them when working from an
installed skill. If unavailable, obtain them from
https://github.com/hipotures/visualis before implementation.
Do not guess a protocol or invent fields.

## Workflow

1. Understand the experiment, its objective, baseline, meaningful progress and
   diagnostics. Choose useful measurements; avoid vanity metrics. Preserve the
   original experiment, correctness checks and scientific evidence.
2. Determine the producer's existing language and hot path. Instrument there
   without adding another dashboard, runtime framework, database or HTTP client.
   Use native file and JSON facilities in the existing language. Do not introduce
   Python into a non-Python project. Keep the cost out of critical loops.
3. Generate an experiment ID and version 1 definition. Choose stable dataset and
   dimension IDs, exact units, types, domains, bounds and quantization when known.
   Do not invent bounds. Use exact strings plus an explicitly approximate view
   dimension for large integers/high precision values. Decide append vs snapshot.
   Set optional immutable `run` metadata when known (e.g.
   `"run": {"budget_s": 7200, "cadence_s": 5}`) so the central dashboard can
   display the wall-time budget/progress bar and live freshness status for any
   producer without relying on legacy `trial-identity`/`summary` datasets.
4. Define panels and widgets in the definition. Use standard ECharts 6.1.0
   option JSON, not a bespoke visualization language. Map every series with
   datasetIndex and encode. Use independent axes for unlike units, proper
   ranges, log axes only for positive values, step only for state-like metrics,
   and null gaps rather than fabricated zeroes. Layout expresses grouping and
   preferred column counts; Visualis owns CSS, colors and responsiveness.
   No HTML, inline scripts, custom renderItem, remote images, or formatter code.
5. Publish the immutable definition before any measurement referring to it.
   Emit one immutable JSON file per measurement, typically every 30 seconds.
   Use atomic same-directory temporary file + rename, flush and sync as required
   by the protocol. Preserve IDs across retries; use fresh IDs across runs.
   Never append or update an existing measurement, call ACK, or delete pending
   files. Source daemon handles delivery; the producer never needs networking.
6. Emit terminal status in a final measurement on normal completion/failure
   when possible. A killed process may leave no final measurement; do not
   fabricate one. Version the definition when adding widgets/datasets; preserve
   existing dataset semantics. Validate every generated file against the
   protocol and check the static viewer with a small deterministic fixture.
7. For integration, use an operator-configured spool root, not a hardcoded home
   path. Run source and central services separately. Report emitted file paths,
   representative definitions, units, cadence, overhead, tests and remaining
   limitations. Follow the repository's commit/push workflow.

## Continue an existing dashboard

Use a fresh experiment ID per run. Only link after confirming the producer
resumes the same work from the intended checkpoint. Preserve the entire
`session` object, including group and planned count, and `run.work_id`.
Set `run.budget_s` to the new segment's budget. Use
`visualis start definition.json --resume PREVIOUS_ID --budget-s 120` or
`visualis link CURRENT_ID --resume PREVIOUS_ID` for a producer that already
published a definition. Omitting the predecessor ID selects the newest
earlier local run with the same session and stable work ID. Use an explicit
ID for legacy runs or branches. A name match alone is insufficient.

The wire field is `"continuation":{"from":"previous-id","elapsed":["wall"]}`.
Keep clock fields local to the run, numeric and in seconds. Publish a terminal
measurement with a final clock reading. Retain the same link on later definition
versions and preserve shared dataset semantics. See the protocol section
“Continuing a dashboard” for timing, layouts, links and rejection rules.

## What not to build

Do not build a dedicated dashboard, use JSONL offsets/locks, install Trackio,
introduce Vega-Lite, add a bespoke server to the experiment, change the existing
solver architecture just for telemetry, or auto-publish private data.

## Acceptance

- Definition and measurement examples satisfy schema and semantic constraints.
- UI uses meaningful axes, grouping and units, including discrete/log cases.
- A stopped collector does not stop computation; files remain pending.
- A restart creates no reused measurement IDs or rewritten definitions.
- Existing correctness checks still pass; telemetry overhead is measured.
- No secrets or private source addresses in published definitions.

## From a solver to a definition

Start with the exact question, unit, sampling population and success condition.
For example, measure the best *verified* objective separately from candidates
explored, rejection reasons and a rate per elapsed second. Record configuration
and seed in a small snapshot table. Distinguish cumulative work from rates and
wall time from CPU time. Explain denominators and window sizes in widget titles
or descriptions. Emit null when a sample is unavailable or a denominator is
zero and declare that dimension nullable. A blank sample between intervals
makes an outage visible in a line. Keep raw scientific evidence independently.

When a metric attributes work to earlier time buckets only after jobs finish,
its newest buckets may still be missing work from in-flight jobs. Publish
those buckets as null until the producer can settle them, using a long enough
lookback to account for late completions. Recompute the unsettled tail with
snapshot measurements. Keep directly measured live signals in separate series
and describe the lag on the chart.

Copy the nearest complete definition from the examples. Assign a unique
experiment ID per independent run or target. Keep the same ID when resuming
that run. For each dataset specify the following.

- Use append mode for independent observations, including timestamped events.
  Always include a UTC time dimension for time plots. The measurement's
  observed_at orders samples but does not inject a row dimension.
- Use snapshot mode for the full latest set of bins, branches, features or
  islands. Omitting that dataset retains it. Sending an empty array clears it.
- A row has exactly one value per dimension. Use integer through ±9007199254740991,
  number for finite approximate values, string for exact decimals or unbounded
  integers. Include explicit labels and units. For a quantity recorded in
  multiples of 0.05, declare quantization 0.05 and the actual origin. Precision
  changes only displayed digits. Use scientific notation for small residuals.
- On resume, compare the definition with the existing version. Reuse an identical
  one. For a layout or series change publish the next numbered definition first,
  then point new measurements at that version. Use new dataset IDs for changed
  dimensions, even for an added column. Retain all earlier definitions.

A widget references one or more datasets in a fixed order. Bind each native
ECharts series with encode by dimension ID and datasetIndex (zero by default).
Use a category axis for ordered bins and supply them sorted. Use a value axis
with minInterval 1 for integer ticks, a positive log domain for magnitudes,
step end for held state, and markLine on the series bound to the relevant axis
for a fixed target. Add yAxisIndex and an explicit right position for independent
units, then an offset for a third axis. Use encode.tooltip for extra fields.
For a changing target or baseline emit another dataset and series. Never
rewrite a definition per sample. For an event stream use an append table
or a sparse scatter series, keeping event labels in tooltip dimensions.

Group related widgets in a panel with columns 1–4, place a standalone chart
alone and order the panels inside a section. Reference every widget exactly
once. Keep titles short and axis names distinct. Put the objective, bottleneck
and latest status before drill-down diagnostics. Use latest-value KPI widgets
for counters. Sum only additive interval amounts. Reductions apply to the
viewed rows, so publish lifetime totals explicitly.

## Integration and verification

At a checkpoint, copy counters cheaply after correctness checks, then release
solver resources before writing. Use elapsed monotonic time for rate calculations
and cadence. Use actual UTC observations for timestamps, including the final
status. Keep file generation off the hot path. Bound queued work and report
backpressure and disk failures. Benchmark the same representative input with
telemetry enabled and disabled, comparing solver results, elapsed time, bytes
and peak pending file count. Monitor free spool space through long outages.

Use a trusted private spool and a non-JSON temporary suffix. Validate against
the exact version before publication. Use a no-replace rename primitive such
as Linux renameat2 with RENAME_NOREPLACE, sync file and directory, and treat
collisions as errors. Use a fresh UUID per sample, including after restarts.
Preserve the exact ID and payload if retrying a failed publication. A successful
rename transfers ownership to the source even if the file disappears immediately.
Keep each document within 1 MiB. Never split one snapshot across measurements.

Run this example on Linux from the Visualis workspace with jq and
coreutils. It uses synthetic checkpoint times, a fresh experiment and an empty
spool. The [complete publisher](publish-example.sh) validates each file, builds
the directory tree and exercises the same publication sequence as a producer.
Port that sequence into the experiment's language.

```bash
set -euo pipefail
cargo build --locked -p visualis-protocol -p visualis-source
sandbox=$(mktemp -d)
export VISUALIS_SPOOL="$sandbox/spool"
mkdir "$VISUALIS_SPOOL"
run=$(bash skills/visualis/publish-example.sh)
target/debug/visualis-protocol --check-layout "$run/definitions/00000001.json" "$run"/pending/*.json
jq -s '{protocol_version:1,experiment_id:.[0].experiment_id,
        definitions:[.[0]],measurements:.[1:]}' \
  "$run/definitions/00000001.json" "$run"/pending/*.json > "$sandbox/archive.json"
target/debug/visualis-protocol "$sandbox/archive.json"
node tests/renderer/check-renderer.mjs
```

For a private preview run `bash scripts/demo.sh "$site"` with site set to a fresh
temporary directory. Use jq to replace the archives array in its demo.json with
the synthetic archive in a one-element array. Serve only that directory on
loopback. Open the root in Light, Dark and Coffee at desktop and phone widths.
Inspect real values against the fixture, including gaps, precise strings,
tooltips, zoom, labels and table scrolling.

For an installed source, run `visualis doctor` and
`visualis spool` to discover its health and configured spool.
Use `visualis validate FILES` to validate definitions and measurements.
To test or stream standalone host hardware telemetry without running a compute
experiment, use `visualis sandbox` (for example
`visualis sandbox --secs 30 --interval-ms 1000`; default experiment ID
`sandbox-host` grouped under session `sandbox` so runs appear in **Sessions**
for one-click archiving, resetting on startup unless `--append` is passed). On
Linux hosts, `visualis-source`
automatically attaches optional host telemetry in **Host resources** — global
CPU/RAM/load, NVIDIA GPUs, dynamic L3/CCD utilization and effective frequency,
Linux `resctrl` L3 cache occupancy and memory bandwidth (when mounted via
`make install-resctrl-mount`),
`hwmon` CPU temperatures (`k10temp`/`zenpower`/`coretemp`), and `powercap` RAPL
CPU power (`PkgWatt`/`CorWatt`, enabled without root via
`make install-rapl-udev`). Producers do not need to declare or duplicate these
hardware datasets.
Otherwise obtain VISUALIS_SPOOL and producer write permissions from the operator.

Published JSON files in definitions/ and pending/ are checked against their
experiment directory and filename. Before submitting a long run, exercise the
actual producer in a short isolated spool test with at least one measurement.
Run `visualis validate --check-layout` on the generated definition and
all generated pending files, or verify successful delivery of the sample after
one collector cycle (central receipt, empty pending and no new rejection in
the visualis-source journal for that experiment).
Generate one measurement ID per sample and reuse it for both the JSON field and
filename. A successful atomic rename alone does not establish delivery.
On A2 nodes, follow the a2 skill to associate the experiment with the current
A2_RUN_ID so rejection alerts reach the corresponding run.
Inspect the live queue with `visualis status EXPERIMENT_ID` and pass
`--max-age SECONDS` to fail on overdue files (for example 60 for a 30-second
cadence with sufficiently frequent collection). The command reports local
validation failures and queue age without modifying files.
Publish beneath that root. The daemon discovers new
experiment directories automatically. Never start a second consumer. For a
new isolated test daemon use the existing visualis-source executable with VISUALIS_SPOOL,
VISUALIS_SOURCE_BIND (default 127.0.0.1:8790) and a private VISUALIS_SOURCE_TOKEN
(32–256 printable non-space ASCII characters, e.g. generated by openssl rand
-hex 32). Use a protected service environment. Register the reachable base URL
and matching token once in the central Sources form. Keep tokens out of
experiment processes, definitions, shell history, URLs and logs. Verify source
health, central sample counts, empty pending after successful delivery, and
that a malformed sample is reported and retained while a valid neighbor arrives.
Use the isolated repository smoke and recovery scripts for destructive tests.

See [reference coverage](references.md) for mappings from both research
dashboards to these same files and widgets.
