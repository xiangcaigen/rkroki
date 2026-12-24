#!/bin/bash
# Restore the 0.3.0 source and binary without touching the current build.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
dest=${1:-"$root/.tools/restored-pre04"}
backup="$root/.tools/pre04"
test -d "$backup" || { echo "missing backup: $backup" >&2; exit 1; }
mkdir "$dest"  # never overwrite an existing directory
dest=$(cd "$dest" && pwd)
manifest="$root/verification/v4/before.sha256"
(cd "$backup" && shasum -a 256 -c "$manifest" >/dev/null)
cp -R "$backup/." "$dest/"
# These files were not edited. Do not copy the new 0.4.0 examples.
mkdir "$dest/examples"
cp -R "$root/assets" "$dest/"
for file in "$root"/examples/*; do
  case "${file##*/}" in ports.puml|pixel_diff.rs) continue ;; esac
  cp -R "$file" "$dest/examples/"
done
(cd "$dest" && shasum -a 256 -c "$manifest")
version=$("$dest/target/release/rkroki" --version)
test "$version" = "rkroki 0.3.0"
echo "$version restored to $dest"
