# Agent Instructions — AeroNote

## Architecture & Commands

- Workspace root: Rust crates in `crates/`, GPUI desktop app in `apps/desktop`, Jetpack Compose Android app in `apps/android`.
- Architecture & protocol contracts live in `docs/ARCHITECTURE.md` and `docs/SPEC.md`.
- Run `make ci` before finishing changes (Rust fmt, check, pedantic clippy with `-D warnings`, Rust tests, and Android Kotlin compile + JVM tests).
- Never commit secrets or keystores (`apps/android/local.properties` is gitignored).

## Changelog Policy (Required)

- **Always update `CHANGELOG.md`** whenever making any user-visible change (new features, UX/visual updates, behavior changes, bug fixes, packaging/install changes).
- Add concise, user-facing bullet points under `## [Unreleased]` using standard Keep a Changelog subsections (`### Added`, `### Changed`, `### Fixed`, `### Removed`).
- Do **not** skip `CHANGELOG.md` — GitHub Actions extracts GitHub Release notes directly from `CHANGELOG.md` via `scripts/extract-release-notes.sh`.

## Cutting a Release (`vX.Y.Z`)

1. **Finalize `CHANGELOG.md`:**
   - Move entries from `## [Unreleased]` into a new `## [X.Y.Z] - YYYY-MM-DD` section (with an optional 1-sentence summary line above `### Added` / `### Changed` / `### Fixed`).
   - Leave `## [Unreleased]` empty for the next cycle and update the bottom `[Unreleased]` and `[X.Y.Z]` comparison links.
2. **Bump versions:**
   - `Cargo.toml` (`[workspace.package].version = "X.Y.Z"`) and refresh `Cargo.lock` (`cargo check --workspace`).
   - `apps/android/app/build.gradle.kts` (increment `versionCode` and set `versionName = "X.Y.Z"`).
3. **Verify:**
   - Run `make ci` and ensure `scripts/extract-release-notes.sh vX.Y.Z` outputs the expected notes.
4. **Commit, tag, and push atomically:**
   - Commit the release changes on `main`, create annotated tag `git tag -a vX.Y.Z -m "AeroNote vX.Y.Z"`, and run `make release` (`git push --atomic origin main vX.Y.Z`).
   - **Automated by GitHub Actions (`.github/workflows/release.yml`):**
     - Builds Linux (`.tar.gz`, `.deb`, `.rpm`, `.pkg.tar.zst`), Windows (`.zip`), and signed Android (`.apk`) artifacts plus unified `SHA256SUMS`.
     - Publishes the GitHub Release with notes extracted from `CHANGELOG.md`.
     - Runs `scripts/capture-screenshots.sh --backend headless` (headless Wayland `sway` + Mesa Lavapipe Vulkan) whenever UI files changed since the previous tag, updating `assets/aeronote-preview.png` on `main` automatically if it changed.
