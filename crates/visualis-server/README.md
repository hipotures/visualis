# visualis-server

Central Rust application using the Laravel Rust 0.2 application bootstrap,
Axum 0.8 API routes, Tokio, SQLx SQLite WAL and the same browser renderer as
the public demo. Build with cargo build --release -p visualis-server.
Configure VISUALIS_DATA_DIR, VISUALIS_BIND, HOMESTACK_HEARTBEAT_SECONDS (default 60).
The data directory is private and stores source settings, credentials,
definitions and measurements. SQLite WAL uses synchronous FULL before ACK.
Do not place its database on a network filesystem. Back up using SQLite's
backup mechanism rather than copying a live database.

The browser manages source registration, editing, disable/enable and removal; removing
a source preserves history. The central server has no application login or
API access key. Restrict its listener to the trusted LAN and use authenticated
Pangolin for Internet access. Never expose the HTTP port directly to the Internet.
No source credentials are sent back to the browser. Downloading an archive
is explicit; never publish without review.

For a local test start `target/release/visualis-server` and open http://127.0.0.1:8080/.
Register the source origin and its separate transport bearer token.
Use a trusted private network or TLS termination, and protect the data
directory and backups like credentials. Source URLs must be HTTP(S) origins.
Changing an origin requires supplying a new token. Up to 64 sources are
supported. Rejected files and failed connections appear in the source
summary. Use the source and collector logs for individual file diagnostics.

The viewer polls every five seconds while visible and checks again when the tab
becomes visible. The collector defaults to ten seconds and is configured only
in the server Settings dialog (1–3600 s, persisted in SQLite). The dashboard
selector and the default experiment archive show the most recent observation
first. A resumed experiment moves up with its new measurements and keeps its
original first observation. The browser remembers manual archive sorting
independently of the selector. A change in position keeps the open dashboard
selected. Follow new (enabled by default, stored in the browser) selects newly
discovered running experiments while the dashboard is open. Turn it off to
inspect archives without automatic selection. First observation is the earliest
recorded producer timestamp.
The dashboard uses a compact freshness indicator and elapsed timer with an optional budget meter. Exact first/last observation timestamps remain in the archive and in the sample-count tooltip. Any producer can declare optional immutable `run` metadata (`budget_s` and/or `cadence_s`) in its definition. With `cadence_s`, running data is fresh through `max(2*cadence, cadence+15s)`, delayed through `max(4*cadence, cadence+45s)`, and stale thereafter (preserving 60 s / 120 s for 30 s producers while leaving headroom for default 10 s polling). Legacy ATS/trial-aware producers without `run.cadence_s` default to a 30-second cadence. Stale data is not a process failure. Terminal experiments do not accumulate freshness alerts; unknown producer cadences receive a neutral age indicator. The budget meter uses `run.budget_s` (falling back to reported `summary.wall_s` / `trial-identity.budget_s` for legacy single-policy trials). Follow is an accessible pressed icon button. The global time-window selector is in the live topbar and persists in browser storage. Archive downloads are available per experiment in the archive action column. The experiment selector uses compact titles and status symbols with theme colors (native option color support varies by browser). The selected experiment description and any shortened original title are available beneath the controls in a collapsible disclosure, closed by default with a remembered preference. Archive rows stay compact; full descriptions are searchable and available on hover or in the dashboard. The Tensor column uses explicit identity metadata or a legacy named case, never rank-based inference. Dashboard actions use accessible icon buttons. Displayed timestamps use the configured time zone without a repeated offset; archive and dashboard timestamp tooltips retain the offset to disambiguate daylight-saving transitions. Legacy archived definitions remain immutable; search includes descriptions and original titles. Data tables use content-sized columns, aligned numeric headers and horizontal scrolling when necessary. Each logical table remembers its expanded/collapsed state in browser storage across experiment changes, refreshes and reloads. Unrelated tables retain independent preferences.
For other producers without `run.cadence_s`, the existing 90-second selector warning remains; recent sample ages are neutral when cadence is unknown. When a running report becomes stale (after the cadence-derived stale limit, 120 seconds for legacy 30-second producers, or 90 seconds when unknown), the elapsed timer freezes at the last observation or reported trial duration, and the header displays "No recent data" rather than an ever-increasing age. Exact age remains available in the tooltip. A new measurement resumes the live timer. A freshness warning does not fabricate a terminal status or prove process liveness. Each build publishes a fingerprint of its embedded UI assets.
When the experiments endpoint reports a different fingerprint, the viewer
reloads automatically and restores the experiment and window. Reload waits
while the source editor is open. Pages loaded before this mechanism was
introduced need one initial navigation to receive it.

### Searching and tagging records

The Sessions and Experiments lists combine search, status and tag filters
before sorting and pagination. All words must match, in any order and
regardless of case. Search includes original names, IDs, descriptions,
session groups, work IDs, tensors and policies across linked runs. Searching
sessions also checks their member experiments. The detail panel and session
export always cover the entire selected session.

Use **+ Tag** or **+** in a row to manage its tags. Click a tag to filter
the list, or type `tag:gpu` to match that exact label. Combine terms such as
`tag:gpu tag:review sw4`. Session tags also appear on their experiments.
Edit inherited labels on the Sessions page. A continuation shows the tags
of all its runs. New labels apply to the latest run. Clear filters resets
one list. Expand a panel to work with the same filters in a larger view.

The server stores labels in SQLite separately from producer data. They are
shared by operators and excluded from raw archives and session exports.
The experiments response supplies `tags` for the individual run and
`session_tags` for its session. PUT or DELETE a single tag at
`/api/v1/experiments/{id}/tags/{tag}` or `/api/v1/sessions/{id}/tags/{tag}`.
Both operations are idempotent and return the updated direct tags. Labels
use 1–32 ASCII letters, digits, underscores or hyphens and are stored in
lowercase. Deleting the final member also removes its session's labels.

