#!/bin/bash
# User LaunchAgent. No sudo, no global PATH edits.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
label=local.rkroki.preview
plist="$HOME/Library/LaunchAgents/$label.plist"
domain="gui/$(id -u)"
exe="$root/target/release/rkroki"
case "${1:-status}" in
  install)
    test -x "$exe" || { echo 'Build with cargo build --release --locked first' >&2; exit 1; }
    mkdir -p "$(dirname "$plist")"
    if test -e "$plist"; then
      echo 'LaunchAgent already installed. Use restart or uninstall first.' >&2; exit 1
    fi
    python3 - "$plist" "$label" "$exe" <<'PY'
import plistlib,sys
path,label,exe=sys.argv[1:]
with open(path,'xb') as f:
    plistlib.dump({'Label':label,'ProgramArguments':[exe,'serve','--listen','127.0.0.1:18080','--jobs','4','--warmup'],
                   'RunAtLoad':True,'ProcessType':'Interactive'}, f)
PY
    plutil -lint "$plist"
    launchctl bootstrap "$domain" "$plist"
    ;;
  status) launchctl print "$domain/$label" ;;
  restart) launchctl kickstart -k "$domain/$label" ;;
  uninstall)
    if launchctl print "$domain/$label" >/dev/null 2>&1; then
      launchctl bootout "$domain/$label"
    fi
    if test -f "$plist" && [ "$(plutil -extract Label raw "$plist")" = "$label" ]; then
      unlink "$plist"
    fi
    ;;
  *) echo 'Usage: macos-service.sh install|status|restart|uninstall' >&2; exit 2;;
esac
