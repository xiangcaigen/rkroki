#!/bin/bash
# Restore a verified copy without overwriting the active workspace.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
dest=${1:-"$root/.tools/restored-pre045"}
backup="$root/.tools/pre045"
manifest="$root/verification/v045/before.sha256"
(cd "$backup" && shasum -a 256 -c "$manifest" >/dev/null)
mkdir "$dest"
dest=$(cd "$dest" && pwd)
cp -Rp "$backup/." "$dest/"
(cd "$dest" && shasum -a 256 -c "$manifest")
version=$("$dest/target/release/rkroki" --version)
test "$version" = "rkroki 0.4.4"
echo "$version restored to $dest"
