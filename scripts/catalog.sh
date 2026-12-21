#!/usr/bin/env bash
# Run only against the reviewed static site tree. Never inspect a live spool.
set -euo pipefail
cd "${1:-examples}"
temp=$(mktemp .catalog.XXXXXX)
trap 'rm -f "$temp"' EXIT
shopt -s nullglob
for path in */archive.json; do
  slug=${path%/*}
  [[ $slug =~ ^[a-zA-Z0-9_-]{1,80}$ && ! -L $slug && ! -L $path ]] || exit 1
  jq -e --arg slug "$slug" '
    select(.protocol_version==1 and (.measurements|type=="array"))
    | {slug:$slug,title:(.definitions|max_by(.version).title)}
    | select(.title|type=="string" and length>0)' "$path"
done | jq -s 'sort_by(.title)' > "$temp"
chmod 644 "$temp"
mv "$temp" catalog.json
