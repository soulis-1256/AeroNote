SHELL := /usr/bin/env bash
.DEFAULT_GOAL := help

# Resolve host paths cleanly even when invoked from sandboxed/agent shells.
REAL_HOME     := $(shell getent passwd "$$(id -un)" | cut -d: -f6)
HOME_DIR      := $(if $(REAL_HOME),$(REAL_HOME),$(HOME))
CARGO_BIN     := $(HOME_DIR)/.cargo/bin
RUSTUP_HOME   ?= $(HOME_DIR)/.rustup
CARGO_HOME    ?= $(HOME_DIR)/.cargo
DEFAULT_JAVA  := $(firstword $(wildcard /usr/lib/jvm/java-21-openjdk /usr/lib/jvm/java-21-openjdk-amd64 /usr/lib/jvm/default))
JAVA_HOME     ?= $(DEFAULT_JAVA)
ANDROID_HOME  ?= $(HOME_DIR)/Android/Sdk
ADB           := $(ANDROID_HOME)/platform-tools/adb
INSTALL_BIN   ?= $(HOME_DIR)/.local/bin/aeronote
RELEASE_APK   := apps/android/app/build/outputs/apk/release/app-release.apk
GRADLE_HOME   ?= $(HOME)/.gradle

RUST_ENV      := RUSTUP_HOME="$(RUSTUP_HOME)" CARGO_HOME="$(CARGO_HOME)" PATH="$(CARGO_BIN):$$PATH"
ANDROID_ENV   := JAVA_HOME="$(JAVA_HOME)" ANDROID_HOME="$(ANDROID_HOME)" GRADLE_USER_HOME="$(GRADLE_HOME)"

.PHONY: help fmt ci check clippy test screenshots release-notes release desktop-build desktop-install desktop-run \
        android-jni android-test android-apk android-apk-debug android-install android-run run

help: ## Show available AeroNote commands
	@awk 'BEGIN {FS = ":.*## "} /^[a-zA-Z0-9_-]+:.*## / {printf "  \033[36m%-18s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

fmt: ## Format all Rust crates
	@$(RUST_ENV) cargo fmt --all

check: ## Check all Rust workspace targets with warnings denied
	@RUSTFLAGS="-Dwarnings" $(RUST_ENV) cargo check --workspace --all-targets

clippy: ## Run pedantic Clippy across all Rust targets
	@RUSTFLAGS="-Dwarnings" $(RUST_ENV) cargo clippy --workspace --all-targets -- -D warnings

test: ## Run Rust workspace tests headlessly
	@DISPLAY= WAYLAND_DISPLAY= RUSTFLAGS="-Dwarnings" $(RUST_ENV) cargo test --workspace

screenshots: ## Refresh README preview screenshot if UI changed (pass ARGS=--screenshots or --backend headless)
	@bash scripts/capture-screenshots.sh $(ARGS)

release-notes: ## Preview generated GitHub Release notes for TAG (defaults to current Cargo.toml version)
	@TAG="$${TAG:-v$$(grep -m1 '^version = ' Cargo.toml | sed 's/version = "\(.*\)"/\1/')}"; \
	bash scripts/extract-release-notes.sh "$$TAG"

release: ## Push main and current vX.Y.Z tag atomically so Release CI runs on main with warm caches
	@TAG="$${TAG:-v$$(grep -m1 '^version = ' Cargo.toml | sed 's/version = "\(.*\)"/\1/')}"; \
	git rev-parse -q --verify "refs/tags/$$TAG" >/dev/null || { echo "Tag $$TAG does not exist yet."; exit 1; }; \
	git push --atomic origin main "$$TAG"

android-test: ## Compile Android Kotlin and run JVM unit tests
	@cd apps/android && $(ANDROID_ENV) ./gradlew :app:compileDebugKotlin :app:testDebugUnitTest --no-daemon

ci: ## Run full local CI parity (fmt check, check, clippy, Rust tests, Android tests)
	@$(RUST_ENV) cargo fmt --all -- --check
	@$(MAKE) --no-print-directory check clippy test android-test

desktop-build: ## Build optimized Desktop release binary
	@$(RUST_ENV) cargo build --release -p aeronote-desktop

desktop-install: desktop-build ## Install Desktop release binary, .desktop entry, and icons into ~/.local
	@mkdir -p "$(dir $(INSTALL_BIN))"
	@install -m 755 target/release/aeronote "$(INSTALL_BIN).new"
	@mv -f "$(INSTALL_BIN).new" "$(INSTALL_BIN)"
	@mkdir -p "$(HOME_DIR)/.local/share/applications" \
		"$(HOME_DIR)/.local/share/icons/hicolor/128x128/apps" \
		"$(HOME_DIR)/.local/share/icons/hicolor/scalable/apps"
	@sed "s|^Exec=aeronote$$|Exec=$(INSTALL_BIN)|" contrib/aeronote.desktop \
		> "$(HOME_DIR)/.local/share/applications/aeronote.desktop"
	@install -m 644 apps/desktop/icons/128x128.png \
		"$(HOME_DIR)/.local/share/icons/hicolor/128x128/apps/aeronote.png"
	@install -m 644 apps/desktop/icons/aeronote.svg \
		"$(HOME_DIR)/.local/share/icons/hicolor/scalable/apps/aeronote.svg"

desktop-run: desktop-install ## Build, install, and restart the Desktop app
	@pkill -x aeronote 2>/dev/null || true
	@for _ in $$(seq 1 25); do pgrep -x aeronote >/dev/null || break; sleep 0.1; done
	@HOME="$(HOME_DIR)" setsid -f "$(INSTALL_BIN)" </dev/null >/tmp/aeronote-desktop.log 2>&1
	@sleep 0.8
	@pgrep -af "$(INSTALL_BIN)" | grep -v pgrep || true

android-jni: ## Rebuild Rust UniFFI Android .so libraries and Kotlin bindings
	@RUSTUP_HOME="$(RUSTUP_HOME)" CARGO_HOME="$(CARGO_HOME)" PATH="$(CARGO_BIN):$$PATH" \
		ANDROID_HOME="$(ANDROID_HOME)" apps/android/scripts/build-rust-jni.sh release

android-apk: ## Build signed Android release APK (auto-signed via apps/android/local.properties)
	@cd apps/android && $(ANDROID_ENV) ./gradlew :app:assembleRelease --no-daemon

android-apk-debug: ## Build unsigned/debug Android APK (no release keystore required)
	@cd apps/android && $(ANDROID_ENV) ./gradlew :app:assembleDebug --no-daemon

android-install: ## Install and launch the already-built signed APK on connected USB phone
	@test -f "$(RELEASE_APK)" || { echo "Signed release APK not found at $(RELEASE_APK). Run 'make android-apk' first."; exit 1; }
	@"$(ADB)" install -r "$(RELEASE_APK)"
	@"$(ADB)" shell am start -n app.aeronote/.MainActivity

android-run: android-apk android-install ## Build, install, and launch the signed release APK on connected USB phone

run: desktop-run android-run ## Build, install, and launch both Desktop and Phone
