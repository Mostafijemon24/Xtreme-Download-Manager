#!/bin/bash
# Double-click to run the local development licence server for XDM.
# Production servers are deployed separately (see license-server/README.md).
cd "$(dirname "$0")/.."
if [ ! -x target/debug/license-server ]; then
  cargo build -p license-server || exit 1
fi
echo "XDM licence server running at http://127.0.0.1:8787 (admin: /admin)"
echo "Credentials: license-server/dev-data/DEV-CREDENTIALS.txt"
exec target/debug/license-server serve --data license-server/dev-data --listen 127.0.0.1:8787 --insecure-cookies
