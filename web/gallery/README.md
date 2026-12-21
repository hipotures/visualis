# Static dashboards

Run `bash scripts/catalog.sh` from the repository root with jq installed.
Serve the root over HTTP on loopback and open /web/gallery/ to choose a demo.
The catalog uses the latest definition title from each examples/<slug>/archive.json.

GitHub Pages includes only the three synthetic examples listed in the workflow.
Keep private archives and live storage outside the published tree.
