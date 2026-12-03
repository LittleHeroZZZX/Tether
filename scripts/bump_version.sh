#!/usr/bin/env bash
set -euo pipefail

# Synchronizes version across Cargo.toml, tauri.conf.json, frontend/package.json, and Cargo.lock.
# Usage: ./scripts/bump_version.sh 0.2.0

if [[ $# -ne 1 ]]; then
  echo "Usage: $0 <semver>  (e.g. 0.2.0)" >&2
  exit 1
fi

NEW_VERSION="${1#v}"
if [[ ! "$NEW_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$ ]]; then
  echo "Error: Invalid semver version '$NEW_VERSION'" >&2
  exit 1
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PYTHON_BIN="$(command -v python3 || command -v python)"
"$PYTHON_BIN" - "$NEW_VERSION" <<'PY'
import json
import pathlib
import re
import sys

version = sys.argv[1]
root = pathlib.Path(".")

# 1. Cargo.toml ([workspace.package] version)
cargo_path = root / "Cargo.toml"
cargo_text = cargo_path.read_text(encoding="utf-8")
updated_cargo, count = re.subn(
    r'(\[workspace\.package\][^\[]*?^version\s*=\s*")[^"]+(")',
    rf'\g<1>{version}\g<2>',
    cargo_text,
    count=1,
    flags=re.MULTILINE | re.DOTALL,
)
if count != 1:
    raise SystemExit("Failed to update [workspace.package] version in Cargo.toml")
cargo_path.write_text(updated_cargo, encoding="utf-8")

# 2. crates/tether-app/tauri.conf.json
tauri_path = root / "crates/tether-app/tauri.conf.json"
tauri_cfg = json.loads(tauri_path.read_text(encoding="utf-8"))
tauri_cfg["version"] = version
tauri_path.write_text(json.dumps(tauri_cfg, indent=2) + "\n", encoding="utf-8")

# 3. frontend/package.json
pkg_path = root / "frontend/package.json"
pkg_cfg = json.loads(pkg_path.read_text(encoding="utf-8"))
pkg_cfg["version"] = version
pkg_path.write_text(json.dumps(pkg_cfg, indent=2) + "\n", encoding="utf-8")

print(f"Updated Cargo.toml, tauri.conf.json, and frontend/package.json to {version}")
PY

# Refresh workspace package versions in Cargo.lock without touching external dependencies
cargo metadata --format-version 1 --no-deps >/dev/null
echo "Done. Next steps:"
echo "  git add Cargo.toml Cargo.lock crates/tether-app/tauri.conf.json frontend/package.json"
echo "  git commit -m \"chore(release): bump version to v${NEW_VERSION}\""
echo "  git tag v${NEW_VERSION}"
echo "  git push origin main --tags"
