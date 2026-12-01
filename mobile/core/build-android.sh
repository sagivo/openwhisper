#!/usr/bin/env bash
# Build the shared Rust core for Android and wire it into the app:
#   1. cargo-ndk builds libopenwhisper_mobile.so for arm64-v8a (+ x86_64 for
#      emulators) into mobile/android/app/src/main/jniLibs/<abi>/
#   2. UniFFI generates the Kotlin bindings into the app's source tree.
#
# Prerequisites:
#   - ANDROID_NDK_HOME pointing at an NDK (r25+)
#   - rustup target add aarch64-linux-android x86_64-linux-android
#   - cargo install cargo-ndk
set -euo pipefail

CORE_DIR="$(cd "$(dirname "$0")" && pwd)"
APP_DIR="$CORE_DIR/../android/app"
OUT_KOTLIN="$APP_DIR/src/main/kotlin"
FEATURES="${FEATURES:-mobile-default}"
ABIS="${ABIS:-arm64-v8a x86_64}"

# Normalize NDK env: different build systems look for different variables,
# and cmake needs the NDK's bundled make on PATH.
if [ -n "${ANDROID_NDK_HOME:-}" ] || [ -n "${ANDROID_NDK:-}" ] || [ -n "${NDK_ROOT:-}" ]; then
  NDK_DIR="${ANDROID_NDK_HOME:-${ANDROID_NDK:-${NDK_ROOT:-}}}"
else
  # Common Homebrew / Android Studio locations.
  for d in /opt/homebrew/share/android-commandlinetools/ndk/* \
           "$HOME/Library/Android/sdk/ndk/"*; do
    [ -d "$d" ] && NDK_DIR="$d"
  done
fi
if [ -z "${NDK_DIR:-}" ]; then
  echo "error: no Android NDK found (set ANDROID_NDK_HOME)" >&2
  exit 1
fi
export ANDROID_NDK_HOME="$NDK_DIR" ANDROID_NDK="$NDK_DIR" NDK_ROOT="$NDK_DIR" ANDROID_NDK_ROOT="$NDK_DIR"
NDK_PREBUILT="$(find "$NDK_DIR/prebuilt" -maxdepth 1 -type d -name 'darwin-*' | head -1)"
[ -n "$NDK_PREBUILT" ] && export PATH="$NDK_PREBUILT/bin:$PATH"
echo "==> using NDK at $NDK_DIR"

cd "$CORE_DIR"

# Homebrew's rustc does not include rustup-managed cross-target standard
# libraries. Prefer the active rustup compiler when it is available so the
# script works on machines that have both toolchains installed.
if command -v rustup >/dev/null 2>&1; then
  RUSTUP_RUSTC="$(rustup which rustc 2>/dev/null || true)"
  [ -x "$RUSTUP_RUSTC" ] && export RUSTC="$RUSTUP_RUSTC"
fi

echo "==> cargo ndk: building core ($FEATURES) for $ABIS"
TARGET_ARGS=""
for abi in $ABIS; do
  case "$abi" in
    arm64-v8a) TARGET_ARGS="$TARGET_ARGS -t aarch64-linux-android" ;;
    x86_64)    TARGET_ARGS="$TARGET_ARGS -t x86_64-linux-android" ;;
    *) echo "unknown ABI $abi" >&2; exit 1 ;;
  esac
done

# shellcheck disable=SC2086
# API 28: vendored llama.cpp uses POSIX_MADV_* (Bionic gates them at 28).
# (cargo-ndk 4.x uses -P for platform; -p means package.)
cargo ndk $TARGET_ARGS -P "${ANDROID_API:-28}" -o "$APP_DIR/src/main/jniLibs" \
  build --release --features "$FEATURES"

# The release profile strips the library, which removes UniFFI's metadata
# section — build an unstripped debug lib just for binding generation.
echo "==> packaging libc++_shared.so (the C++ libs link it dynamically)"
for target_triple in aarch64-linux-android x86_64-linux-android; do
  abi_dir="arm64-v8a"
  [ "$target_triple" = "x86_64-linux-android" ] && abi_dir="x86_64"
  src="$(find "$NDK_DIR/toolchains/llvm/prebuilt" \
    -path "*/sysroot/usr/lib/$target_triple/libc++_shared.so" -print -quit)"
  if [ -n "$src" ]; then
    mkdir -p "$APP_DIR/src/main/jniLibs/$abi_dir"
    cp "$src" "$APP_DIR/src/main/jniLibs/$abi_dir/libc++_shared.so"
  else
    echo "warning: libc++_shared.so not found for $target_triple" >&2
  fi
done

echo "==> building debug lib for metadata"
# shellcheck disable=SC2086
cargo ndk $TARGET_ARGS -P "${ANDROID_API:-28}" -o /tmp/ow-bindgen-libs \
  build --features "$FEATURES"

echo "==> generating Kotlin bindings"
STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT
# Any one of the built debug .so files works as the metadata source.
FIRST_SO="$(find /tmp/ow-bindgen-libs -name 'libopenwhisper_mobile.so' | head -1)"
cargo run --quiet --bin uniffi-bindgen -- \
  generate --library "$FIRST_SO" --language kotlin --out-dir "$STAGING"

rm -rf "$OUT_KOTLIN/uniffi"
mkdir -p "$OUT_KOTLIN"
cp -R "$STAGING/uniffi" "$OUT_KOTLIN/uniffi"

echo "==> done. Open mobile/android in Android Studio and sync."
