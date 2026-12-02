#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PROFILE="debug"
CARGO_ARGS=()
for arg in "$@"; do
  if [[ "$arg" == "--release" ]]; then
    PROFILE="release"
  fi
  CARGO_ARGS+=("$arg")
done

if [[ -d "$ROOT_DIR/frontend" ]]; then
  if [[ ! -d "$ROOT_DIR/frontend/node_modules" ]]; then
    (cd "$ROOT_DIR/frontend" && npm install)
  fi
  (cd "$ROOT_DIR/frontend" && npm run build)
fi

if [[ ${#CARGO_ARGS[@]} -gt 0 ]]; then
  cargo build --workspace "${CARGO_ARGS[@]}"
else
  cargo build --workspace
fi

BIN_DIR="$ROOT_DIR/target/$PROFILE"
if [[ -x "$BIN_DIR/tether" ]]; then
  ln -sf tether "$BIN_DIR/tether-ctl"
  ln -sf tether "$BIN_DIR/tether-mcp"
  mkdir -p "$ROOT_DIR/build/bin"
  ln -sf "$BIN_DIR/tether" "$ROOT_DIR/build/bin/tether"
  ln -sf tether "$ROOT_DIR/build/bin/tether-ctl"
  ln -sf tether "$ROOT_DIR/build/bin/tether-mcp"
fi
