# Shared browser renderer

The public demo and live server load the same native browser module,
The Mechanics distribution and vendored Apache ECharts. No build step is
needed. Load fonts, The Mechanics CSS and behavior module, renderer.css
and web/vendor/echarts.min.js as in web/live/index.html.

Call `renderArchive(root, archive, {sinceMs})` with a complete view of the
current window. The optional lower bound drops predecessor append rows
while preserving snapshot state. The live adapter merges network updates
before rendering. The renderer reuses charts for the same definition and
theme. Switching experiment, definition or theme rebuilds the view. Use
`clearArchive(root)` on sign-out or removal to dispose observers and charts.

The live adapter passes `elapsedWindowS` with `sharedTime` for numeric
experiment clocks. A window of 900 seconds on a 1,560-second history shows
660–1,560 s. Zero selects the entire history. These axes share the latest
clock reading across datasets. Pauses between runs do not consume the window.
The renderer recognizes numeric seconds named `wall` or `elapsed_s` for a
single run and uses `continuation.elapsed` for linked runs. All series on
the axis must use such a clock. UTC axes retain real timestamps. For a live run
shorter than the selected window, the shared time axis begins at the first
observation or an earlier event in the reported rows, within the window.

The renderer applies chart colors and typography from the installed CSS
tokens, uses SVG and confines rich-text tooltips. Focus a chart and use
arrow keys or Home and End to inspect its first series. Expand opens a larger
view. Time charts support a draggable slider and desktop Ctrl-wheel zoom.
Long horizontal bar charts with one automatic category axis reserve space
for every visible label. The vertical slider moves through categories in
dataset order, and the expanded view fits more rows. Up and Down inspect
category rows and bring the selected row into view.
Tables show the latest 200 rows with a truncation notice. Numeric formatting
never changes archived values. Last-value KPIs preserve missing values, while
min, max and sum ignore nulls. Empty reductions display a dash.

Check with `node tests/renderer/check-renderer.mjs`, the protocol validator and
browser screenshots of the three examples. The module checks bindings
and data defensively. Use the complete Rust validator before publishing.
