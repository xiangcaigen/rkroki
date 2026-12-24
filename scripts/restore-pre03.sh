#!/bin/bash
# Restore the 0.2.0 backup into a separate directory, verify it, and prove it still builds.
# The working tree is never modified. Usage: scripts/restore-pre03.sh [DEST]
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
dest=${1:-"$root/verification/v3/restore-check"}
backup="$root/.tools/pre03"
test -d "$backup" || { echo "missing backup $backup" >&2; exit 1; }
test ! -e "$dest" || { echo "refusing to overwrite $dest" >&2; exit 1; }
mkdir -p "$dest"
dest=$(cd "$dest" && pwd)   # absolute: the test step below changes directory
for item in Cargo.toml Cargo.lock README.md src tests vendor scripts; do
  cp -R "$backup/$item" "$dest/"
done
# The backup holds no assets or examples: the sources embed assets/stdlib.zip and the tests
# include examples/*. Those two directories were not changed in 0.3.0, so they are copied from
# the working tree and checked against the digests recorded with this script.
(cd "$root" && shasum -a 256 -c verification/v3/before-extra.sha256 >/dev/null)
for item in assets examples; do
  cp -R "$root/$item" "$dest/"
done
# 1. The backup itself still matches the digests recorded before any 0.3.0 change.
(cd "$root" && shasum -a 256 -c verification/v3/before.sha256 >/dev/null)
echo "backup digests: ok ($(wc -l < "$root/verification/v3/before.sha256" | tr -d ' ') files)"
echo "assets and examples digests: ok ($(wc -l < "$root/verification/v3/before-extra.sha256" | tr -d ' ') files)"
# 2. The restored copy is byte-identical to the backup sources.
for item in Cargo.toml Cargo.lock README.md src tests vendor scripts; do
  diff -r "$backup/$item" "$dest/$item"
done
echo "restored copy: identical to backup"
# 3. The shipped 0.2.0 binary still runs.
"$backup/rkroki" --version
# 4. The restored sources build and pass their own tests with the project toolchain.
export CARGO_HOME="$root/.tools/cargo" RUSTUP_HOME="$root/.tools/rustup"
export PATH="$CARGO_HOME/bin:$PATH"
(cd "$dest" && CARGO_TARGET_DIR="$dest/target" cargo test --release --locked --offline)
echo "restored 0.2.0 sources: build and tests ok in $dest"
# The build output is disposable; keep it only when KEEP_TARGET=1 is set.
if [ "${KEEP_TARGET:-0}" != 1 ]; then
  rm -rf "$dest/target"
  echo "removed $dest/target"
fi
du -sh "$dest"
