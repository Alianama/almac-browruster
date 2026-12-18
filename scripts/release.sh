#!/bin/bash
# Publishes a release like Almac Browser does: macOS app as .dmg (first install) and .zip (in-app update),
# plus almac-update.json signed with ~/.almac/update-key.pem. Version comes from Cargo.toml, notes from RELEASE_NOTES.md.
# Nothing is pushed or published until every build step has succeeded.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO=Alianama/almac-browruster
NAME="Almac Browruster"
KEY="$HOME/.almac/update-key.pem"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ARCH=arm64 # shortcut: Homebrew Rust builds Apple Silicon only; add x64 with rustup + x86_64-apple-darwin
[ -f "$KEY" ] || { echo "Missing $KEY (update signing key)"; exit 1; }
[ -z "$(git status --porcelain)" ] || { echo "Commit your changes first"; exit 1; }
if git rev-parse -q --verify "refs/tags/v$VERSION" >/dev/null; then echo "v$VERSION is already tagged: bump the version in Cargo.toml"; exit 1; fi
[ "$(uname -m)" = arm64 ] || { echo "Build on an Apple Silicon Mac"; exit 1; }

cargo test --release
rm -rf dist && mkdir -p dist
scripts/bundle.sh
ZIP="Almac-Browruster-$VERSION-$ARCH.zip"
DMG="Almac-Browruster-$VERSION-$ARCH.dmg"
ditto -c -k --keepParent "dist/$NAME.app" "dist/$ZIP"
mkdir dist/dmg && cp -R "dist/$NAME.app" dist/dmg/ && ln -s /Applications dist/dmg/Applications
hdiutil create -quiet -volname "$NAME" -srcfolder dist/dmg -ov -format UDZO "dist/$DMG"
rm -rf dist/dmg

SIZE=$(stat -f%z "dist/$ZIP")
SHA=$(openssl dgst -sha512 -binary "dist/$ZIP" | base64)
printf '{"version":"%s","files":{"%s":{"name":"%s","size":%s,"sha512":"%s"}}}' "$VERSION" "$ARCH" "$ZIP" "$SIZE" "$SHA" > dist/almac-update.json
cargo run -q --release --example sign_manifest -- "$KEY" dist/almac-update.json > dist/almac-update.json.sig

{ cat RELEASE_NOTES.md; cat <<NOTES

## Install (first time)
Download \`$DMG\` (Apple Silicon Macs), open it, and drag **$NAME** to **Applications**.
Apple has not notarized the app, so macOS blocks it the first time ("damaged" or "cannot be opened"). Run this once in Terminal:
\`\`\`
xattr -dr com.apple.quarantine "/Applications/$NAME.app"
\`\`\`
Or open **System Settings › Privacy & Security** and click **Open Anyway**. In-app updates don't need this.

## Update
**$NAME** menu › **Check for Updates…** → **Update & Restart**.
NOTES
} > dist/notes.md

git tag "v$VERSION"
git push origin HEAD "v$VERSION"
gh release create "v$VERSION" --repo "$REPO" --title "$NAME $VERSION" --notes-file dist/notes.md \
  "dist/$DMG" "dist/$ZIP" dist/almac-update.json dist/almac-update.json.sig
echo "Released v$VERSION"
