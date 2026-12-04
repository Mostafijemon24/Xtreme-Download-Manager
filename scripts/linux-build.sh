#!/usr/bin/env bash
# Runs INSIDE the Linux build container (see scripts/linux-docker-build.sh).
# Copies the source in, then: tests, the app's own self-test in a virtual display,
# the packages, and a check of what the .deb installs.
#
#   /src   the project (read-only)        /out   results (packages, reports)
#
# XDM_STEPS chooses what to run (default: all):  test selftest bundle verify
set -euo pipefail

SRC=${XDM_SRC:-/src}
OUT=${XDM_OUT:-/out}
STEPS=" ${XDM_STEPS:-test selftest bundle verify} "
BUNDLES=${XDM_BUNDLES:-deb,rpm,appimage}
want() { [[ "$STEPS" == *" $1 "* ]]; }
say() { printf '\n=== %s ===\n' "$*"; }

mkdir -p /work "$OUT"
# Secrets and other platforms' build output stay outside the container.
tar -C "$SRC" \
  --exclude=./target --exclude=./node_modules --exclude=./keys --exclude=./license-server/dev-data \
  --exclude=./extension/signing --exclude=./shots --exclude=./dist --exclude=./gen \
  -cf - . | tar -C /work -xf -
cd /work

say "tools"
uname -m; rustc --version; node --version; ffmpeg -version | head -1

say "interface and extension"
npm ci --no-audit --no-fund
npm run build
node extension/build.mjs

# WebKitGTK inside a container: no GPU, and no user namespaces for its sandbox.
export WEBKIT_DISABLE_COMPOSITING_MODE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1

if want test; then
  say "tests"
  cargo test --workspace 2>&1 | tee "$OUT/tests.log" | grep -E "^test result|^running|FAILED|failed|panicked|error(\[|:)" || true
  grep -q "test result: FAILED" "$OUT/tests.log" && { echo "TESTS FAILED"; exit 1; }
  grep -c "^test result: ok" "$OUT/tests.log"
fi

if want selftest; then
  say "self-test (the real window, in a virtual display)"
  cargo build 2>&1 | tail -2
  rm -f "$OUT/selftest.json"
  set +e
  dbus-run-session -- xvfb-run -a -s "-screen 0 1440x900x24" "${CARGO_TARGET_DIR:-target}/debug/xdm" --self-test "$OUT/selftest.json" > "$OUT/selftest.log" 2>&1
  code=$?
  set -e
  echo "self-test exit code: $code"
  python3 - "$OUT/selftest.json" <<'PY' || true
import json, sys
try:
    steps = json.load(open(sys.argv[1]))["steps"]
except Exception as e:
    print("no self-test report:", e); sys.exit(1)
bad = [s for s in steps if not s.get("passed")]
print(f"{len(steps) - len(bad)}/{len(steps)} steps passed")
for s in bad:
    print("FAILED:", s.get("step"), "-", str(s.get("detail"))[:300])
PY
fi

if want connect; then
  # Not in the default steps: it downloads a Chromium (about 300 MB) into the container.
  say "the browser extension connects by itself (real Chromium, real app)"
  mkdir -p /opt/pw && (cd /opt/pw && npm init -y > /dev/null && npm i --no-audit --no-fund playwright-core > /dev/null)
  export PLAYWRIGHT_BROWSERS_PATH=/opt/pw/browsers
  apt-get update > /dev/null
  (cd /opt/pw && npx playwright-core install --with-deps chromium > "$OUT/chromium-install.log" 2>&1) || tail -5 "$OUT/chromium-install.log"
  chrome=$(find "$PLAYWRIGHT_BROWSERS_PATH" -type f -name chrome | grep -v headless_shell | head -1)
  echo "Chromium: ${chrome:-not installed}"
  [ -x "${CARGO_TARGET_DIR:-target}/debug/xdm" ] || cargo build 2>&1 | tail -1
  set +e
  XDM_TEST_PLAYWRIGHT=/opt/pw XDM_TEST_CHROMIUM="$chrome" XDM_TEST_BIN="${CARGO_TARGET_DIR:-target}/debug/xdm" XDM_TEST_OUT="$OUT/extension-connect.json" \
    dbus-run-session -- xvfb-run -a -s "-screen 0 1440x900x24" node scripts/extension-connect-test.mjs 2>&1 | tee "$OUT/extension-connect.log" | tail -14
  set -e
fi

if want bundle; then
  target_dir=${CARGO_TARGET_DIR:-target}
  mkdir -p "$OUT/packages"
  collect() { find "$target_dir/release/bundle" -maxdepth 2 -type f \( -name '*.deb' -o -name '*.rpm' -o -name '*.AppImage' -o -name '*.sig' \) -exec cp -v {} "$OUT/packages/" \; ; }
  main=$(echo "$BUNDLES" | tr ',' '\n' | grep -v '^appimage$' | paste -sd, -)
  if [ -n "$main" ]; then
    say "packages ($main)"
    npx tauri build --bundles "$main" 2>&1 | tail -12
    collect
  fi
  if [[ ",$BUNDLES," == *",appimage,"* ]]; then
    say "package (appimage)"
    # AppImage tooling can't mount itself inside a container, and its helper programs
    # don't run under CPU emulation. A failure here doesn't stop the other packages.
    export APPIMAGE_EXTRACT_AND_RUN=1 NO_STRIP=1
    if npx tauri build --bundles appimage > "$OUT/appimage.log" 2>&1; then
      collect
    else
      echo "AppImage was NOT built (see appimage.log):"; tail -3 "$OUT/appimage.log"
    fi
  fi
fi

if want verify; then
  say "what the .deb installs"
  deb=$(ls "$OUT"/packages/*.deb | head -1)
  dpkg-deb -c "$deb" | grep -E "native-messaging-hosts|usr/bin/|\.desktop" || true
  apt-get install -y --no-install-recommends "$deb" > "$OUT/deb-install.log" 2>&1 && echo "installed: $(dpkg-query -W -f='${Package} ${Version} ${Architecture}' xdm)"
  for f in /etc/opt/chrome/native-messaging-hosts /etc/chromium/native-messaging-hosts /etc/opt/edge/native-messaging-hosts /usr/lib/mozilla/native-messaging-hosts; do
    test -f "$f/com.xdmmanager.host.json" && echo "ok  $f"
  done
  # Speak to the installed program the way a browser does, with the app closed and
  # autostart off: it must answer the greeting itself.
  mkdir -p "$HOME/.local/share/XDM" && echo '{"autostart": false}' > "$HOME/.local/share/XDM/host.json"
  python3 - <<'PY'
import json, struct, subprocess
msg = json.dumps({"type": "hello", "browser": "chrome", "extension_version": "1.0.0"}).encode()
p = subprocess.Popen(["/usr/bin/xdm", "chrome-extension://eoegleljilhhmnfbbibbjeekkfomplfa/"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
p.stdin.write(struct.pack("=I", len(msg)) + msg); p.stdin.flush()
n = struct.unpack("=I", p.stdout.read(4))[0]
reply = json.loads(p.stdout.read(n))
p.stdin.close(); p.wait(timeout=10)
assert reply["type"] == "hello_ack" and reply["app_running"] is False, reply
print("ok  installed native host answers a browser greeting:", reply["type"], "app_version", reply["app_version"])
PY
fi

say "done"
ls -la "$OUT" "$OUT/packages" 2>/dev/null || true
