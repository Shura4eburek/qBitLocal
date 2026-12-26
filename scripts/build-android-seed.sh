#!/usr/bin/env bash
# Cross-compiles qbl-seed for aarch64-linux-android (Termux) in Docker.
# Usage: scripts/build-android-seed.sh [--push]
#   --push  adb push the binary to /sdcard/Download/qbl-seed
set -euo pipefail
tick(){ echo "@@build $*"; [ -n "${SHIRABE_TICKS:-}" ] && echo "@@build $*" >> "$SHIRABE_TICKS"; true; }

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE=qbl-android-build
PUSH=0
[ "${1:-}" = "--push" ] && PUSH=1
TOTAL=$((2 + PUSH))
OUT="$ROOT/target/aarch64-linux-android/release/qbl-seed"

tick start total=$TOTAL "qbl-seed android"
tick step 1/$TOTAL "docker image"
docker build -t "$IMAGE" "$ROOT/scripts/android" || { tick fail "docker build"; exit 1; }

tick step 2/$TOTAL "cargo ndk build"
# MSYS_NO_PATHCONV keeps Git Bash from rewriting the container paths on Windows.
MSYS_NO_PATHCONV=1 docker run --rm \
    -v "$ROOT:/src" \
    -v qbl-android-cargo:/cargo \
    -v qbl-android-target:/target \
    -e CARGO_TARGET_DIR=/target \
    "$IMAGE" bash -c '
        set -e
        cargo ndk -t arm64-v8a --platform 28 build --release -p qbl-tools --bin qbl-seed
        mkdir -p /src/target/aarch64-linux-android/release
        cp /target/aarch64-linux-android/release/qbl-seed /src/target/aarch64-linux-android/release/qbl-seed
    ' || { tick fail "cargo ndk build"; exit 1; }
ls -l "$OUT"

if [ $PUSH -eq 1 ]; then
    tick step 3/$TOTAL "adb push"
    LOCAL_OUT="$(cygpath -w "$OUT" 2>/dev/null || echo "$OUT")"
    MSYS_NO_PATHCONV=1 adb push "$LOCAL_OUT" /sdcard/Download/qbl-seed || { tick fail "adb push"; exit 1; }
fi
tick ok
