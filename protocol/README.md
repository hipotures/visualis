# Visualis protocol v1

The producer is language-independent. It publishes immutable JSON files; it never
contacts the collector and does not depend on a running source daemon. The source
daemon is a read-only HTTP transport except for acknowledged-file deletion.
The central server owns history and source configuration. Static publication
uses the same definitions, measurements and browser renderer.

## Spool

```text
<spool>/<experiment_id>/
  definitions/00000001.json
  definitions/00000002.json
  pending/<measurement_id>.json
```

Use UTF-8 JSON with unique object keys. Each definition or measurement is at
most 1 MiB, both on disk and when serialized for transport. Give temporary files
a suffix other than .json so the daemon cannot discover them prematurely.
Identifiers match ASCII letters, digits, hyphens and underscores (1–80 chars).
Experiment IDs and measurement IDs must be globally unique in their respective
scopes (UUIDs recommended). Never reuse an ID on restart. The directory ID must
equal the JSON experiment_id. Measurement filenames must use the exact
measurement_id followed by .json. Generate that ID once per sample. Definition
filenames use the JSON version as eight zero-padded decimal digits followed by
.json.
Publish each complete file through a unique temporary file in the same directory,
flush it, then atomic rename without replacing a published file. For power-loss
durability fsync the file before rename and fsync the containing directory after.
Do not append, rewrite, lock, or delete a published measurement. Do not remove
definitions while a run may still be discovered. The producer emits a measurement
at a useful cadence (typically 30 s), not on every hot-loop iteration.
One measurement file can contain multiple dataset rows, e.g. a histogram.
No dependency on a particular language, SDK, database, or daemon process.

## Definitions

A definition is one immutable, versioned JSON document: experiment identity,
title, typed dataset dimensions, widgets, ordered sections and panels.
The JSON Schemas under schemas/ specify wire shape; this document specifies
additional cross-reference and semantic constraints.

* Optional `session` metadata groups new experiments without rewriting archives:
  `{"id":"session-id","title":"ML Engine Evaluation","group_id":"group-id","group_title":"Incumbent screening"}`.
  IDs use the normal identifier rules; titles are nonblank and at most 256 UTF-8 bytes.
  Membership is immutable across definition versions. A missing session means
  unassigned; do not infer one from titles or dates. A group is scoped to its session.
  An optional `planned_trials` integer from 1 to 1000000 declares the total
  number of planned trials across the session, including all groups. It is
  immutable and should be identical in all definitions belonging to that
  session. The browser uses it as the fixed progress denominator; absent the
  field, it uses existing campaign plans or registered trials. The list still
  contains only observed experiments; an idle session is not necessarily finished.
* Optional `run` metadata declares execution expectations for any producer,
  without requiring campaign-specific snapshot datasets:
  `{"budget_s":7200,"cadence_s":5}`.
  At least one field must be present. Optional `work_id` is a stable identifier
  for the problem and objective. Both timing fields are finite positive JSON numbers.
  `budget_s` (at most 315,360,000 s) is the planned wall-time budget displayed
  alongside elapsed time with a progress bar, and `cadence_s` (at most 86,400 s)
  is the expected measurement interval used for live freshness indicators
  (delayed after `max(2*cadence, cadence+15s)`, stale after
  `max(4*cadence, cadence+45s)`). It is immutable across definition versions.
* Versions are positive, monotonically increasing integers. A measurement points
  to its exact definition version. Never replace a definition under the same
  version. A version change may alter layout without changing data.
* Dataset and dimension IDs are unique in their scope. The names
  `__proto__`, `prototype`, and `constructor` are reserved for these IDs. Dataset IDs and dimension
  semantics are immutable across versions; add new IDs if units, meaning, type,
  or history mode change. New dimensions require a new dataset ID in v1.
  Earlier compatible data remains available to a new layout.
* Rows are objects keyed by dimension ID. Every dimension must be present
  (nullable values use JSON null). No undeclared dimensions. All rows are
  validated before acknowledgment.
