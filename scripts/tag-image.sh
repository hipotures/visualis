#!/usr/bin/env bash
# Release only the next patch of this service, from clean, published main.
set -euo pipefail
die() { echo "$*" >&2; exit 1; }
[[ $# == 0 || ( $# == 1 && $1 == --dry-run ) ]] || die 'usage: scripts/tag-image.sh [--dry-run]'
[[ $(git branch --show-current) == main ]] || die 'Release from main'
remote=$(git config branch.main.remote)
[[ $remote != . && $(git config branch.main.merge) == refs/heads/main ]] || die 'Track remote main first'
status=$(git status --porcelain --untracked-files=normal)
[[ -z $status ]] || die 'Commit all changes first'
git fetch --tags "$remote"
head=$(git rev-parse HEAD)
[[ $head == "$(git rev-parse '@{upstream}')" ]] || die 'Push main and resolve upstream changes first'
prefix=v
pattern="^$prefix((0|[1-9][0-9]*)\\.(0|[1-9][0-9]*))\\.(0|[1-9][0-9]*)$"
tags=$(git tag --list "$prefix*" --sort=-version:refname)
version=
for tag in $tags; do
  [[ $tag =~ $pattern ]] || continue
  if [[ -z $version ]]; then version="${BASH_REMATCH[1]}.$((BASH_REMATCH[4]+1))"; fi
  [[ $(git rev-parse "$tag^{}") != "$head" ]] || die 'HEAD is already released'
done
tag="$prefix${version:-1.0.0}"
if [[ $# == 0 ]]; then
  git tag -a "$tag" "$head" -m "Visualis image release ${tag#"$prefix"}"
  git push "$remote" "refs/tags/$tag"
fi
echo "$tag"
