#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

CONFIG="release"
INSTALL_TO_APPLICATIONS=1
TARGET_TRIPLE=""
APP_VERSION=""
BUILD_NUMBER="${GITHUB_RUN_NUMBER:-1}"
OUT_DIR="$ROOT_DIR/build"
SKIP_FRONTEND=0
EXTRA_ARGS=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --debug)
      CONFIG="debug"
      shift
      ;;
    --release)
      CONFIG="release"
      shift
      ;;
    --no-install)
      INSTALL_TO_APPLICATIONS=0
      shift
      ;;
    --target)
      TARGET_TRIPLE="${2:?Missing value for --target}"
      shift 2
      ;;
    --version)
      APP_VERSION="${2:?Missing value for --version}"
      shift 2
      ;;
    --build-number)
      BUILD_NUMBER="${2:?Missing value for --build-number}"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="${2:?Missing value for --out-dir}"
      shift 2
      ;;
    --skip-frontend)
      SKIP_FRONTEND=1
      shift
      ;;
    *)
      EXTRA_ARGS+=("$1")
      shift
      ;;
  esac
done

if [[ "${TETHER_NO_INSTALL:-0}" == "1" || "${TETHER_E2E_ISOLATED:-0}" == "1" ]]; then
  INSTALL_TO_APPLICATIONS=0
fi

