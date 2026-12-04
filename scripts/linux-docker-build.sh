#!/usr/bin/env bash
# Build, test and package XDM for Linux from any computer with Docker.
#
#   scripts/linux-docker-build.sh            # x86_64 (most PCs)
#   scripts/linux-docker-build.sh arm64      # ARM computers
#
# Results land in target/linux/<arch>/out: packages/ (.deb .rpm .AppImage), tests.log,
# selftest.json. The build cache lives beside it, so a second run is quick.
#
# Choose steps with XDM_STEPS="test selftest bundle verify" (default: all).
# The updater signing key, if keys/updater.key exists, is passed to the build through
# the environment only; it is never copied into the container's files or printed.
set -euo pipefail

ARCH=${1:-amd64}
APP=$(cd "$(dirname "$0")/.." && pwd)
BASE="$APP/target/linux/$ARCH"
IMAGE="xdm-linux-build:$ARCH"
mkdir -p "$BASE/out" "$BASE/target" "$BASE/cargo-registry"

docker build --platform "linux/$ARCH" -t "$IMAGE" -f "$APP/installers/linux/Dockerfile.build" "$APP/installers/linux"

if [ -f "$APP/keys/updater.key" ]; then
  TAURI_SIGNING_PRIVATE_KEY="$(cat "$APP/keys/updater.key")"
  export TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD=""
fi

exec docker run --rm --platform "linux/$ARCH" --init --shm-size=1g \
  -e TAURI_SIGNING_PRIVATE_KEY -e TAURI_SIGNING_PRIVATE_KEY_PASSWORD \
  -e XDM_STEPS -e XDM_BUNDLES -e CARGO_TARGET_DIR=/target -e CARGO_BUILD_JOBS \
  -v "$APP:/src:ro" \
  --tmpfs /src/keys --tmpfs /src/license-server/dev-data --tmpfs /src/extension/signing \
  -v "$BASE/out:/out" \
  -v "$BASE/target:/target" \
  -v "$BASE/cargo-registry:/opt/cargo/registry" \
  "$IMAGE" bash /src/scripts/linux-build.sh