* Types: time (RFC 3339 UTC), integer (safe JSON integer), number (finite JSON
  number), string, boolean. Numeric bounds are inclusive; null means unknown/
  unbounded. Quantization, when present, is a positive step from origin (default
  zero); tolerate normal float round-off, never silently round data.
  Discrete vs continuous describes the mathematical domain, not an automatic
  interpolation rule. Exact large integers/decimals must use strings; publish
  a separate explicitly approximate numeric dimension for plotting if needed.
  Numeric dimensions accept display-only `precision` (0–15 digits after the
  decimal point) and `notation` (standard or scientific). Neither changes
  validation, stored data or scientific calculations.
* History mode append accumulates rows in timestamp/measurement order; snapshot
  replaces the dataset as a whole when present in a newer measurement, including
  an empty array. Omission is not deletion. Thus distributions, graphs and
  matrices need not accumulate obsolete states. The renderer uses the newest
  snapshot at the selected time cutoff. Order by UTC epoch millisecond,
  then by ASCII measurement ID for ties.
* A chart widget has dataset IDs in its datasets array. The renderer injects
  ECharts dataset objects in this order; series.datasetIndex and encode refer
  to their dimensions. No source data or dataset property inside option.
  ECharts 6.1.0 is the reference version. Native JSON options for the supported dataset-driven series (line, bar, scatter, heatmap, pie, boxplot, candlestick, effectScatter; multiple axes,
  step, log, visualMap, markLine, etc.) are used; no function strings, custom
  renderItem, HTML tooltips, arbitrary URLs or code. The platform owns theme,
  sizing, tooltip safety, zoom controls and responsive layout. Definitions
  are data, never executable code. Bind extra tooltip dimensions using
  series.encode.tooltip. Do not supply tooltip components, dataZoom, media,
  baseOption or options. Use field and reduce only on KPI widgets and option
  only on charts.
* KPI widgets select a dimension of a dataset and a reduction (last/min/max/sum).
  Table widgets display their dataset. Section and panel arrays define order;
  panel columns is the preferred desktop count, reduced responsively.
  Each widget is placed exactly once. A one-widget panel is a standalone chart.
* The platform validates cross-references, type/range/quantization constraints,
  compatibility, chart dataset bindings and supported ECharts options in addition
  to JSON Schema. Do not infer arbitrary units or clamp invalid data.

Check files offline from the workspace before enabling the source. These
commands reject ambiguous JSON, check references and semantics, and report
failure with nonzero exit status. Published JSON files under definitions or
pending are also checked against their experiment directory and filename.
Use `--check-layout` to require the spool layout for every input document.
For example, before starting a long run, publish a sample to an isolated spool
and run `visualis validate --check-layout "$run/definitions/00000001.json" "$run"/pending/*.json`.

```sh
cargo run --locked -p visualis-protocol -- protocol/examples/demo-tensor/{definition,measurement}.json
cargo run --locked -p visualis-protocol -- examples/demo-tensor/archive.json
```

## Source API (v1)

All routes other than health require a configured bearer token. Use private
networks or TLS for credentials; never expose this destructive ACK API publicly.
The central server is the sole consumer of a spool. Source configuration supplies
the spool path and listener; it is not embedded in experiment files.

| Method and path | Response |
| --- | --- |
| GET /health | 200 when source can access its spool |
| GET /api/v1/experiments | {experiments:[{id,versions:[1,2],has_pending:false}],rejected:0} |
| GET /api/v1/experiments/{id}/definitions/{version} | exact definition |
| GET /api/v1/experiments/{id}/measurements?limit=100 | {measurements:[...],rejected:0,next_after:null} |
| POST /api/v1/experiments/{id}/ack | request {ids:[...]}; response {acknowledged:[...]} |

Limit is 1–1000 candidate names per page, default 100. The response is at
most 16 MiB. The bundled daemon pages at 2 MiB. Continue with `?limit=100&after=<next_after>` whenever next_after
is non-null, **even on an empty page**. This is the last examined measurement
ID, exclusive, in ASCII order. It lives only for this sweep. Each subsequent
poll starts from the beginning, including any late publications. No file
index, persistent cursor or spool metadata is stored.

The source counts invalid names and unreadable, malformed, oversized or
identity-mismatched files in rejected, logs diagnostic details and leaves them
in place. It rejects symlinks, invalid identifiers and path traversal. A GET
never mutates the spool. Inventory reports rejected entries separately.
ACK is idempotent: already absent IDs are acknowledged as absent/removed.
Only exact requested IDs in that experiment's pending directory may be deleted.
A partial failure must not report failed deletions as successful. Return errors
and retry; unknown IDs are harmless because producers never reuse them.
For extended telemetry, the ACK request may include `inventory_ids`, a unique
subset of `ids` whose inventory snapshots the collector verified in committed
storage. Duplicate or unrelated inventory IDs invalidate the entire request
before deletion.

