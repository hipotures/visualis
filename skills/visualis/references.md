# Reference dashboard recipes

The research applications ingest domain-specific streams and compute derived
metrics in Rust and SQLite. A Visualis producer can compute the same
quantities at checkpoints. Keep the plotting layer generic. Publish one
experiment per run and target. Give concurrent comparison runs separate
datasets on a common elapsed-time origin, with original timestamps retained
in extra dimensions. Never imply that unrelated clocks were simultaneous.

These mappings describe chart requirements inspected in frontier-dash and
cwc-dash. The fixtures exercise the primitives with synthetic data. They
are not replays of the original runs or tests of the research calculations.

## Frontier

| Reference view | Producer and native ECharts binding |
| --- | --- |
| Frontier and tree health | Pending area, solved per hour and cumulative CPU hours on the first right axis, effective branching factor on the offset right axis with markLine at 1. Add dotted aligned baseline series. See demo-tensor dual. |
| CPU pipeline | Per-stage core-equivalent areas sharing stack, effective parallelism line, solve and verify tokens and load on a second axis. Split CPU-seconds across overlapping intervals before dividing by bucket duration. |
| Explore speedup and solver throughput | A line per arm. Compute paired CPU deltas versus anchor and rolling conflicts per CPU-second over the declared leaf window. Include wins, totals and mean log ratio in encode.tooltip. |
| ML accuracy, routing and refit calibration | Rolling actual/predicted median and hit percentages, stacked shares with explore CPU on the right, and validation score lines with fit-time bars. Use fixed reference markLine entries on the bound series. |
| Leaf CPU quantiles | Compute p50, p90, p99 over the last 50 leaves. Give each a named line on a common axis. Keep missing initial windows nullable. |
| Branch progress, proof size, recursion depth and recubes | Snapshot grouped or stacked bars with CPU hours, compression ratio or mean CPU seconds on a separate axis. Use a category per branch, arm, level or width. See demo-tensor branches. |
| Top features | Snapshot sorted horizontal bars with inverse category yAxis and numeric xAxis. Limit to meaningful top features or present the full ranking as a table. |
| Memory, processes, load and disk | Host and process time series using independent axes, units, explicit capacity thresholds and nullable samples. Use separate panels for unlike resources. |

## Constant weight codes

| Reference view | Producer and native ECharts binding |
| --- | --- |
| Best feasible size and cohort energy or unique states | Step line for best M, second axis for energy or counts, seed markLine and optional elapsed-time baseline. See demo-cwc best_plot. |
| GF(2) hull escape and drift | Lines for out-of-hull words, core and total drift, independent axis for non-mod-4 pairs. |
| GPU busy and kernel split, BBMC latency and safety | Percentage lines with thresholds, independent millisecond series for phases and p50/p95. Distinguish host gap from compute time. |
| Policy yield and share | Grouped snapshot bars, ordered category labels, percentages by policy. |
| Population quantiles | Append energy or drift min, p10, median and p90 plus median stall on the right axis. |
| Calibration, features, routing, shadow gate and audits | Score lines with MAE on the right, sorted feature bars, per-cohort shares with acceptance and temperature scale, audit and injection counts with refits on the right. Emit gate state as a KPI. |
| GPU and host | Independent host dataset with utilization, temperature, memory and power, thermal target, CPU and RSS. Keep sampling overhead separate from solver timing. |
| Funnel and island distribution | Horizontal bars and three scatter datasets for normal, reheated and injected samples. Use log temperature when positive or linear stall otherwise. Bind island and regime metadata via encode.tooltip. See demo-cwc funnel and scatter. |
| Distance spectrum | Group seed bars beside a stack of disjoint mod-4 and other bins from the best solution. Verify counts sum to M(M−1)/2 for unordered distinct pairs. |
| Milestones and provenance | Append event table and a separate snapshot table for run metadata, seed and reproducibility hashes. Exclude private paths. |

If arms or cohorts change, use new immutable definition versions to bind added
series. For stable groups use a separate append dataset per group, allowing
independent timestamps. Materialize missing intervals as nulls for line gaps.
Use the inference benchmark for an alternative matrix view with an encoded
heatmap value dimension and horizontal visualMap.
