#!/usr/bin/env bash
# Build the native client and a matching daemon. No live workspace is required.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
arch=${1:-universal}
export MACOSX_DEPLOYMENT_TARGET=13.0
export CI=true
unset CARGO_TARGET_DIR
case "$arch" in
  universal) targets=(aarch64-apple-darwin x86_64-apple-darwin); target=universal-apple-darwin ;;
  aarch64|x86_64) target="$arch-apple-darwin"; targets=("$target") ;;
  *) echo "usage: scripts/package-macos.sh [universal|aarch64|x86_64]" >&2; exit 2 ;;
esac
mkdir -p desktop/bin desktop/web target/dist
binaries=()
for triple in "${targets[@]}"; do
  cargo build --locked --release --target "$triple"
  bin="desktop/bin/budeul-ade-$triple"
  cp "target/$triple/release/budeul-ade" "$bin"
  binaries+=("$bin")
done
if [[ "$arch" == universal ]]; then
  lipo -create "${binaries[@]}" -output "desktop/bin/budeul-ade-$target"
fi

cd desktop
npm ci --ignore-scripts --no-fund --no-audit
../scripts/build-icons.sh --check
identity=${APPLE_SIGNING_IDENTITY:--}
overrides=$(node -e 'const c=require("./tauri.bundle.json"); c.bundle.macOS={signingIdentity:process.argv[1]}; console.log(JSON.stringify(c))' "$identity")
node_modules/.bin/tauri build --ci --target "$target" --bundles app --config "$overrides" -- --locked
cd "$root"
app="desktop/target/$target/release/bundle/macos/budeul ADE.app"
codesign --verify --deep --strict --verbose=2 "$app"
icon=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIconFile' "$app/Contents/Info.plist")
cmp desktop/icons/icon.icns "$app/Contents/Resources/$icon"
for binary in budeul-ade budeul-ade-desktop; do
  exe="$app/Contents/MacOS/$binary"
  test -x "$exe"
  if [[ "$arch" == universal ]]; then
    archs=" $(lipo -archs "$exe") "
    [[ "$archs" == *" arm64 "* && "$archs" == *" x86_64 "* ]]
  fi
done
"$app/Contents/MacOS/budeul-ade" --version
version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")
dmg="$root/target/dist/budeul-ade-$version-macos-$arch.dmg"
tmp=$(mktemp -d)
mount="$tmp/mounted"
detach_image() {
  for attempt in 1 2 3 4 5; do
    if hdiutil detach "$mount" >/dev/null; then return 0; fi
    sleep "$attempt"
  done
  return 1
}
cleanup() {
  if [[ -d "$mount/budeul ADE.app" ]]; then detach_image || return 1; fi
  rm -r -- "$tmp"
}
trap cleanup EXIT
mkdir "$tmp/files" "$mount"
ditto "$app" "$tmp/files/budeul ADE.app"
ln -s /Applications "$tmp/files/Applications"
hdiutil create -ov -quiet -volname "budeul ADE" -fs HFS+ -format UDZO -srcfolder "$tmp/files" "$dmg"
if [[ "$identity" != - ]]; then
  codesign --force --timestamp --sign "$identity" "$dmg"
  xcrun notarytool submit "$dmg" --key "${APPLE_API_KEY_PATH:?}" --key-id "${APPLE_API_KEY:?}" --issuer "${APPLE_API_ISSUER:?}" --wait
  xcrun stapler staple "$dmg"
  xcrun stapler validate "$dmg"
  spctl --assess --type execute "$app"
fi
hdiutil verify -quiet "$dmg"
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$mount" "$dmg" >/dev/null
codesign --verify --deep --strict "$mount/budeul ADE.app"
test "$(readlink "$mount/Applications")" = /Applications
# Verify both mounted executables without running from the transient mount.
for name in budeul-ade budeul-ade-desktop; do
  cmp "$app/Contents/MacOS/$name" "$mount/budeul ADE.app/Contents/MacOS/$name"
done
detach_image
shasum -a 256 "$dmg"
