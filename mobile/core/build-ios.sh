#!/usr/bin/env bash
# Build the shared Rust core for iOS and wire it into the Xcode project:
#   1. Builds libopenwhisper_mobile.a for device + simulator (static, so the
#      app binary carries it — required for App Store distribution).
#   2. Generates Swift bindings + FFI header/modulemap into
#      mobile/ios/OpenWhisper/Generated/ (referenced by project.yml).
#   3. Packages both static libs into OpenWhisperCore.xcframework.
#
# Prerequisites:
#   - Xcode with iOS SDKs
#   - rustup target add aarch64-apple-ios aarch64-apple-ios-sim
#   - XcodeGen (brew install xcodegen) to regenerate the project
set -euo pipefail

CORE_DIR="$(cd "$(dirname "$0")" && pwd)"
IOS_DIR="$CORE_DIR/../ios"
GEN_DIR="$IOS_DIR/OpenWhisper/Generated"
INCLUDE_DIR="$GEN_DIR/include"
FW_DIR="$IOS_DIR/OpenWhisper/Frameworks"
FEATURES="${FEATURES:-mobile-default}"

cd "$CORE_DIR"

# Prefer the rustup-managed compiler when it is available. Homebrew's rustc
# may be first on PATH but does not carry the installed iOS target libraries.
if command -v rustup >/dev/null 2>&1; then
  RUSTUP_RUSTC="$(rustup which rustc 2>/dev/null || true)"
  [ -x "$RUSTUP_RUSTC" ] && export RUSTC="$RUSTUP_RUSTC"
fi

# GGML's quantized kernels use large stack frames, which pull in the
# compiler-rt builtin ___chkstk_darwin. Rust's iOS targets don't link
# clang_rt automatically — add Xcode's copy explicitly.
CLANG_RT_DIR="$(dirname "$(find /Applications/Xcode.app/Contents/Developer/Toolchains \
  -name 'libclang_rt.ios.a' 2>/dev/null | head -1)")"
if [ -z "$CLANG_RT_DIR" ] || [ ! -d "$CLANG_RT_DIR" ]; then
  echo "error: libclang_rt.ios.a not found under Xcode toolchains" >&2
  exit 1
fi
echo "==> clang_rt dir: $CLANG_RT_DIR"

echo "==> building core ($FEATURES) for iOS device + simulator"
for target in aarch64-apple-ios aarch64-apple-ios-sim; do
  rustup target add "$target"
  if [ "$target" = "aarch64-apple-ios-sim" ]; then
    RT="$CLANG_RT_DIR/libclang_rt.iossim.a"
  else
    RT="$CLANG_RT_DIR/libclang_rt.ios.a"
  fi
  RUSTFLAGS="-C link-arg=$RT" cargo build --release --features "$FEATURES" --target "$target"
done

DEVICE_LIB="target/aarch64-apple-ios/release/libopenwhisper_mobile.a"
SIM_LIB="target/aarch64-apple-ios-sim/release/libopenwhisper_mobile.a"

echo "==> generating Swift bindings"
STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT
cargo run --quiet --bin uniffi-bindgen -- \
  generate --library "$DEVICE_LIB" --language swift --out-dir "$STAGING"

mkdir -p "$GEN_DIR" "$INCLUDE_DIR" "$FW_DIR"
# With a staticlib input, uniffi-bindgen writes flat into the out-dir
# (dylib input nests under swift/); find the files either way.
cp "$(find "$STAGING" -name 'openwhisper_mobile.swift' | head -1)" "$GEN_DIR/"

# Swift needs the FFI modulemap named module.modulemap on the include path.
cp "$(find "$STAGING" -name 'openwhisper_mobileFFI.h' | head -1)" "$INCLUDE_DIR/"
cp "$(find "$STAGING" -name 'openwhisper_mobileFFI.modulemap' | head -1)" \
  "$INCLUDE_DIR/module.modulemap"

echo "==> packaging OpenWhisperCore.xcframework"
rm -rf "$FW_DIR/OpenWhisperCore.xcframework"

for variant in device sim; do
  hdr="$STAGING/$variant-headers"
  mkdir -p "$hdr"
  cp "$(find "$STAGING" -name 'openwhisper_mobileFFI.h' | head -1)" "$hdr/"
  cp "$(find "$STAGING" -name 'openwhisper_mobileFFI.modulemap' | head -1)" "$hdr/module.modulemap"
done

xcodebuild -create-xcframework \
  -library "$DEVICE_LIB" -headers "$STAGING/device-headers" \
  -library "$SIM_LIB"    -headers "$STAGING/sim-headers" \
  -output "$FW_DIR/OpenWhisperCore.xcframework"

echo "==> done. Regenerate the Xcode project:"
echo "      cd $IOS_DIR && xcodegen generate"
echo "    Then open OpenWhisper.xcodeproj."