### Sessions and comparisons

Sessions are optional producer-supplied, immutable metadata. The Sessions
page groups received experiments. A [continuation](../../protocol/README.md#continuing-a-dashboard)
uses the same session and keeps a separate raw archive. Both lists show one
entry per branch tip. Use History to select an earlier dashboard and Permalink
to pin the selected endpoint. The experiments API still returns every run,
including each validated link. Unassigned experiments have a blank session.
ATS rank snapshots appear
in the archive and in an algorithm-by-tensor comparison for each group.
The comparison lists separate observed trials rather than hiding repeats
or combining unlike starts. ATS plan-progress snapshots supply a frozen total
and each dashboard's allocated slot range. An optional session-level
`planned_trials` count fixes the progress denominator even when the producer
launches trials individually. The completed count merges unique completed
ranges across each registered plan and counts completed unplanned experiments.
Without a declared session total, the existing registered-plan or observed-trial
counter is used. Unregistered
slots count toward the denominator, but are not fabricated as dashboard rows.
Legacy unplanned dashboards remain separate. The dashboard time meter shows
minimum-budget progress until the minimum, then reported stagnation progress
for adaptive/plateau trials, with the controller reason and optional ML
probability. A full minimum meter is not a prediction of campaign completion. Refresh catalog makes a manual credential-free request to
the fixed public RaD catalog endpoint; a failure retains the previous
in-page snapshot. Historical reference ranks come only from the producer's
pinned catalog snapshot; missing historical ranks remain unknown.
Rank labels distinguish matching, exceeding or beating the pinned ZT rank,
not merely reducing the initial rank. Green indicates a rank below the
pinned ZT reference, not confirmation of publication or a new live record.
The dashboard header uses the short label Rank for the latest reported lowest verified rank alongside
start, target and pinned catalog ranks; no best rank is fabricated before
an observation. The rank header is omitted for unrelated or incomparable trials. Session and group identity, experiment name and structured key settings are displayed separately. Session cells show compact signed differences to the pinned ZT rank, with full explanations in accessible button labels and tooltips; long comparison labels do not determine column width. Tensor columns use theme-aware alternating backgrounds and vertical separators across headers, reference rows, and results; numeric values and result links align to the right. The desktop rank overview distributes six metrics across the available width, with run status and progress alongside the experiment title; narrow screens retain the compact stacked layout. Archive rows separate verified result, target and signed reference delta. The current ATS adapter compares only against the pinned ZT rank, not an overall record from another ring. Missing references are unknown.

The Sessions page has an Export summary action. GET /api/v1/session-exports/{id}
returns one JSON document from a consistent database read snapshot, including
session membership, statuses, first/last observations, dataset definitions,
all append batches (e.g. rank trajectories), and the latest snapshot per
dataset (e.g. identity, pinned references, results and model diagnostics).
Each experiment uses the latest title and definition version. Its
`dataset_definitions` list includes the latest layout's datasets first,
followed by any retired datasets from older versions. Each ID appears once.
An empty snapshot clears the previous rows even after a layout change.
The export excludes host resource series, earlier replacement snapshots,
local witness files and unpublished/unregistered jobs. It covers received
telemetry only, and is suitable for analysis rather than independent proof
verification. It works for existing session-aware archives. A single export
at a time is limited to 1000 registered experiments, 64 MiB input (including
all definition versions) and 16 MiB
output; an oversized request fails explicitly rather than silently truncating
data. For raw per-experiment history use the existing archive download.

The six-hour window follows
the latest observation. The SQLite arrival cursor includes out-of-order
deliveries. The live viewer keeps append events and the latest snapshot per
dataset. Older snapshot versions remain in the full archive.
A window accepts 10,000 event measurements plus snapshot owners
within a 16 MiB response. Four windows and four collector pages may be in
flight. Choose a narrower interval for dense measurements. Download archive
uses a separate streaming endpoint even when the window is too large.
One export at a time holds a consistent read transaction for up to ten
minutes. Provide WAL growth headroom while exporting. Browser downloads use
a Blob. For very large exports use an HTTP client on the trusted network that writes
to a temporary file and checks successful completion before renaming it.

On first startup with an older database, a transaction rebuilds the
measurement table with stable arrival IDs, counts and snapshot indexes.
Back up beforehand and allow temporary space for a second copy and WAL.
Runtime settings come from the service environment. The database persists
source settings and history. Reusing the same mounted home keeps both.

### Maintenance

Enable Maintenance in Settings to expose archive deletion and database size controls.
The displayed experiment sizes are UTF-8 bytes of stored measurement and definition
payloads, refreshed on demand. Session sizes sum their experiment sizes.
Deleting an experiment or session removes its archived definitions, measurements,
history and snapshots in one transaction. Deleted experiment IDs are retained
in a small exclusion table so retained source definitions and in-flight collection
cannot restore them. Pending source files for deleted IDs remain on the source.
VACUUM rebuilds the SQLite database and attempts to truncate the WAL, reporting
database page bytes before and after the operation. Collection may wait for the
write lock. The operation requires temporary disk space on the persistent volume.

Archive and unarchive actions preserve all collected data and producer status.
Archived experiments are excluded from the dashboard selector and automatic
following, but remain listed in Sessions and Experiments and can be opened for
preview directly from their Actions without unarchiving. Sessions and Experiments use searchable, paginated tables with page sizes fitted to the viewport.
