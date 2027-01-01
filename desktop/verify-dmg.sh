#!/bin/bash
set -euo pipefail
image=${1:?Pass a Rein DMG path}
(cd "$(dirname "$image")" && shasum -a 256 -c "$(basename "$image").sha256")
tmp=$(mktemp -d)
app="$tmp/Applications/Rein.app"
bin="$app/Contents/MacOS"
export REIND_HOME="$tmp/data" REIND_HTTP_ADDR=127.0.0.1:0
cleanup() {
  if [[ -n ${pid:-} ]]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    "$bin/rein" daemon stop || return 1
  fi
  if [[ -n ${mounted:-} ]]; then
    hdiutil detach -quiet "$tmp/disk" || return 1
  fi
  rm -rf "$tmp"
}
trap cleanup EXIT
hdiutil attach -readonly -nobrowse -quiet -mountpoint "$tmp/disk" "$image"
mounted=yes
[[ $(readlink "$tmp/disk/Applications") == /Applications ]]
ditto "$tmp/disk/Rein.app" "$app"
hdiutil detach -quiet "$tmp/disk"
mounted=
codesign --verify --deep --strict --verbose "$app"
for exe in rein reind rein-desktop; do
  [[ -x "$bin/$exe" ]]
  codesign --verify --strict "$bin/$exe"
done
cd "$tmp"
PATH=/usr/bin:/bin:/usr/sbin:/sbin "$bin/rein-desktop" &
pid=$!
for ((i=0; i<100; i++)); do
  if ! kill -0 "$pid" 2>/dev/null; then
    echo "Rein exited before verification. If a Beta or release app is running, quit it first. Development windows and reind can stay running." >&2
    exit 1
  fi
  [[ -f "$REIND_HOME/daemon-http.json" ]] && break
  sleep 0.1
done
address=$(plutil -extract address raw "$REIND_HOME/daemon-http.json")
[[ $address == 127.0.0.1:* ]]
"$bin/rein" daemon status --json
curl --noproxy '*' -fsS "http://$address/" | grep -q 'id="root"'
curl --noproxy '*' -fsS "http://$address/api/projects" | grep -q '"projects"'
sleep 1
kill -0 "$pid"
echo 'Rein DMG smoke test passed'
