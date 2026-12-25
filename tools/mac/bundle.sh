#!/bin/sh
# Makes Slipcurrent.app and a disk image out of a finished build.
# Usage: bundle.sh PROGRAM VERSION OUT_FOLDER
set -eu
program=$1 version=$2 out=$3
root=$(cd "$(dirname "$0")/../.." && pwd)
app="$out/disk/Slipcurrent.app"
rm -rf "$out/disk" "$out/icon.iconset"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$out/icon.iconset"
cp "$program" "$app/Contents/MacOS/Slipcurrent"
chmod 755 "$app/Contents/MacOS/Slipcurrent"

for s in 16 32 128 256; do
  sips -z $s $s "$root/assets/icon.png" --out "$out/icon.iconset/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z $d $d "$root/assets/icon.png" --out "$out/icon.iconset/icon_${s}x${s}@2x.png" >/dev/null
done
cp "$root/assets/icon.png" "$out/icon.iconset/icon_512x512.png"
iconutil -c icns "$out/icon.iconset" -o "$app/Contents/Resources/Slipcurrent.icns"

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Slipcurrent</string>
<key>CFBundleDisplayName</key><string>Slipcurrent</string>
<key>CFBundleIdentifier</key><string>io.github.wtjee.slipcurrent</string>
<key>CFBundleExecutable</key><string>Slipcurrent</string>
<key>CFBundleIconFile</key><string>Slipcurrent</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>12.0</string>
<key>LSApplicationCategoryType</key><string>public.app-category.music</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSLocalNetworkUsageDescription</key><string>Slipcurrent plays music from your own server and lets Spotify find it on your network.</string>
</dict></plist>
EOF

# Signed for this build only: Apple's own check needs a paid developer account.
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ln -sf /Applications "$out/disk/Applications"
hdiutil create -quiet -ov -volname Slipcurrent -srcfolder "$out/disk" -format UDZO "$out/Slipcurrent-$version-mac.dmg"
