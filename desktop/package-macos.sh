#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
[[ $(uname -s) == Darwin ]] || { echo "macOS is required" >&2; exit 1; }

case "${1:-}" in
  local|beta)
    suffix=-local
    if [[ $1 == beta ]]; then suffix=; fi
    sign=(-s - --timestamp=none)
    ;;
  distribution)
    : "${REIN_SIGNING_IDENTITY:?Set the full Developer ID Application identity}"
    : "${REIN_NOTARY_PROFILE:?Set the notarytool keychain profile}"
    [[ $REIN_SIGNING_IDENTITY == "Developer ID Application: "* ]] || exit 1
    suffix=
    sign=(-s "$REIN_SIGNING_IDENTITY" --timestamp)
    ;;
  *) echo 'Use npm run dmg, npm run beta or npm run release' >&2; exit 2 ;;
esac

# Sign nested executables before sealing the outer application.
npm run build
out="$PWD/target/release/bundle/dmg"
mkdir -p "$out"
tmp=$(mktemp -d "$out/.package.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/volume"
app="$tmp/volume/Rein.app"
ditto target/release/bundle/macos/Rein.app "$app"
version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")
if [[ $1 == beta ]]; then
  [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+-beta\.[0-9]+$ ]] || { echo "Expected a beta version" >&2; exit 1; }
  printf '%s\n' 'Beta 内测版使用 ad hoc 签名，未经 Apple 公证。安装前请阅读 GitHub 发布说明。' > "$tmp/volume/BETA.txt"
fi
arch=$(uname -m)
name="Rein-$version-macos-$arch$suffix.dmg"
image="$tmp/$name"
for exe in rein reind rein-desktop; do
  lipo "$app/Contents/MacOS/$exe" -verify_arch "$arch"
done
for item in "$app/Contents/MacOS/rein" "$app/Contents/MacOS/reind" "$app"; do
  codesign --force --options runtime "${sign[@]}" "$item"
done
codesign --verify --deep --strict "$app"

notarize() {
  xcrun notarytool submit "$1" --keychain-profile "$REIN_NOTARY_PROFILE" --wait --output-format plist > "$tmp/status.plist"
  if [[ $(/usr/libexec/PlistBuddy -c 'Print :status' "$tmp/status.plist") != Accepted ]]; then
    cat "$tmp/status.plist" >&2
    return 1
  fi
  xcrun stapler staple "$2"
  xcrun stapler validate "$2"
}
if [[ $1 == distribution ]]; then
  ditto -c -k --keepParent "$app" "$tmp/Rein.zip"
  notarize "$tmp/Rein.zip" "$app"
  spctl --assess --type execute --verbose "$app"
fi
ln -s /Applications "$tmp/volume/Applications"
cp INSTALL.txt "$tmp/volume/"
hdiutil create -quiet -volname Rein -srcfolder "$tmp/volume" -format UDZO -fs HFS+ "$image"
if [[ $1 == distribution ]]; then
  codesign "${sign[@]}" "$image"
  notarize "$image" "$image"
  spctl --assess --type open --context context:primary-signature --verbose "$image"
fi
hdiutil verify -quiet "$image"
(cd "$tmp" && shasum -a 256 "$name" > "$name.sha256")
mv "$image" "$image.sha256" "$out/"
echo "$out/$name"
