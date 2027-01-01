# Public dashboard replay

[Open Visualis](https://hipotures.github.io/visualis/). The dashboard starts with
the SW4 run that reached rank 33 in 45.438 seconds. Select **All** to see a
complete trial. A short time window can contain a long stretch without a gain.

Run `bash scripts/demo.sh` from the repository root with jq installed. Serve
the generated `_site/` directory on localhost or HTTPS. Service workers require
a secure context. Run `node tests/renderer/check-demo.mjs` to check the staged site.

Pages uses the server's HTML, JavaScript, styles and renderer. The staging
script replaces the entry module in the published HTML. The demo registers a
service worker before importing the unchanged live application. The worker
answers read requests under this deployment's relative API prefix from a
single static JSON file. The initial addresses shown in Sources
are fictional. They are never contacted. There is no live database or collector.

Try adding, editing, disabling or removing sources. Use a dummy token of 32–256
characters. The demo replaces the token before the app constructs the request.
The worker never connects to entered URLs. Changes last only in worker memory
for this tab and reset on reload or worker shutdown. Archives remain read-only.

The demo includes example tags. Try `tag:sw4` in Sessions or
`tag:gpu 5x5x5` in Experiments. Click a tag to filter by it, or use the
plus button in a row to add and remove tags. Changes stay in the current
tab and reset with the other demo edits.

## Data

The three sessions group 15 completed searches from
[the public experiment archive](https://github.com/hipotures/rad/tree/5a3d92be6f1665fc99e8a12d52c10f9df78880a7/matrix-multiplication-flip-graph).

- [SW4 traces](https://github.com/hipotures/rad/tree/5a3d92be6f1665fc99e8a12d52c10f9df78880a7/matrix-multiplication-flip-graph/evidence/20261201T0342Z-flip-trace)
  supply four ramp trials and five pool comparisons. Rank steps use the verified
  events log. The walker charts show the minimum, mean and maximum rank and
  mean nonzero count across the 32 sampled walks at each displayed launch.
  Long traces retain roughly 100 evenly spaced launches plus the final launch.
- [5×5×5 benchmark](https://github.com/hipotures/rad/tree/5a3d92be6f1665fc99e8a12d52c10f9df78880a7/matrix-multiplication-flip-graph/runs/20261128T0200Z-gpu-555-300s/results)
  supplies two FMM and two ALENEX event series and run summaries.
- [4×4×5 trials](https://github.com/hipotures/rad/tree/5a3d92be6f1665fc99e8a12d52c10f9df78880a7/matrix-multiplication-flip-graph/runs/20261128T0330Z-lift-gap/results/naive60)
  supply the two longer FMM runs for seeds 31 and 32.

Calendar start times, session grouping and source labels are illustrative.
Elapsed times, ranks and seeds come from the runs. Each wait is the interval
from the start or previous improvement. Zero target denotes an open-ended
rank search. SW4 uses the [public catalog](https://github.com/hipotures/rad/blob/73802460f40be516bae30fe6b69f20066b284b8e/matrix-multiplication-flip-graph/rank-catalog.json)
for the reference ranks. The catalog button loads this fixed snapshot.

Only the reviewed filenames in `scripts/demo.sh` are bundled. Never stage
a live spool, database, source credentials or unreviewed archive.
