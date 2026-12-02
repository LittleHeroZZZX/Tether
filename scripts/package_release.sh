#!/usr/bin/env bash
set -euo pipefail

# Builds distributable macOS release artifacts for a single architecture:
#   - Tether_<version>_<arch>.dmg           (drag-to-Applications installer)
#   - Tether_<version>_<arch>.app.tar.gz    (Tauri v2 updater archive)
#   - Tether_<version>_<arch>.app.tar.gz.sig (Minisign signature, when signing key is present)

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

TARGET_TRIPLE=""
APP_VERSION=""
OUT_DIR="$ROOT_DIR/dist"
SKIP_FRONTEND=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      TARGET_TRIPLE="${2:?Missing value for --target}"
      shift 2
      ;;
    --version)
      APP_VERSION="${2:?Missing value for --version}"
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
      echo "Unknown argument: $1" >&2
      exit 1
      ;;
  esac
done

if [[ -z "$TARGET_TRIPLE" ]]; then
  HOST_ARCH="$(uname -m)"
  if [[ "$HOST_ARCH" == "arm64" ]]; then
    TARGET_TRIPLE="aarch64-apple-darwin"
  else
    TARGET_TRIPLE="x86_64-apple-darwin"
  fi
fi

case "$TARGET_TRIPLE" in
  aarch64-apple-darwin)
    ARCH_SLUG="aarch64"
    ;;
  x86_64-apple-darwin)
    ARCH_SLUG="x86_64"
    ;;
  *)
    echo "Unsupported macOS target triple: $TARGET_TRIPLE" >&2
    exit 1
    ;;
esac

