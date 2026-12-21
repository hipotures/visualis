#!/usr/bin/env bash
# Stage only the live UI, public protocol and explicitly reviewed replay files.
set -euo pipefail
cd "$(dirname "$0")/.."
site=${1:-_site}
mkdir -p "$site/live" "$site/web/gallery"
cp -R web/{assets,renderer,vendor} protocol "$site/"
cp web/live/app.js "$site/live/"
cp demo/{register,service-worker}.js "$site/"
sed -e '/name="visualis-ui-revision"/d' \
    -e 's|src="./live/app.js"|src="./register.js"|' \
    -e '/^<\/head>/i <style>@media(max-width:480px){.tm-topbar .tm-badge{display:none}}#new-source,#empty-source,#empty-add-source,#source-editor,#sources .visualis-controls{display:none!important}</style>' \
    web/live/index.html > "$site/index.html"
grep -q 'src="./register.js"' "$site/index.html"
echo '<meta http-equiv="refresh" content="0;url=../../">' > "$site/web/gallery/index.html"
touch "$site/.nojekyll"
jq -cs '.[0] + {archives:.[1:]}' demo/data/site.json \
  demo/data/sw4-ramp-s{1..4}.json demo/data/sw4-{nopool,pool}.json \
  demo/data/sw4-pool-ls2k-s{1..3}.json demo/data/{fmm,alenex}-555-s{1,2}.json \
  demo/data/fmm-445-s{31,32}.json > "$site/demo.json"
