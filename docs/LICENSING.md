# Licensing in XDM: switched off now, ready for later

## Current release: open access
`config/license.json` (compiled into the app):

```json
{ "license_system_enabled": false, "free_trial_enabled": false, "license_required": false, "server_url": "", "public_key": "" }
```

With `license_system_enabled: false`:
- No licence screen, key field, licence chip or licence settings are shown.
- No licence-server request is made. `LicenseManager::requests_made()` stays 0; the self-test and the `open_access_by_default` test check this.
- No device key is created and the Keychain isn't touched.
- No trial clock starts, and nothing expires.
- Every feature is available. `require_entitled()` always allows, and the browser extension is told the app is licensed.

The licensing code is still there, dormant and tested: `src/license.rs` (client), `license-server/` (server and admin dashboard), and `ui/License.tsx` (screens).

## Switching it on in a future release
1. Deploy the licence server behind HTTPS (`license-server/README.md`): `license-server serve --data /srv/xdm-license --listen 127.0.0.1:8787 --trust-proxy`, with Caddy or nginx in front.
2. Create the owner account: `license-server create-admin --data /srv/xdm-license --user you --role owner`.
3. Get its public key: `license-server public-key --data /srv/xdm-license`.
4. Edit `config/license.json`:
   ```json
   { "license_system_enabled": true, "free_trial_enabled": true, "license_required": true,
     "server_url": "https://licensing.your-domain.com", "public_key": "<the key from step 3>" }
   ```
   - Set `free_trial_enabled` to `false` if you don't want the 14-day trial.
   - Set `license_required` to `false` if you want licences without locking features.
5. Rebuild and release. The licence chip, licence dialog (activate, trial, transfer, deactivate, history) and the "Licence server" settings tab then appear automatically, and checks run at startup and every 6 hours.

What the server already enforces:
- one active device per licence (database-enforced), with atomic transfer and revocation of the old device;
- Ed25519 device keys kept in the OS keychain, and signed 3-day entitlements;
- replay protection, rate limiting and audit logs;
- licence types lifetime/annual/monthly/subscription/trial;
- an admin dashboard with roles.

Licence keys use the format `XDMM-XXXXX-XXXXX-XXXXX-XXXXX`.
