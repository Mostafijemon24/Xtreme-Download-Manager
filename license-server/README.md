# XDM licence server

Licensing backend for the XDM desktop app. A single Rust binary with an
embedded SQLite database. It provides:

* the **device API** (`/v1/*`) used by the desktop app: activate, validate,
  transfer, deactivate, trial, history, diagnostics, updates;
* the **admin dashboard** (`/admin`): licences, customers, subscriptions,
  releases, diagnostics, audit log;
* a **Rust library** (`license_server`) with the server, the signed-request
  client (`client::LicenseClient`) and the entitlement protocol (`proto`).

## Product rules enforced

* **One licence = one active device.** Every state change runs in a
  `BEGIN IMMEDIATE` SQLite transaction, and the database itself enforces it
  with a partial unique index on `activations(license_id) WHERE status = 'active'`.
  A second device gets HTTP 409 `already_active`: *"This license is already
  activated on another device. Transfer your license to continue."*
* **Transfer** needs the licence key *and* the customer email the licence was
  issued to (case-insensitive). The old activation becomes `transferred` and
  the new one is created in the same transaction. The old device's next
  `/v1/validate` returns 403 `transferred`. Customers can transfer at most 10
  times per licence in 30 days (`transfer_limit`); support can always reset
  the device from the dashboard.
* **Device identity:** each device has its own Ed25519 key pair;
  `device_id = hex(sha256(public_key))[..32]`. Every `/v1` POST is signed
  (`X-DP-Timestamp`, `X-DP-Nonce`, `X-DP-Signature` over
  `METHOD\nPATH\nTIMESTAMP\nNONCE\nhex(sha256(body))`). Requests more than 300 s
  off the server clock fail with `clock_skew`; a reused nonce fails with
  `replay`; a bad signature fails with `bad_signature`.
* **Entitlements** are signed by the server's Ed25519 key and expire after
  `token_ttl_secs` (3 days by default, never past the licence expiry), so
  devices must revalidate regularly.
* **Licence keys** look like `XDMM-XXXXX-XXXXX-XXXXX-XXXXX` (Crockford base32,
  90 random bits, 2-character checksum in the last group). The database stores
  only `sha256(pepper || key)` and the last 4 characters. The admin sees a key
  exactly once, when it is created.
* **Audit log** of every activation, rejection, transfer, deactivation,
  revocation and admin action, with IP, device id and details.

## Data directory

| File                 | What it is                                                        |
|----------------------|-------------------------------------------------------------------|
| `license.db` (+ `-wal`, `-shm`) | SQLite database                                        |
| `server_signing.key` | Ed25519 entitlement signing key (hex, mode 0600). **Secret.**     |
| `key_pepper.secret`  | Pepper used to hash licence keys (hex, mode 0600). **Secret.**    |

Both secrets are generated on first run. **If you lose `server_signing.key`,
every installed app will reject new entitlements** (you would have to ship a new
public key). **If you lose `key_pepper.secret`, no existing licence key can be
looked up any more.** Back them up together with the database, and keep the
backups encrypted.

## Command line

```sh
# first run: create the owner account (password via env keeps it out of shell history)
DP_ADMIN_PASSWORD='a long random passphrase' \
  license-server create-admin --data /srv/dp-license --user alice --role owner

# more admins: --role admin (full access) or --role support (read-only)
license-server create-admin --data /srv/dp-license --user bob --password '...' --role support

# issue a licence from a script (prints the key once)
license-server create-license --data /srv/dp-license --type annual --email buyer@example.com
license-server create-license --data /srv/dp-license --type lifetime --email buyer@example.com
license-server create-license --data /srv/dp-license --type monthly --email buyer@example.com --days 31

# print the public key to embed in the desktop app
license-server public-key --data /srv/dp-license

# run the server
license-server serve --data /srv/dp-license --listen 127.0.0.1:8787 --trust-proxy
```

`serve` options: `--rate-limit N` (requests per minute per client IP on `/v1/*`,
default 60, 0 disables), `--token-ttl-secs N` (default 259200),
`--trust-proxy` (take the client IP from the right-most `X-Forwarded-For`
entry; use **only** when the server is reachable exclusively through your proxy),
`--insecure-cookies` (do not mark admin cookies `Secure`; local HTTP
development only). Environment fallbacks: `DP_DATA_DIR`, `DP_LISTEN`,
`DP_RATE_LIMIT`, `DP_TOKEN_TTL_SECS`, `DP_ADMIN_PASSWORD`.

Licence types and default validity: `lifetime` (never expires), `annual`
(365 days), `monthly` and `subscription` (30 days), `trial` (14 days).

## Deployment

**The server must run behind HTTPS in production.** It speaks plain HTTP and
expects a TLS-terminating reverse proxy in front of it. Bind it to
`127.0.0.1` (or a private Docker network) so it is never reachable directly.

### Caddy (automatic certificates)

```caddyfile
license.example.com {
    encode gzip
    reverse_proxy 127.0.0.1:8787
    header Strict-Transport-Security "max-age=31536000; includeSubDomains"
}
```

Caddy sets `X-Forwarded-For` for you; run the server with `--trust-proxy`.

