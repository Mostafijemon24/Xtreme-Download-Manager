#!/usr/bin/env bash
# Puts the Python, QuickJS, FFmpeg and FFprobe programs into the Android app so
# yt-dlp and video conversion work without anything else installed.
#
# Usage: bash scripts/android-bundle-tools.sh [arm64|all]
#   arm64 (default) — phone / emulator only; keeps the APK smaller
#   all             — arm64 + armv7 + x86 + x86_64
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MODE="${1:-arm64}"
CACHE="${XDM_ANDROID_CACHE:-/tmp/xdm-android}"
VER="${YOUTUBEDL_ANDROID_VERSION:-0.18.1}"
BASE="https://repo1.maven.org/maven2/io/github/junkfood02/youtubedl-android"
JNI="$ROOT/gen/android/app/src/main/jniLibs"
ASSETS="$ROOT/gen/android/app/src/main/assets/tools"

case "$MODE" in
  arm64) ABIS=(arm64-v8a) ;;
  all)   ABIS=(arm64-v8a armeabi-v7a x86 x86_64) ;;
  *) echo "usage: $0 [arm64|all]"; exit 2 ;;
esac

mkdir -p "$CACHE" "$ASSETS"
cd "$CACHE"

fetch() {
  local name="$1"
  local aar="${name}-${VER}.aar"
  if [[ ! -f "$aar" ]]; then
    echo "downloading $name ${VER}..."
    curl -fL --retry 3 -o "$aar" "${BASE}/${name}/${VER}/${name}-${VER}.aar"
    curl -fL -o "$aar.sha1" "${BASE}/${name}/${VER}/${name}-${VER}.aar.sha1"
    local got want
    got=$(shasum -a 1 "$aar" | awk '{print $1}')
    want=$(tr -d ' \n\r' < "$aar.sha1")
    [[ "$got" == "$want" ]] || { echo "checksum failed for $aar"; exit 1; }
  fi
}

fetch library
fetch ffmpeg

# Starters and zip payloads go next to the Rust library, under jniLibs.
rm -rf "$JNI"
for abi in "${ABIS[@]}"; do
  mkdir -p "$JNI/$abi"
  for aar in "library-${VER}.aar" "ffmpeg-${VER}.aar"; do
    unzip -qo -j "$aar" "jni/$abi/*" -d "$JNI/$abi"
  done
  # The zip payloads must keep the .so suffix so Android unpacks them into the
  # native-library folder; our Rust side then unzips them into app storage.
  echo "  $abi: $(ls "$JNI/$abi" | tr '\n' ' ')"
done

# The official yt-dlp Python program (one file for every processor).
if [[ ! -f "$ASSETS/yt-dlp" ]]; then
  echo "downloading yt-dlp…"
  curl -fL --retry 3 -o "$ASSETS/yt-dlp" \
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp"
  curl -fL -o "$ASSETS/yt-dlp.sha256sums" \
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/SHA2-256SUMS"
  want=$(awk '$2=="yt-dlp"{print $1; exit}' "$ASSETS/yt-dlp.sha256sums")
  got=$(shasum -a 256 "$ASSETS/yt-dlp" | awk '{print $1}')
  [[ -n "$want" && "$got" == "$want" ]] || { echo "yt-dlp checksum failed"; exit 1; }
fi
cp -f "$ASSETS/yt-dlp" "$ASSETS/yt-dlp" 2>/dev/null || true
# Keep a copy next to the script cache too, for the install step that runs in the app.
cp -f "$CACHE/library-${VER}.aar" "$CACHE/" >/dev/null 2>&1 || true

# Record what we bundled so CREDITS and the APK can show it.
cat > "$ASSETS/SOURCES.txt" <<EOF
Python 3.12 + QuickJS and FFmpeg/FFprobe come from youtubedl-android ${VER}
(https://github.com/yausername/youtubedl-android), GPL-3.0.
yt-dlp is the official release (Unlicense): https://github.com/yt-dlp/yt-dlp
EOF

echo "bundled into $JNI (${#ABIS[@]} ABI) and $ASSETS/yt-dlp"
du -sh "$JNI" "$ASSETS/yt-dlp" | awk '{print " ", $0}'
