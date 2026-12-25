#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
  echo "usage: bash scripts/smoke_test.sh <binary> [port]" >&2
  exit 2
fi

binary="$1"
port="${2:-18080}"
repo="$(cd "$(dirname "$0")/.." && pwd)"
tmp="$(mktemp -d)"
if command -v cygpath >/dev/null 2>&1; then
  out="$(cygpath -m "$tmp")"
else
  out="$tmp"
fi
server_pid=""

cleanup() {
  if [ -n "$server_pid" ]; then
    kill "$server_pid" 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true
  fi
  rm -rf "$tmp"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

check_png() {
  local sig
  sig="$(head -c 8 "$1" | od -An -tx1 | tr -d ' \n')"
  if [ "$sig" != "89504e470d0a1a0a" ]; then
    echo "not a PNG file: $1 (signature $sig)" >&2
    exit 1
  fi
}

check_svg() {
  if [ ! -s "$1" ] || ! grep -q '<svg' "$1"; then
    echo "not a non-empty SVG file: $1" >&2
    exit 1
  fi
}

"$binary" --version

"$binary" render "$repo/examples/class.puml" -o "$out/class.svg"
check_svg "$tmp/class.svg"
"$binary" render "$repo/examples/class.puml" -f png -o "$out/class.png"
check_png "$tmp/class.png"
"$binary" render "$repo/examples/class.puml" -f pdf -o "$out/class.pdf"
if [ "$(head -c 4 "$tmp/class.pdf")" != "%PDF" ]; then
  echo "not a PDF file: $tmp/class.pdf" >&2
  exit 1
fi

"$binary" render "$repo/examples/flow.mmd" -t mermaid -o "$out/flow.svg"
check_svg "$tmp/flow.svg"
"$binary" render "$repo/examples/pipeline.dot" -t graphviz -o "$out/pipeline.svg"
check_svg "$tmp/pipeline.svg"
"$binary" render "$repo/examples/infra.d2" -t d2 -o "$out/infra.svg"
check_svg "$tmp/infra.svg"

if curl -fsS "http://127.0.0.1:$port/health" >/dev/null 2>&1; then
  echo "port $port is already serving /health" >&2
  exit 1
fi

"$binary" serve --listen "127.0.0.1:$port" > "$tmp/server.log" 2>&1 &
server_pid=$!

ready=0
for _ in $(seq 1 100); do
  if curl -fsS "http://127.0.0.1:$port/health" > "$tmp/health" 2>/dev/null && grep -q ok "$tmp/health"; then
    ready=1
    break
  fi
  if ! kill -0 "$server_pid" 2>/dev/null; then
    echo "serve exited before /health became ready" >&2
    cat "$tmp/server.log" >&2
    exit 1
  fi
  sleep 0.2
done
if [ "$ready" -ne 1 ]; then
  echo "serve did not become ready within 20 seconds" >&2
  cat "$tmp/server.log" >&2
  exit 1
fi

curl -fsS --data-binary @- \
  "http://127.0.0.1:$port/plantuml/svg" -o "$out/http.svg" < "$repo/examples/class.puml"
check_svg "$tmp/http.svg"
curl -fsS --data-binary @- \
  "http://127.0.0.1:$port/plantuml/png" -o "$out/http.png" < "$repo/examples/class.puml"
check_png "$tmp/http.png"

kill "$server_pid"
wait "$server_pid" 2>/dev/null || true
server_pid=""
echo "smoke test passed"
