#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
profile=${1:-debug}
case "$profile" in
  debug) cargo build --locked --bins --target-dir target ;;
  release) cargo build --locked --bins --target-dir target --release ;;
  *) exit 2 ;;
esac
host=$(rustc -vV | awk '/^host:/ {print $2}')
mkdir -p desktop/binaries
for bin in rein reind; do
  cp "target/$profile/$bin" "desktop/binaries/$bin-$host"
done
