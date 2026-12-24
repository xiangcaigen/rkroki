#!/bin/bash
# Restore a verified copy without overwriting the active workspace.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
dest=${1:-"$root/.tools/restored-pre044"}
backup="$root/.tools/pre044"
manifest="$root/verification/v044/before.sha256"
(cd "$backup" && shasum -a 256 -c "$manifest" >/dev/null)
mkdir "$dest"
dest=$(cd "$dest" && pwd)
cp -Rp "$backup/." "$dest/"
(cd "$dest" && shasum -a 256 -c "$manifest")
version=$("$dest/target/release/rkroki" --version)
test "$version" = "rkroki 0.4.3"
echo "$version restored to $dest"
