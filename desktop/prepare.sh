#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
profile=${1:-debug}
case "$profile" in
  dev)
    profile=debug
    if [[ ! -x target/debug/rein || ! -x target/debug/reind ]] ||
       ! target/debug/rein daemon status --json | grep -q '"state":"running"'; then
      cargo build --locked --bins --target-dir target
    fi
    if [[ ! -x console/node_modules/.bin/vite ]] ||
       ! cmp -s console/package-lock.json console/node_modules/.rein-lock-stamp; then
      (cd console && npm ci --no-audit --no-fund && cp package-lock.json node_modules/.rein-lock-stamp)
    fi
    ;;
  debug) cargo build --locked --bins --target-dir target ;;
  release) cargo build --locked --bins --target-dir target --release ;;
  *) exit 2 ;;
esac
host=$(rustc -vV | awk '/^host:/ {print $2}')
mkdir -p desktop/binaries
for bin in rein reind; do
  if [[ ${1:-} == dev && "desktop/binaries/$bin-$host" -nt "target/$profile/$bin" ]]; then
    continue
  fi
  cp "target/$profile/$bin" "desktop/binaries/$bin-$host"
done
