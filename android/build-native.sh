#!/usr/bin/env bash
set -euo pipefail

directory=$(cd "$(dirname "$0")" && pwd)
out=${1:?Pass the output directory for the Android ABI libraries.}
ndk=${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-${ANDROID_HOME:-}/ndk/27.2.12479018}}
case "$(uname -s)" in
    Linux) machine=linux-x86_64 ;;
    Darwin) machine=darwin-x86_64 ;;
    *) echo 'Use Linux or macOS to build the Android keypad.' >&2; exit 1 ;;
esac
tools="$ndk/toolchains/llvm/prebuilt/$machine/bin"
cargo_target_dir=${CARGO_TARGET_DIR:-$directory/native/target}
cargo_target_dir=$(mkdir -p "$cargo_target_dir" && cd "$cargo_target_dir" && pwd)
export CARGO_TARGET_DIR="$cargo_target_dir"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$tools/aarch64-linux-android23-clang"
export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER="$tools/armv7a-linux-androideabi23-clang"
export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$tools/x86_64-linux-android23-clang"
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,-z,max-page-size=16384"
[[ -x "$CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER" ]] || {
    echo 'Install Android NDK 27.2.12479018 and set ANDROID_NDK_HOME.' >&2
    exit 1
}
for target in aarch64-linux-android armv7-linux-androideabi x86_64-linux-android; do
    case "$target" in
        aarch64*) abi=arm64-v8a ;;
        armv7*) abi=armeabi-v7a ;;
        *) abi=x86_64 ;;
    esac
    cargo build --manifest-path "$directory/native/Cargo.toml" --locked --release --target "$target"
    mkdir -p "$out/$abi"
    cp "$CARGO_TARGET_DIR/$target/release/libroomguard_android.so" "$out/$abi/"
done