The source may include optional `resources` on a measurement it serves. This
contains `sampled_at` (UTC, no later than `observed_at`), host CPU and RAM
percentages, one-minute load average, used RAM in GiB, and a map of observed
NVIDIA devices with utilization percent and used VRAM in MiB. A collector
advertises extended support with `X-Visualis-Resource-Telemetry: 2` on the measurement
request. Such responses can additionally include temperature in °C, board
power and limit in W, graphics and memory clocks in MHz, fan speed in percent,
current PCIe generation and width, RX/TX in driver-reported MB/s, and a sparse
hardware inventory object. Extended GPU keys derived from NVIDIA UUIDs
are stable across index changes. The inventory includes CPU model, physical
cores, logical CPUs, RAM capacity in GiB, and GPU models and VRAM capacity in
MiB. Sources can resend inventory after a restart or if delivery needs to be
retried. Windowed archives carry the inventory predecessor alongside
the other snapshots. Collectors that send `X-Visualis-Host-Hw-Telemetry: 1` additionally
receive optional per-CCD utilization (`ccd_util_pct`), per-CCD effective
frequency (`ccd_freq_mhz`), CPU temperatures (`cpu_temp_c`), CPU package/core
power (`pkg_watt`, `cor_watt`), and `inventory.l3_domains` metadata when
available. Collectors sending `X-Visualis-Host-Hw-Telemetry: 2` also receive
optional Linux `resctrl` L3 cache occupancy (`ccd_l3_used_mib`) and total
memory bandwidth (`ccd_mbm_mb_s`) when `/sys/fs/resctrl/mon_data` is mounted.
Missing readings are null or omitted as allowed by the schema. Producers do not need to
declare resource datasets or widgets. The bundled source takes these readings
from bounded in-memory history and never rewrites the producer's file.

## Collector transaction

Poll registered source URLs independently. Discover definitions first; validate
and persist them. Download bounded batches; validate against the exact definition.
Recheck every version even for a known source. If a version conflicts or is
unavailable, retain its measurements while importing other verified versions.
Validate each measurement independently. Never acknowledge a rejected item.
Commit definitions and measurements to SQLite with UNIQUE(experiment_id,
measurement_id). Retried identical producer payloads are successful. A reused
ID with different producer content is an error that prevents ACK. Source
resource readings are retained from the first successful commit.
Send ACK for committed IDs only after durable SQLite commit
(WAL + synchronous=FULL on local storage). If ACK
is lost, repeat it after deduplication. No source-side deletion before commit.
This is at-least-once delivery with idempotent storage, not exactly-once
transport. Invalid data is retained at the source, surfaced as an error.
Disconnecting a source stops polling but preserves its archive and definitions.
Source URL, credentials and polling state are private runtime configuration.
An offline source is not proof of experiment completion.

## Continuing a dashboard

Each run keeps a unique experiment ID and its own raw archive. A continuation
adds a top-level definition field such as
`"continuation":{"from":"previous-id","elapsed":["wall"]}`. The server validates
the entire ancestry before accepting a link. The browser lists just the latest
run of a linear history in its session, experiment list and dashboard selector.
An explicit fork has its own entry. Names are display labels.

The CLI prints a fresh ID and publishes definition version 1. The producer
writes its own measurements under that ID. A template is a definition JSON
file. Its experiment ID, version and any previous link are replaced.

```sh
x=$(visualis start definition.json --budget-s 120 --work-id problem-A)
# Run the producer under "$x" and publish its terminal measurement.
y=$(visualis start definition.json --budget-s 120 --work-id problem-A --resume "$x")
# Once Y finishes, select the last matching local run automatically.
z=$(visualis start definition.json --budget-s 120 --work-id problem-A --resume)
```

For a producer that already assigned Y, use `visualis link Y --resume X`.
This publishes a new immutable definition version in Y, leaving the original
samples and definitions in place. Coordinate subsequent definition changes
with the producer. Keep the link unchanged in every later version.

