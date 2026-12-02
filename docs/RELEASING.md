# Releasing Tether

Tether uses GitHub Actions (`.github/workflows/release.yml`) to build `aarch64` and `x86_64` macOS artifacts, sign Tauri Updater bundles, publish GitHub Releases, and update `LittleHeroZZZX/homebrew-tap` automatically.

## Cutting a Release

1. Ensure `main` is clean and tests pass (`make test`).
2. Bump the version across `Cargo.toml`, `Cargo.lock`, `crates/tether-app/tauri.conf.json`, and `frontend/package.json`:
   ```bash
   ./scripts/bump_version.sh 0.1.0
   ```
3. Commit, tag, and push:
   ```bash
   git add Cargo.toml Cargo.lock crates/tether-app/tauri.conf.json frontend/package.json
   git commit -m "chore(release): v0.1.0"
   git tag v0.1.0
   git push origin main --tags
   ```
4. Wait for the **Release** workflow on GitHub Actions to finish (~5–10 min). It will automatically:
   - Build `Tether_<ver>_aarch64.dmg` & `Tether_<ver>_x86_64.dmg`
   - Build & sign `Tether_<ver>_aarch64.app.tar.gz` & `Tether_<ver>_x86_64.app.tar.gz`
   - Generate `latest.json` (consumed by in-app Tauri Updater) and `SHA256SUMS.txt`
   - Create/publish the GitHub Release
   - Update `Casks/tether.rb` in `LittleHeroZZZX/homebrew-tap`

## Configured GitHub Secrets

Already configured on `LittleHeroZZZX/Tether`:

| Secret | Purpose |
| --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY` | Minisign private key matching `plugins.updater.pubkey` in `tauri.conf.json` (backup copy at `~/.tauri/tether.key` — keep safe!) |
| `HOMEBREW_TAP_DEPLOY_KEY` | SSH deploy key with write access to `LittleHeroZZZX/homebrew-tap` |

## Optional: Upgrading to Apple Developer ID Signing & Notarization Later

No code changes are required if you obtain an Apple Developer Program membership later. Export your **Developer ID Application** `.p12` certificate and add these Secrets to `LittleHeroZZZX/Tether`:

- `APPLE_CERTIFICATE_BASE64`: `base64 -i DeveloperID.p12 | pbcopy`
- `APPLE_CERTIFICATE_PASSWORD`: Password for the `.p12` file
- `APPLE_SIGNING_IDENTITY`: e.g. `Developer ID Application: Your Name (TEAMID)`
- For App Store Connect API Key notarization (recommended):
  - `APPLE_NOTARY_KEY_BASE64`: `base64 -i AuthKey_XXXX.p8 | pbcopy`
  - `APPLE_NOTARY_KEY_ID`: Key ID
  - `APPLE_NOTARY_ISSUER_ID`: Issuer UUID

Once set, `.github/workflows/release.yml` automatically switches from ad-hoc signing to Hardened Runtime Developer ID signing + Apple Notarization + stapling.
