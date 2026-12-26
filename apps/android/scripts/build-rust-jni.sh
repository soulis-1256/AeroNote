#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../../.." && pwd)"
ANDROID_DIR="$ROOT_DIR/apps/android"
JNI_OUT="$ANDROID_DIR/app/src/main/jniLibs"
KT_OUT="$ANDROID_DIR/app/src/main/java"

export PATH="$HOME/.cargo/bin:$PATH"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
  ANDROID_NDK_HOME="$(ls -d "$ANDROID_HOME"/ndk/* 2>/dev/null | sort -V | tail -n 1)"
  export ANDROID_NDK_HOME
fi

PROFILE="${1:-release}"
CARGO_FLAGS=()
TARGET_SUBDIR="debug"
if [[ "$PROFILE" == "release" ]]; then
  CARGO_FLAGS+=(--release)
  TARGET_SUBDIR="release"
fi

# Comma-separated Android ABIs (default: both arm64-v8a and x86_64 for local dev/emulators;
# CI release builds pass ANDROID_ABIS=arm64-v8a and SKIP_BINDGEN=1).
ANDROID_ABIS="${ANDROID_ABIS:-arm64-v8a,x86_64}"
NDK_TARGET_ARGS=()
BUILT_LIBS=()
IFS=',' read -r -a ABI_LIST <<< "$ANDROID_ABIS"
for abi in "${ABI_LIST[@]}"; do
  NDK_TARGET_ARGS+=(-t "$abi")
  BUILT_LIBS+=("$JNI_OUT/$abi/libaeronote_ffi.so")
done

echo "Building aeronote-ffi ($PROFILE, ABIs=$ANDROID_ABIS) with NDK=$ANDROID_NDK_HOME..."
cd "$ROOT_DIR"
cargo ndk "${NDK_TARGET_ARGS[@]}" -o "$JNI_OUT" build --locked -p aeronote-ffi "${CARGO_FLAGS[@]}"

if [[ "${SKIP_BINDGEN:-0}" != "1" ]]; then
  echo "Generating UniFFI Kotlin bindings from ${BUILT_LIBS[0]}..."
  if [[ -n "${UNIFFI_BINDGEN_BIN:-}" && -x "${UNIFFI_BINDGEN_BIN}" ]]; then
    "${UNIFFI_BINDGEN_BIN}" generate --library "${BUILT_LIBS[0]}" \
      --language kotlin \
      --no-format \
      --out-dir "$KT_OUT"
  else
    cargo run --locked -p aeronote-ffi --features bindgen-cli --bin uniffi-bindgen -- \
      generate --library "${BUILT_LIBS[0]}" \
      --language kotlin \
      --no-format \
      --out-dir "$KT_OUT"
  fi
fi

echo "Done:"
ls -lh "${BUILT_LIBS[@]}"
