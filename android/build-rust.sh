#!/usr/bin/env bash
# Builds the engine for Android (arm64) and puts it where Gradle picks it up.
# Needs the NDK (ANDROID_NDK_HOME) and `rustup target add aarch64-linux-android`.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ndk="${ANDROID_NDK_HOME:-/opt/android/sdk/ndk/27.2.12479018}"
bin="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
[ -d "$bin" ] || bin="$ndk/toolchains/llvm/prebuilt/windows-x86_64/bin"
export PATH="$bin:$PATH"
export CC_aarch64_linux_android=aarch64-linux-android29-clang
export AR_aarch64_linux_android=llvm-ar
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=aarch64-linux-android29-clang
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$here/../target-android}"
# Keep Android's native library compact without changing the desktop build profile.
export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-fat}"
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-1}"
# NDK r27 needs explicit ELF alignment for devices using 16 KiB memory pages.
cargo rustc --locked --release -p ttjni --target aarch64-linux-android -- \
  -C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-Wl,-z,common-page-size=16384
mkdir -p "$here/app/src/main/jniLibs/arm64-v8a"
cp "$CARGO_TARGET_DIR/aarch64-linux-android/release/libttjni.so" "$here/app/src/main/jniLibs/arm64-v8a/"
ls -la "$here/app/src/main/jniLibs/arm64-v8a/libttjni.so"
