#!/bin/sh
set -eu

# Build a development app bundle so WebKit can keep a stable per-app session.
cd "$(dirname "$0")/.."
cargo build
app_dir="target/SoundCumulus.app/Contents"
mkdir -p "$app_dir/MacOS"
cp target/debug/SoundCumulus "$app_dir/MacOS/SoundCumulus"
cat > "$app_dir/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>SoundCumulus</string>
<key>CFBundleIdentifier</key><string>local.soundcumulus.preview</string>
<key>CFBundleName</key><string>SoundCumulus</string>
<key>CFBundleDisplayName</key><string>SoundCumulus</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
printf 'Built %s\n' "$PWD/target/SoundCumulus.app"
