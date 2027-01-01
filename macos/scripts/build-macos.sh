#!/usr/bin/env bash

# Copyright 2026 slaski20
# SPDX-License-Identifier: Apache-2.0

# Builds the macOS release: build/stscp.app and build/stscp_<version>_macos-<arch>.dmg.
# Run on a Mac with Xcode or the Command Line Tools (xcode-select --install).
#
# Usage: scripts/build-macos.sh [--arch arm64|x86_64|universal]
#   default: this Mac's CPU; universal = one binary for Apple silicon and Intel (lipo)
#
# Signing (optional, environment variables):
#   SIGN_IDENTITY="Developer ID Application: Name (TEAMID)"  sign with the hardened runtime
#   NOTARY_PROFILE=name   notarize and staple the DMG (needs SIGN_IDENTITY; store the profile
#                         first with `xcrun notarytool store-credentials name`)
# Without SIGN_IDENTITY the app is signed ad hoc, as by build-dmg.sh: it runs on this Mac;
# downloaded on another one it needs right-click > Open (Gatekeeper) or notarization.

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="stscp"
APP_DIR="build/$APP_NAME.app"

usage() {
    echo "usage: $0 [--arch arm64|x86_64|universal]" >&2
    exit 2
}

ARCH=""
while [ $# -gt 0 ]; do
    case "$1" in
        --arch) [ $# -ge 2 ] || usage; ARCH="$2"; shift 2 ;;
        *) usage ;;
    esac
done
[ "$(uname -s)" = Darwin ] || { echo "error: this script runs only on macOS (on Linux: linux/scripts/build-deb.sh)" >&2; exit 1; }
[ -n "$ARCH" ] || ARCH="$(uname -m)"
case "$ARCH" in
    universal) ARCHES=(arm64 x86_64) ;;
    arm64 | x86_64) ARCHES=("$ARCH") ;;
    *) echo "error: unknown architecture $ARCH (arm64, x86_64 or universal)" >&2; exit 2 ;;
esac
if [ -n "${NOTARY_PROFILE:-}" ] && [ -z "${SIGN_IDENTITY:-}" ]; then
    echo "error: NOTARY_PROFILE needs SIGN_IDENTITY (notarization requires a Developer ID signature)" >&2
    exit 2
fi

cd "$ROOT_DIR"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

# build-app.sh writes build/stscp.app for one CPU; keep each binary before the next build.
BINARIES=()
for arch in "${ARCHES[@]}"; do
    echo "==> building for $arch" >&2
    STSCP_ARCH="$arch" "$ROOT_DIR/scripts/build-app.sh" >/dev/null
    cp "$APP_DIR/Contents/MacOS/$APP_NAME" "$STAGE/$APP_NAME-$arch"
    BINARIES+=("$STAGE/$APP_NAME-$arch")
done
if [ ${#BINARIES[@]} -gt 1 ]; then
    lipo -create -output "$APP_DIR/Contents/MacOS/$APP_NAME" "${BINARIES[@]}"
fi

VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP_DIR/Contents/Info.plist")"
plutil -lint "$APP_DIR/Contents/Info.plist" >/dev/null

if [ -n "${SIGN_IDENTITY:-}" ]; then
    codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$APP_DIR"
else
    codesign --force --deep --sign - "$APP_DIR"
fi
codesign --verify --strict "$APP_DIR"

# DMG: the app and a link to /Applications (drag to install).
mkdir "$STAGE/dmg"
cp -R "$APP_DIR" "$STAGE/dmg/"
ln -s /Applications "$STAGE/dmg/Applications"
DMG_PATH="build/${APP_NAME}_${VERSION}_macos-${ARCH}.dmg"
rm -f "$DMG_PATH"
hdiutil create -quiet -volname "$APP_NAME $VERSION" -srcfolder "$STAGE/dmg" -ov -format UDZO "$DMG_PATH"

if [ -n "${SIGN_IDENTITY:-}" ]; then
    codesign --force --timestamp --sign "$SIGN_IDENTITY" "$DMG_PATH"
    if [ -n "${NOTARY_PROFILE:-}" ]; then
        xcrun notarytool submit "$DMG_PATH" --keychain-profile "$NOTARY_PROFILE" --wait
        xcrun stapler staple "$DMG_PATH"
    fi
fi

echo "$ROOT_DIR/$APP_DIR ($(lipo -archs "$APP_DIR/Contents/MacOS/$APP_NAME"))"
echo "$ROOT_DIR/$DMG_PATH ($(du -h "$DMG_PATH" | cut -f1))"
