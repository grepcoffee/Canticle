#!/usr/bin/env bash
# Install the macOS PKG twice (first install, then upgrade) and check that:
#   - /Applications/Canticle.app keeps the legacy bundle id app.proworship.ProWorship
#   - files already in ~/Library/Application Support/ProWorship survive the upgrade
#
# Usage: pkg-upgrade-macos.sh <path/to/Canticle.pkg>
# Refuses to run unless CI is set: the check replaces /Applications/Canticle.app.
set -euo pipefail

if [ -z "${CI:-}" ]; then
  echo "pkg-upgrade-macos.sh refuses to run unless CI is set (it replaces /Applications/Canticle.app)" >&2
  exit 1
fi

pkg=${1:?usage: pkg-upgrade-macos.sh <pkg>}
pkg=$(cd "$(dirname "$pkg")" && pwd)/$(basename "$pkg")
test -f "$pkg" || { echo "missing pkg: $pkg" >&2; exit 1; }

bundle_id="app.proworship.ProWorship"
app="/Applications/Canticle.app"
data="${HOME}/Library/Application Support/ProWorship"
marker_dir="$data/Shows"
marker="$marker_dir/pkg-upgrade-check.show"
settings="$data/pkg-upgrade-check.json"
token="pkg-upgrade-$(date +%s)-$$"
created_data=0
created_shows=0

cleanup() {
  rm -f "$marker" "$settings"
  if [ "$created_shows" -eq 1 ]; then
    rmdir "$marker_dir" 2>/dev/null || true
  fi
  if [ "$created_data" -eq 1 ]; then
    rmdir "$data" 2>/dev/null || true
  fi
  sudo rm -rf "$app"
}
trap cleanup EXIT

if [ ! -d "$data" ]; then
  mkdir -p "$data"
  created_data=1
fi
if [ ! -d "$marker_dir" ]; then
  mkdir -p "$marker_dir"
  created_shows=1
fi
printf '%s\n' "$token" > "$marker"
printf '%s\n' "{\"pkgUpgradeCheck\":\"$token\"}" > "$settings"

install_pkg() {
  if installer -help 2>&1 | grep -q -- '-allowUntrusted'; then
    sudo installer -allowUntrusted -pkg "$pkg" -target /
  else
    sudo installer -pkg "$pkg" -target /
  fi
}

assert_installed() {
  local phase=$1
  test -d "$app" || { echo "$phase: $app was not installed" >&2; exit 1; }
  local actual
  actual=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist")
  if [ "$actual" != "$bundle_id" ]; then
    echo "$phase: bundle id is '$actual', expected '$bundle_id'" >&2
    exit 1
  fi
  test -x "$app/Contents/MacOS/canticle" || {
    echo "$phase: Canticle executable missing from the upgraded bundle" >&2
    exit 1
  }
  local helper="$app/Contents/Helpers/Canticle Output.app"
  test -x "$helper/Contents/MacOS/canticle" &&
    [ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$helper/Contents/Info.plist")" = "$bundle_id.OutputHost" ] || {
    echo "$phase: the output helper app is missing or has the wrong bundle id" >&2
    exit 1
  }
  grep -qx "$token" "$marker" || {
    echo "$phase: user song data did not survive" >&2
    exit 1
  }
  grep -q "$token" "$settings" || {
    echo "$phase: user settings data did not survive" >&2
    exit 1
  }
}

# Seed a previous install with the same bundle id so the second PKG run is an upgrade
# of an existing Canticle.app, not only a first install.
sudo rm -rf "$app"
sudo mkdir -p "$app/Contents/MacOS"
sudo tee "$app/Contents/Info.plist" >/dev/null <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleIdentifier</key><string>${bundle_id}</string>
	<key>CFBundleName</key><string>Canticle</string>
	<key>CFBundleExecutable</key><string>canticle</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>0.0.1</string>
	<key>CFBundleVersion</key><string>0.0.1</string>
</dict>
</plist>
EOF
printf '#!/bin/sh\nexit 0\n' | sudo tee "$app/Contents/MacOS/canticle" >/dev/null
sudo chmod +x "$app/Contents/MacOS/canticle"
echo "seeded previous $app with bundle id $bundle_id"

install_pkg
assert_installed "first install"
install_pkg
assert_installed "upgrade"

echo "PKG upgrade check passed: bundle id $bundle_id, user data survived"
