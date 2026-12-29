#!/bin/bash
# Builds openAE.app and openAE.dmg into build/, for the chip of this Mac.
#
#   ./build-mac.sh            the optimized app
#   ./build-mac.sh --debug    a quicker build, for trying something out
#
# The app is signed for this Mac only. To hand it to others it needs a
# signature from an Apple developer account, and Apple's notarization.
set -euo pipefail
cd "$(dirname "$0")"

profile=release
case "${1:-}" in
    "") ;;
    --debug) profile=debug ;;
    *)
        echo "Usage: ./build-mac.sh [--debug]" >&2
        exit 2
        ;;
esac
if [ "$(uname)" != Darwin ]; then
    echo "This builds the Mac app, on a Mac. On Windows use build.ps1." >&2
    exit 1
fi
if ! xcode-select -p >/dev/null 2>&1; then
    echo "Apple's command line tools are missing. Run: xcode-select --install" >&2
    exit 1
fi
if ! command -v cargo >/dev/null; then
    echo "Rust is missing. Get it from https://rustup.rs and open a new terminal." >&2
    exit 1
fi

echo "Building openAE ($profile)..."
if [ "$profile" = release ]; then
    cargo build --release --locked --bin openae
else
    cargo build --locked --bin openae
fi

version=$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
# Put together beside the last app, which stays until this one is done.
work=$(mktemp -d "${TMPDIR:-/tmp}/openae-build.XXXXXX")
trap 'rm -rf "$work"' EXIT
app="$work/image/openAE.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/$profile/openae" "$app/Contents/MacOS/openae"

icons="$work/openae.iconset"
mkdir "$icons"
for side in 16 32 128 256 512; do
    double=$((side * 2))
    sips -z $side $side brand/icon-1024.png --out "$icons/icon_${side}x${side}.png" >/dev/null
    sips -z $double $double brand/icon-1024.png --out "$icons/icon_${side}x${side}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/openae.icns"

why="Agents and terminals in openAE work with the files of the projects you open."
cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>openAE</string>
    <key>CFBundleDisplayName</key><string>openAE</string>
    <key>CFBundleIdentifier</key><string>io.github.nazimdjebloun.openae</string>
    <key>CFBundleExecutable</key><string>openae</string>
    <key>CFBundleIconFile</key><string>openae</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
    <key>NSDesktopFolderUsageDescription</key><string>$why</string>
    <key>NSDocumentsFolderUsageDescription</key><string>$why</string>
    <key>NSDownloadsFolderUsageDescription</key><string>$why</string>
    <key>NSRemovableVolumesUsageDescription</key><string>$why</string>
    <key>NSNetworkVolumesUsageDescription</key><string>$why</string>
</dict>
</plist>
PLIST
plutil -lint -s "$app/Contents/Info.plist"
codesign --force --sign - "$app"

ln -s /Applications "$work/image/Applications"
hdiutil create -quiet -volname openAE -srcfolder "$work/image" -format UDZO "$work/openAE.dmg"

mkdir -p build
rm -rf build/openAE.app build/openAE.dmg
mv "$app" build/openAE.app
mv "$work/openAE.dmg" build/openAE.dmg
echo "Built: build/openAE.app and build/openAE.dmg"
