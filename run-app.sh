#!/bin/bash
set -euo pipefail

if [[ $# -eq 1 && $1 == --isolated ]]; then
  export REIND_HOME="$HOME/.rein-dev"
  export REIND_HTTP_ADDR="127.0.0.1:8921"
elif [[ $# -ne 0 && ( $# -ne 1 || $1 != --shared ) ]]; then
  echo "Usage: $0 [--isolated]" >&2
  exit 2
fi

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cd "$SCRIPT_DIR/desktop"
if [[ ! -x node_modules/.bin/tauri ]]; then
  npm ci
fi
exec npm run dev