* **Session lock.** The entire `session` object must exist and match exactly
  across the history, including group, titles and planned trial count.
  `start --resume X` inherits X's session if the template omits it.
  A conflicting session, including on an existing Y, is rejected.
* **Identity.** Choose a stable `run.work_id` that identifies the input and
  objective. Bare `--resume` requires this key and a session, and uses the
  newest earlier matching local definition by first-version file modification
  time. A tie requires an explicit ID. Use explicit IDs after copying a spool
  or when selecting a branch. Explicit IDs also work for legacy runs when
  both sides lack a work key. Ancestor definitions must be present locally.
* **Timing.** The predecessor needs a terminal measurement (`completed`,
  `interrupted` or `failed`). The server rejects cycles, overlapping runs and
  new definitions for a predecessor that already has a successor. During
  catch-up a child may need a later collection cycle, after its predecessor
  has arrived. Delayed pages inside a sealed interval remain valid. Delete
  descendants first when removing an individual archive.
* **Progress.** Declare only the new segment's budget. Two budgets of 120 s
  give a 240 s view. After 120 s of X and 30 s of Y the meter reads 150/240 s.
  Pauses between runs do not consume progress. Missing budgets leave the
  cumulative denominator unknown. The session counts the chain once.
* **Charts.** Declare run-local clocks with `--elapsed FIELD` (repeatable),
  type `number` or `integer`, unit `s`. By default the CLI recognizes `wall`
  and `elapsed_s` in seconds and inherits prior clock names when present.
  Clocks must measure the same duration. Include a final clock reading in
  the last sample. The live view offsets them by each preceding run's largest
  clock reading, falling back to its observation span. UTC timestamps retain
  real dates. Producers publish cumulative work counters and best-so-far
  values themselves. Visualis leaves rates and other values unchanged.
* **Layout and links.** `#dashboard/X` shows X alone, `#dashboard/Y` shows X
  through Y with Y's layout. History changes the cutoff. The permalink pins
  it even while new runs arrive. Widget layout may change. Reused dataset
  IDs require identical declarations across all versions of the current run
  and all ancestors, including layouts published before the link.
  Use a fresh ID when semantics change. Single-run downloads remain raw.
  The combined live window retains the usual 10,000 measurement and 16 MiB
  limits. Use a smaller range for larger histories.

The producer is responsible for loading and validating its checkpoint before
declaring a continuation. Visualis connects observations and cannot restore
solver state or establish checkpoint equivalence. Upgrade the central server
and local tools before using these fields.

## Static archives and browser contract

Archive JSON contains protocol_version, experiment_id, definitions and measurements
as defined by schemas/archive.schema.json. The same object is served by
GET /api/v1/archives/{experiment_id} in a live deployment (optional since_ms and before_ms inclusive UTC epoch-millisecond bounds,
limit 1–10000). A window includes the original predecessor measurement for
each snapshot dataset when available; the renderer omits predecessor append
rows. An unwindowed request is the complete archive, subject to explicit
response limits. With `latest_snapshots=true`, the server returns the original
measurements that own each latest snapshot at the cutoff and all measurements
with active append datasets in the window. Older snapshot-only documents are
available in the full export. The X-Visualis-Cursor header identifies the latest SQLite arrival in
the read snapshot. Supply its value as after_seq on the next request for new
arrivals, including late observations. Merge by ID and re-sort by observation
time. Reset the cursor and request a full window when broadening the interval.
Definitions are always returned. GET /api/v1/exports/{experiment_id} streams
the entire archive from a consistent read transaction. Discard interrupted or
invalid JSON downloads. Never silently truncate an export. Browser renderer receives the
archive and chooses the latest definition; historic compatible datasets are
collected across versions. Static archives can be exported explicitly, reviewed,
redacted, and published on Pages. Never publish source URLs, tokens, private
metadata, raw logs or private measurements automatically.

## Boundaries

v1 covers finite numeric/categorical/time data, grouped panels, charts, KPI and
tables. Existing bespoke canvas/SVG mathematical figures stay independent.
No message broker, websockets, Python, custom chart DSL, or runtime JS supplied
by the producer. JSON Schemas do not alone guarantee semantic validity.
The fixtures in examples/ are synthetic and normative examples of shape, not
scientific findings. The implementation and deployment status is recorded in
../crates/README.md and ../.homestack/README.md.