# Resolve app version from workspace Cargo.toml if not explicitly supplied
if [[ -z "$APP_VERSION" ]]; then
  APP_VERSION="$(awk -F'"' '/^\[workspace\.package\]/{in_sec=1; next} /^\[/{in_sec=0} in_sec && /^version[[:space:]]*=/{print $2; exit}' "$ROOT_DIR/Cargo.toml")"
fi
APP_VERSION="${APP_VERSION#v}"
if [[ -z "$APP_VERSION" ]]; then
  echo "Error: Could not resolve Tether version from Cargo.toml" >&2
  exit 1
fi

if [[ "$SKIP_FRONTEND" == "0" ]]; then
  echo "Building Tether frontend..."
  if [[ -d "$ROOT_DIR/frontend" ]]; then
    if [[ ! -d "$ROOT_DIR/frontend/node_modules" ]]; then
      (cd "$ROOT_DIR/frontend" && npm ci 2>/dev/null || npm install)
    fi
    (cd "$ROOT_DIR/frontend" && npm run build)
  fi
fi

if [[ ! -f "$ROOT_DIR/frontend/dist/index.html" ]]; then
  echo "Error: Frontend dist bundle not found at $ROOT_DIR/frontend/dist/index.html" >&2
  exit 1
fi

echo "Building Tether Rust workspace ($CONFIG${TARGET_TRIPLE:+, target=$TARGET_TRIPLE}, version=$APP_VERSION)..."
BUILD_FLAGS=(--workspace)
if [[ "$CONFIG" == "release" ]]; then
  BUILD_FLAGS+=(--release)
fi
if [[ -n "$TARGET_TRIPLE" ]]; then
  BUILD_FLAGS+=(--target "$TARGET_TRIPLE")
fi
if [[ ${#EXTRA_ARGS[@]} -gt 0 ]]; then
  BUILD_FLAGS+=("${EXTRA_ARGS[@]}")
fi
cargo build "${BUILD_FLAGS[@]}"

if [[ -n "$TARGET_TRIPLE" ]]; then
  BIN_DIR="$ROOT_DIR/target/$TARGET_TRIPLE/$CONFIG"
else
  BIN_DIR="$ROOT_DIR/target/$CONFIG"
fi
APP_BIN="$BIN_DIR/tether-app"
CLI_BIN="$BIN_DIR/tether"

if [[ ! -x "$APP_BIN" ]]; then
  echo "Error: Built Tether executable not found at $APP_BIN" >&2
  exit 1
fi
if [[ ! -x "$CLI_BIN" ]]; then
  echo "Error: Built tether CLI executable not found at $CLI_BIN" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"

# Update build/bin CLI symlinks when outputting into default build/ directory
if [[ "$OUT_DIR" == "$ROOT_DIR/build" ]]; then
  mkdir -p "$ROOT_DIR/build/bin"
  rm -f "$ROOT_DIR/build/bin/tether" "$ROOT_DIR/build/bin/tether-ctl" "$ROOT_DIR/build/bin/tether-mcp"
  cp "$CLI_BIN" "$ROOT_DIR/build/bin/tether"
  chmod 755 "$ROOT_DIR/build/bin/tether"
  ln -sf tether "$ROOT_DIR/build/bin/tether-ctl"
  ln -sf tether "$ROOT_DIR/build/bin/tether-mcp"
fi

APP_DIR="$OUT_DIR/Tether.app"
CONTENTS_DIR="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
HELPERS_DIR="$CONTENTS_DIR/Helpers"
RESOURCES_DIR="$CONTENTS_DIR/Resources"

rm -rf "$APP_DIR"
mkdir -p "$MACOS_DIR" "$HELPERS_DIR" "$RESOURCES_DIR"

# Main app binary in Contents/MacOS (note: case-insensitive APFS cannot hold both 'Tether' and 'tether' in Contents/MacOS)
cp "$APP_BIN" "$MACOS_DIR/Tether"
chmod 755 "$MACOS_DIR/Tether"

# Companion CLI/MCP helpers in Contents/Helpers and symlinked in Contents/MacOS
cp "$CLI_BIN" "$HELPERS_DIR/tether"
chmod 755 "$HELPERS_DIR/tether"
ln -sf tether "$HELPERS_DIR/tether-ctl"
ln -sf tether "$HELPERS_DIR/tether-mcp"
ln -sf ../Helpers/tether "$MACOS_DIR/tether-ctl"
ln -sf ../Helpers/tether "$MACOS_DIR/tether-mcp"

# Copy web dist and localization bundles into Resources
cp -R "$ROOT_DIR/frontend/dist" "$RESOURCES_DIR/web"
if [[ -d "$ROOT_DIR/crates/tether-app/resources/en.lproj" ]]; then
  cp -R "$ROOT_DIR/crates/tether-app/resources/en.lproj" "$RESOURCES_DIR/"
fi
if [[ -d "$ROOT_DIR/crates/tether-app/resources/zh-Hans.lproj" ]]; then
  cp -R "$ROOT_DIR/crates/tether-app/resources/zh-Hans.lproj" "$RESOURCES_DIR/"
fi
if [[ -f "$ROOT_DIR/crates/tether-app/icons/icon.png" ]]; then
  cp "$ROOT_DIR/crates/tether-app/icons/icon.png" "$RESOURCES_DIR/icon.png"
  ICONSET_TMP="$(mktemp -d)"
  ICONSET_DIR="$ICONSET_TMP/AppIcon.iconset"
  mkdir -p "$ICONSET_DIR"
  for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "$ROOT_DIR/crates/tether-app/icons/icon.png" --out "$ICONSET_DIR/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z "$sz2" "$sz2" "$ROOT_DIR/crates/tether-app/icons/icon.png" --out "$ICONSET_DIR/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET_DIR" -o "$RESOURCES_DIR/AppIcon.icns"
  rm -rf "$ICONSET_TMP"
fi

# PkgInfo & Info.plist
printf 'APPL????' > "$CONTENTS_DIR/PkgInfo"

cat > "$CONTENTS_DIR/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>Tether</string>
	<key>CFBundleExecutable</key>
	<string>Tether</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>CFBundleIdentifier</key>
	<string>com.tether.app</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleLocalizations</key>
	<array>
		<string>en</string>
		<string>zh-Hans</string>
	</array>
	<key>CFBundleName</key>
	<string>Tether</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>${APP_VERSION}</string>
	<key>CFBundleVersion</key>
	<string>${BUILD_NUMBER}</string>
	<key>LSMinimumSystemVersion</key>
	<string>14.0</string>
	<key>LSUIElement</key>
	<false/>
	<key>NSAppleEventsUsageDescription</key>
	<string>Tether uses Apple Events to focus Antigravity and Codex windows when jumping back to an active session.</string>
	<key>NSRemindersFullAccessUsageDescription</key>
	<string>Tether syncs tasks and completion status between selected projects and your Apple Reminders lists.</string>
	<key>NSRemindersUsageDescription</key>
	<string>Tether syncs tasks and completion status between selected projects and your Apple Reminders lists.</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
	<key>NSUserNotificationAlertStyle</key>
	<string>alert</string>
</dict>
</plist>
PLIST

plutil -lint "$CONTENTS_DIR/Info.plist" >/dev/null
xattr -cr "$APP_DIR" 2>/dev/null || true

# Resolve code signing identity:
# 1. Explicit TETHER_CODESIGN_IDENTITY (e.g. "Developer ID Application: ..." in CI or "-" for ad-hoc)
# 2. Persistent local "Tether Local Signing" identity (preserves macOS TCC permissions locally)
# 3. Any valid Apple Development / Developer ID Application identity
# 4. Fallback to ad-hoc "-"
LOGIN_KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"
SIGN_IDENTITY="${TETHER_CODESIGN_IDENTITY:-}"
if [[ -z "$SIGN_IDENTITY" ]]; then
  if security find-identity -p codesigning "$LOGIN_KEYCHAIN" 2>/dev/null | grep -Fq '"Tether Local Signing"'; then
    SIGN_IDENTITY="Tether Local Signing"
  else
    APPLE_DEV_ID="$(security find-identity -v -p codesigning 2>/dev/null | awk -F'"' '/Developer ID Application|Apple Development/{print $2; exit}')"
    if [[ -n "$APPLE_DEV_ID" ]]; then
      SIGN_IDENTITY="$APPLE_DEV_ID"
    else
      SIGN_IDENTITY="-"
      echo "Note: Using ad-hoc signing. Run ./scripts/setup_codesign.sh once for local TCC persistence."
    fi
  fi
fi

if [[ "$SIGN_IDENTITY" != "-" ]]; then
  SIGN_HASH="$(security find-identity -p codesigning "$LOGIN_KEYCHAIN" 2>/dev/null | grep -F "\"$SIGN_IDENTITY\"" | head -n 1 | awk '{print $2}' || true)"
  if [[ -z "$SIGN_HASH" ]]; then
    SIGN_HASH="$(security find-identity -p codesigning 2>/dev/null | grep -F "\"$SIGN_IDENTITY\"" | head -n 1 | awk '{print $2}' || true)"
  fi
  echo "Signing Tether.app with identity: $SIGN_IDENTITY (${SIGN_HASH:-default})"
  SIGN_TARGET="${SIGN_HASH:-$SIGN_IDENTITY}"

  if [[ "$SIGN_IDENTITY" == *"Developer ID Application"* ]]; then
    # Apple Developer ID signing with Hardened Runtime + secure timestamp (Notarization-ready)
    codesign --force --options runtime --timestamp --sign "$SIGN_TARGET" "$HELPERS_DIR/tether"
    codesign --force --options runtime --timestamp --sign "$SIGN_TARGET" "$APP_DIR"
  else
    # Local / Apple Development signing (inside-out, stable Designated Requirement for local TCC)
    codesign --force --sign "$SIGN_TARGET" "$HELPERS_DIR/tether"
    if [[ -n "$SIGN_HASH" ]]; then
      REQ="=designated => identifier \"com.tether.app\" and certificate leaf = H\"$SIGN_HASH\""
      codesign --force --sign "$SIGN_TARGET" --requirements "$REQ" "$APP_DIR"
    else
      codesign --force --sign "$SIGN_TARGET" "$APP_DIR"
    fi
  fi
else
  codesign --force --sign - "$HELPERS_DIR/tether"
  codesign --force --sign - "$MACOS_DIR/Tether"
  codesign --force --deep --sign - "$APP_DIR"
fi

codesign --verify --deep --strict --verbose=2 "$APP_DIR"
codesign -dv --requirements - "$APP_DIR" 2>&1 | grep -E "Authority=|Designated|Identifier=" || true

echo "Packaged and verified $APP_DIR (version $APP_VERSION, build $BUILD_NUMBER)"

if [[ "$INSTALL_TO_APPLICATIONS" == "1" ]]; then
  INSTALL_DIR="/Applications/Tether.app"
  echo "Installing to $INSTALL_DIR..."
  mkdir -p "$INSTALL_DIR"
  rsync -a --delete "$APP_DIR/" "$INSTALL_DIR/"
  codesign --verify --deep --strict "$INSTALL_DIR"
  echo "Installed and verified $INSTALL_DIR"
fi
