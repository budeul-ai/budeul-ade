<a href="../README.md"><img src="../src/dashboard/ade.svg" alt="budeul ADE home" width="36" height="36"></a>

# Build and release

[Check](../.github/workflows/check.yml) runs the headless suite on Ubuntu and the separate Tauri suite on macOS. Pull requests use an Intel Mac. Pushes to `main` run natively on Apple Silicon. Both build a universal DMG and verify the arm64 and x86_64 slices of the app and daemon. Tag builds use an Intel Mac to produce the same universal distribution.

[Release](../.github/workflows/release.yml) accepts a pushed `vX.Y.Z` tag or a published GitHub release. A manual run via **Run workflow** is always a dry run. It produces the same downloadable distribution artifact without creating a tag or publishing a release.

## Version and files

Keep the root and desktop Cargo package versions and `desktop/tauri.conf.json` in sync. Update both Cargo lockfiles when changing versions. Validate before tagging using `python3 scripts/release-version.py vX.Y.Z` with the actual tag. The pipeline accepts stable versions and checks the current tag commit again before publishing.

Each `vX.Y.Z` release includes four files.

- `budeul-ade-X.Y.Z-macos-universal.dmg`, a macOS 13+ app with a matching bundled daemon
- `budeul-ade-X.Y.Z-linux-aarch64` and `budeul-ade-X.Y.Z-linux-x86_64`, static headless executables
- `SHA256SUMS`, a manifest of the three files

The release job verifies the assembled files before upload, then downloads them again and checks the manifest. It publishes a draft only after verification. A published release with a complete set is verified without replacing existing assets. A partially published set fails closed. If using GitHub immutable releases, push the tag first so the workflow can stage assets before publication. The publication job is the only job with repository contents write access.

Download the platform binary and compare its SHA-256 digest with the manifest. Make the downloaded Linux file executable before using it. The [Linux deployment guide](linux.md) describes workspace preparation and isolation.

## Apple signing

By default the app is ad hoc signed for local testing. This is not Apple Developer ID distribution signing or notarization. Gatekeeper may block a downloaded copy. Do not disable Gatekeeper. For public distribution configure all six repository secrets on a trusted release workflow:

| Secret | Content |
| --- | --- |
| `APPLE_SIGNING_IDENTITY` | Full Developer ID Application identity |
| `APPLE_CERTIFICATE` | Base64-encoded PKCS#12 signing certificate and private key |
| `APPLE_CERTIFICATE_PASSWORD` | Password protecting the exported certificate |
| `APPLE_API_KEY` | App Store Connect API key ID |
| `APPLE_API_ISSUER` | App Store Connect API issuer ID |
| `APPLE_API_KEY_P8_BASE64` | Base64-encoded private .p8 file |

A partial configuration fails instead of silently switching to ad hoc signing. The macOS job uses a temporary keychain. Tauri signs the app and sidecar and submits the app for notarization. The packaging script signs the disk image, submits it to Apple and validates stapling. The signing path requires an Apple Developer account and service availability. See the [Tauri signing guide](https://v2.tauri.app/distribute/sign/macos/). Never include a workspace, a live operator file, a Claude credential or an OpenAI key in a release.

## Local checks

Run `actionlint`, `scripts/check.sh`, `scripts/check-desktop.sh` and `python3 scripts/test-release.py`. The last command uses a local GitHub CLI double and checks version mismatch, missing files, moved tags, corrupted downloads, draft recovery and repeat publication. No request goes to GitHub. To verify the packaging path with real artifacts, place the three versioned files in one directory and run `DRY_RUN=1 /absolute/path/to/scripts/publish-release.sh vX.Y.Z` there.
