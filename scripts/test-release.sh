#!/bin/bash
# Exercise real commits, tags and atomic pushes against a disposable local repository.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp"/{src,bin}
git init -q --bare "$tmp/remote"
cp release.sh .gitignore Cargo.{toml,lock} "$tmp/src"
for dir in desktop console scripts; do mkdir "$tmp/src/$dir"; done
cp desktop/{Cargo.toml,Cargo.lock,package*.json} "$tmp/src/desktop"
cp console/package*.json "$tmp/src/console"
cp scripts/release.mjs "$tmp/src/scripts"
cd "$tmp/src"
git init -q -b main
git config user.name Test
git config user.email test@example.invalid
git config commit.gpgsign false
git config tag.gpgsign false
git remote add origin "$tmp/remote"
export REAL_GIT=$(command -v git)
cat > "$tmp/bin/git" <<'SH'
#!/bin/bash
if [[ $1 == remote && $2 == get-url ]]; then
  echo git@github.com:reinsman/rein.git
else
  exec "$REAL_GIT" "$@"
fi
SH
cat > "$tmp/bin/npm" <<'SH'
#!/bin/bash
set -eu
[[ $3 == run ]] || exit 0
cd desktop
version=$(node -p 'require("./package.json").version')
mkdir -p target/release/bundle/dmg
cd target/release/bundle/dmg
file=Rein-$version-macos-arm64.dmg
echo "$4" > "$file"
shasum -a 256 "$file" > "$file.sha256"
SH
cat > "$tmp/bin/gh" <<'SH'
#!/bin/bash
if [[ $1 == release ]]; then
  echo "$*" > ../upload
  cat > ../notes
  test -z "${FAIL_UPLOAD:-}"
fi
SH
chmod +x "$tmp/bin/"*
export PATH="$tmp/bin:$PATH"
cat > "$tmp/mac.cjs" <<'JS'
const os = require("node:os");
os.platform = () => "darwin";
os.arch = () => "arm64";
require("node:module").syncBuiltinESMExports();
JS
export NODE_OPTIONS="--require=$tmp/mac.cjs"
echo 'test -s "$1" && test -z "${FAIL_VERIFY:-}"' > desktop/verify-dmg.sh
# Keep the test's starting version fixed as the repository advances.
node <<'JS'
const fs = require("node:fs");
const version = require("./desktop/package.json").version;
for (const dir of ["", "desktop/", "console/"]) {
  for (const name of ["Cargo.toml", "Cargo.lock", "package.json", "package-lock.json"]) {
    const file = dir + name;
    if (!fs.existsSync(file)) continue;
    const source = fs.readFileSync(file, "utf8");
    fs.writeFileSync(file, source.replaceAll('"' + version + '"', '"0.1.0-beta.1"'));
  }
}
JS
echo '# Rein' > CHANGELOG.md
if ./release.sh beta --notes; then exit 1; fi
echo '## v0.1.0-beta.2' >> CHANGELOG.md
if ./release.sh beta --notes; then exit 1; fi
cat >> CHANGELOG.md <<'MD'
### 新功能

- Beta 更新

## v0.1.0
- 正式版更新

## v0.1.0-beta.1
- 旧版内容
MD
./release.sh beta --notes > ../preview
echo '## v0.1.0-beta.2' >> CHANGELOG.md
if ./release.sh beta --notes; then exit 1; fi
sed '$d' CHANGELOG.md > ../single
mv ../single CHANGELOG.md
git add .
git commit -qm initial
git push -q origin main
if FAIL_VERIFY=1 ./release.sh beta; then exit 1; fi
test -z "$(git status --porcelain)"
test -z "$(git tag)"
if FAIL_UPLOAD=1 ./release.sh beta; then exit 1; fi
git rev-parse --verify refs/tags/v0.1.0-beta.2
./release.sh beta --resume
grep -q 'create v0.1.0-beta.2 ' ../upload
grep -q -- --prerelease ../upload
grep -q -- '--notes-file -' ../upload
cmp ../preview ../notes
grep -q 'Beta 更新' ../notes
grep -q '未经 Apple 公证' ../notes
if grep -Eq '正式版更新|旧版内容' ../notes; then exit 1; fi
REIN_SIGNING_IDENTITY='Developer ID Application: Test' REIN_NOTARY_PROFILE=test ./release.sh stable
grep -q 'create v0.1.0 ' ../upload
grep -q '正式版更新' ../notes
if grep -Eq 'Beta 更新|旧版内容|未经 Apple 公证' ../notes; then exit 1; fi
if grep -q -- --prerelease ../upload; then exit 1; fi
./release.sh beta --dry-run | grep 'v0.1.1-beta.1'
test -z "$(git status --porcelain)"
echo "Release simulation passed"