if [[ -z "$APP_VERSION" ]]; then
  APP_VERSION="$(awk -F'"' '/^\[workspace\.package\]/{in_sec=1; next} /^\[/{in_sec=0} in_sec && /^version[[:space:]]*=/{print $2; exit}' "$ROOT_DIR/Cargo.toml")"
fi
APP_VERSION="${APP_VERSION#v}"

mkdir -p "$OUT_DIR"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT

PKG_ARGS=(
  --release
  --no-install
  --target "$TARGET_TRIPLE"
  --version "$APP_VERSION"
  --out-dir "$STAGE_DIR"
)
if [[ "$SKIP_FRONTEND" == "1" ]]; then
  PKG_ARGS+=(--skip-frontend)
fi

"$ROOT_DIR/scripts/package_app.sh" "${PKG_ARGS[@]}"

APP_BUNDLE="$STAGE_DIR/Tether.app"
if [[ ! -d "$APP_BUNDLE" ]]; then
  echo "Error: Expected app bundle not found at $APP_BUNDLE" >&2
  exit 1
fi

# Verify binary architecture matches target triple
EXPECTED_LIPO_ARCH="$([[ "$ARCH_SLUG" == "aarch64" ]] && echo "arm64" || echo "x86_64")"
ACTUAL_ARCH="$(lipo -archs "$APP_BUNDLE/Contents/MacOS/Tether")"
if [[ "$ACTUAL_ARCH" != *"$EXPECTED_LIPO_ARCH"* ]]; then
  echo "Error: Expected architecture $EXPECTED_LIPO_ARCH, got $ACTUAL_ARCH" >&2
  exit 1
fi

# Optional Apple Notarization for the .app bundle (automatically active if credentials are configured)
notarize_artifact() {
  local target_file="$1"
  if [[ -n "${APPLE_NOTARY_KEY_PATH:-}" && -n "${APPLE_NOTARY_KEY_ID:-}" && -n "${APPLE_NOTARY_ISSUER_ID:-}" ]]; then
    echo "Submitting $target_file to Apple Notary Service (API key)..."
    xcrun notarytool submit "$target_file" \
      --key "$APPLE_NOTARY_KEY_PATH" \
      --key-id "$APPLE_NOTARY_KEY_ID" \
      --issuer "$APPLE_NOTARY_ISSUER_ID" \
      --wait
    return 0
  elif [[ -n "${APPLE_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" && -n "${APPLE_TEAM_ID:-}" ]]; then
    echo "Submitting $target_file to Apple Notary Service (Apple ID)..."
    xcrun notarytool submit "$target_file" \
      --apple-id "$APPLE_ID" \
      --password "$APPLE_APP_PASSWORD" \
      --team-id "$APPLE_TEAM_ID" \
      --wait
    return 0
  fi
  return 1
}

if [[ "${TETHER_NOTARIZE:-0}" == "1" ]]; then
  NOTARY_ZIP="$STAGE_DIR/Tether-notary.zip"
  ditto -c -k --keepParent "$APP_BUNDLE" "$NOTARY_ZIP"
  if notarize_artifact "$NOTARY_ZIP"; then
    xcrun stapler staple "$APP_BUNDLE"
    xcrun stapler validate "$APP_BUNDLE"
  fi
  rm -f "$NOTARY_ZIP"
fi

# 1. Create Tauri Updater archive (.app.tar.gz)
TARBALL_NAME="Tether_${APP_VERSION}_${ARCH_SLUG}.app.tar.gz"
TARBALL_PATH="$OUT_DIR/$TARBALL_NAME"
rm -f "$TARBALL_PATH" "${TARBALL_PATH}.sig"
echo "Creating updater archive: $TARBALL_PATH"
COPYFILE_DISABLE=1 tar -czf "$TARBALL_PATH" -C "$STAGE_DIR" Tether.app

# Sign updater archive with Tauri Minisign key when provided
if [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" || -n "${TAURI_SIGNING_PRIVATE_KEY_PATH:-}" ]]; then
  echo "Signing updater archive with Tauri signer..."
  SIGN_CMD=(npx --yes @tauri-apps/cli@2 signer sign "$TARBALL_PATH" --app-version "$APP_VERSION")
  if [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]]; then
    SIGN_CMD+=(--private-key "$TAURI_SIGNING_PRIVATE_KEY")
  elif [[ -n "${TAURI_SIGNING_PRIVATE_KEY_PATH:-}" ]]; then
    SIGN_CMD+=(--private-key-path "$TAURI_SIGNING_PRIVATE_KEY_PATH")
  fi
  SIGN_CMD+=(--password "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}")
  "${SIGN_CMD[@]}"
  if [[ ! -f "${TARBALL_PATH}.sig" ]]; then
    echo "Error: Signature file ${TARBALL_PATH}.sig was not generated" >&2
    exit 1
  fi
else
  echo "Note: TAURI_SIGNING_PRIVATE_KEY not set; skipping .sig generation."
fi

# 2. Create drag-to-Applications DMG
DMG_NAME="Tether_${APP_VERSION}_${ARCH_SLUG}.dmg"
DMG_PATH="$OUT_DIR/$DMG_NAME"
DMG_STAGE="$STAGE_DIR/dmg-root"
mkdir -p "$DMG_STAGE"
cp -R "$APP_BUNDLE" "$DMG_STAGE/Tether.app"
ln -s /Applications "$DMG_STAGE/Applications"

rm -f "$DMG_PATH"
echo "Creating DMG installer: $DMG_PATH"
hdiutil create \
  -volname "Tether ${APP_VERSION}" \
  -srcfolder "$DMG_STAGE" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "$DMG_PATH" >/dev/null

# Sign & optionally notarize DMG when Developer ID identity is configured
if [[ -n "${TETHER_CODESIGN_IDENTITY:-}" && "${TETHER_CODESIGN_IDENTITY}" == *"Developer ID Application"* ]]; then
  codesign --force --timestamp --sign "$TETHER_CODESIGN_IDENTITY" "$DMG_PATH"
  if [[ "${TETHER_NOTARIZE:-0}" == "1" ]]; then
    if notarize_artifact "$DMG_PATH"; then
      xcrun stapler staple "$DMG_PATH"
      xcrun stapler validate "$DMG_PATH"
    fi
  fi
fi

echo "Release artifacts ready in $OUT_DIR:"
(cd "$OUT_DIR" && shasum -a 256 "$DMG_NAME" "$TARBALL_NAME")