### nginx

```nginx
server {
    listen 443 ssl http2;
    server_name license.example.com;
    ssl_certificate     /etc/letsencrypt/live/license.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/license.example.com/privkey.pem;
    add_header Strict-Transport-Security "max-age=31536000; includeSubDomains" always;
    client_max_body_size 128k;

    location / {
        proxy_pass http://127.0.0.1:8787;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $remote_addr;   # overwrite, don't append
        proxy_set_header X-Forwarded-Proto https;
    }
}
```

Consider restricting `/admin` to your office/VPN IPs at the proxy
(`allow ...; deny all;` in a `location /admin` block).

### Docker

```sh
cd app/license-server
docker build -t xdm-license-server .
mkdir -p /srv/dp-license && sudo chown 10001:10001 /srv/dp-license
docker run --rm -v /srv/dp-license:/data xdm-license-server \
  create-admin --user alice --password '...' --role owner
docker run -d --name dp-license --restart unless-stopped \
  -p 127.0.0.1:8787:8787 -v /srv/dp-license:/data xdm-license-server
docker run --rm -v /srv/dp-license:/data xdm-license-server public-key
```

The image runs `serve --trust-proxy` as an unprivileged user with `/data` as
its data directory.

### systemd (without Docker)

```ini
[Unit]
Description=XDM licence server
After=network.target

[Service]
User=dplicense
ExecStart=/usr/local/bin/license-server serve --data /srv/dp-license --listen 127.0.0.1:8787 --trust-proxy
Restart=on-failure
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/srv/dp-license
PrivateTmp=true

[Install]
WantedBy=multi-user.target
```

Run a single server process per data directory.

## Backups

The database runs in WAL mode, so do not just copy `license.db` while the
server is running. Use SQLite's online backup:

```sh
sqlite3 /srv/dp-license/license.db ".backup '/backups/license-$(date +%F).db'"
cp /srv/dp-license/server_signing.key /srv/dp-license/key_pepper.secret /backups/  # once; they never change
```

Run it daily (cron/systemd timer), encrypt the backups (e.g. `age` or `gpg`),
copy them off the host, and test a restore now and then: stop the server,
put the `.db` file and both secrets in an empty data directory, start it, and
check that `license-server public-key` prints the same key as before.

## Putting the public key into the desktop app

The desktop app pins the server's entitlement public key at build time from
`app/config/license.json`:

```json
{
  "server_url": "https://license.example.com",
  "public_key": "<output of: license-server public-key --data /srv/dp-license>"
}
```

1. Deploy the server and create the data directory (first run generates the key).
2. Run `license-server public-key --data DIR` and paste the value into
   `public_key`; set `server_url` to the public HTTPS URL (no trailing slash; a
   path prefix such as `https://example.com/license` is fine — requests are
   signed over the API path `/v1/...`, not the full URL).
3. Build the release. Never fetch the public key from the server at runtime:
   pinning it is what makes forged entitlements impossible.

The same server also serves updates: add releases in **Admin → Releases**
(version, target `darwin`/`windows`/`linux`, arch `x86_64`/`aarch64`/...,
download URL, contents of the Tauri `.sig` file) and point the Tauri updater
endpoint at `https://license.example.com/v1/updates/{{target}}/{{arch}}/{{current_version}}`.
It answers with the newest published release newer than `current_version`, or
204 when the app is up to date.

## HTTP API summary

Errors are always `{"error": "<code>", "message": "<sentence for the user>"}`.

| Endpoint | Body | Success |
|---|---|---|
| `POST /v1/activate` | `license_key, device_public_key, device_name, platform, app_version` | `{entitlement}` |
| `POST /v1/validate` | `device_public_key, activation_id` | `{entitlement}` |
| `POST /v1/transfer` | `license_key, email, device_public_key, device_name, platform, app_version` | `{entitlement, previous_device}` |
| `POST /v1/deactivate` | `device_public_key, activation_id` | `{ok: true}` |
| `POST /v1/trial` | `device_public_key, device_name, platform, app_version, email?` | `{entitlement, license_key}` |
| `POST /v1/history` | `device_public_key, activation_id` | `{activations: [...]}` |
| `POST /v1/diagnostics` | `app_version, platform, consent: true, report` (unsigned, anonymous) | `{ok, id}` |
| `GET /v1/public-key` | | `{public_key}` |
| `GET /v1/updates/{target}/{arch}/{current_version}` | | Tauri updater JSON or 204 |
| `GET /healthz` | | `ok` |

Error codes: `already_active` (409), `transferred`, `revoked`, `expired`,
`deactivated`, `ownership_failed` (403), `invalid_key`, `activation_not_found`
(404), `malformed_key`, `bad_request`, `consent_required` (400), `trial_used`
(409), `clock_skew`, `replay`, `bad_signature` (401), `rate_limited`,
`transfer_limit` (429), `internal` (500). Constants are in
`license_server::proto::codes`.

## Development

```sh
cd app
cargo test -p license-server      # unit + end-to-end tests over real HTTP
cargo clippy -p license-server --all-targets
cargo run -p license-server -- serve --data ./dev-data --insecure-cookies
```
