import { useEffect, useState } from "react";
import { ArrowLeftRight, CheckCircle2, History, KeyRound, Laptop, LogOut, RefreshCw, ShieldAlert, Sparkles, AlertCircle } from "lucide-react";
import { api, errText, fmtDate, License } from "./api";
import { Dialog, ICON, useToast } from "./common";

const STATE_TEXT: Record<string, string> = {
  active: "Active",
  unlicensed: "Not activated",
  expired: "Expired",
  transferred: "License Transferred",
  revoked: "Revoked",
  deactivated: "Deactivated",
  needs_online: "Needs to check online",
  misconfigured: "Not configured",
};

export function licenseChip(l?: License) {
  if (!l) return { cls: "", text: "Licence" };
  if (l.licensed) return { cls: "ok", text: l.license_type ? `${l.license_type[0].toUpperCase()}${l.license_type.slice(1)} licence` : "Licensed" };
  if (l.state === "needs_online") return { cls: "warn", text: "Check licence" };
  return { cls: "bad", text: STATE_TEXT[l.state] ?? "Not activated" };
}

export function LicenseDialog({ license, onClose }: { license: License; onClose: () => void }) {
  const toast = useToast();
  const [mode, setMode] = useState<"main" | "transfer" | "confirm-deactivate">("main");
  const [key, setKey] = useState("");
  const [email, setEmail] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [history, setHistory] = useState<Awaited<ReturnType<typeof api.licenseHistory>>>([]);

  useEffect(() => {
    api.licenseSavedKey().then((k) => k && setKey(k)).catch(() => {});
    if (license.licensed) api.licenseHistory().then(setHistory).catch(() => {});
  }, [license.licensed]);

  const run = async (f: () => Promise<unknown>, ok: string) => {
    setBusy(true);
    setErr(null);
    try {
      await f();
      toast("ok", ok);
      setMode("main");
    } catch (e) {
      setErr(errText(e));
    }
    setBusy(false);
  };

  const formatKey = (v: string) => v.toUpperCase().replace(/[^A-Z0-9-]/g, "");
  const already = err?.includes("already activated on another device");

  return (
    <Dialog title="Licence" icon={<KeyRound size={18} strokeWidth={1.75} />} onClose={onClose} testId="license-dialog">
      <div className={`notice ${license.licensed ? "ok" : license.state === "needs_online" ? "warn" : "bad"}`} data-testid="license-state" data-state={license.state}>
        {license.licensed ? <CheckCircle2 {...ICON} /> : <ShieldAlert {...ICON} />}
        <div>
          <b>{STATE_TEXT[license.state] ?? license.state}</b>
          {license.licensed && <> · {license.license_type} licence ending {license.key_hint}{license.license_expires_at ? ` · valid until ${fmtDate(license.license_expires_at)}` : " · never expires"}</>}
          {license.message && <div>{license.message}</div>}
        </div>
      </div>

      <dl className="kv">
        <dt>This device</dt><dd><Laptop size={14} strokeWidth={1.75} style={{ verticalAlign: -2 }} /> {license.device_name}</dd>
        <dt>Device ID</dt><dd className="mono selectable">{license.device_id}</dd>
        {license.last_validated && (<><dt>Last checked</dt><dd>{fmtDate(license.last_validated)}{license.token_expires_at ? ` · next check needed by ${fmtDate(license.token_expires_at)}` : ""}</dd></>)}
        <dt>Licence server</dt><dd className="mono">{license.server_url || "—"}</dd>
      </dl>

      {err && (
        <div className="notice bad" data-testid="license-error"><AlertCircle {...ICON} /><div>{err}{already && <div style={{ marginTop: 6 }}><button className="btn sm" onClick={() => { setErr(null); setMode("transfer"); }}><ArrowLeftRight size={14} strokeWidth={1.75} />Transfer licence to this device</button></div>}</div></div>
      )}

      {mode === "main" && !license.licensed && (
        <div className="card">
          <h3><KeyRound />Activate</h3>
          <div className="sub">Enter the licence key from your purchase email. A licence works on one device at a time.</div>
          <div className="row">
            <input className="input mono grow" placeholder="XDMM-XXXXX-XXXXX-XXXXX-XXXXX" value={key} data-testid="license-key" onChange={(e) => setKey(formatKey(e.target.value))} onKeyDown={(e) => e.key === "Enter" && run(() => api.licenseActivate(key), "Licence activated")} />
            <button className="btn primary" disabled={busy || key.length < 10} data-testid="license-activate" onClick={() => run(() => api.licenseActivate(key), "Licence activated")}>{busy ? "Activating…" : "Activate"}</button>
          </div>
          <div className="row" style={{ marginTop: 12 }}>
            <button className="btn ghost sm" onClick={() => run(() => api.licenseTrial(), "Your 14-day trial has started")} disabled={busy}><Sparkles size={14} strokeWidth={1.75} />Start a free 14-day trial</button>
            <button className="btn ghost sm" onClick={() => setMode("transfer")}><ArrowLeftRight size={14} strokeWidth={1.75} />Move my licence from another device</button>
          </div>
        </div>
      )}

      {mode === "transfer" && (
        <div className="card">
          <h3><ArrowLeftRight />Transfer licence to this device</h3>
          <div className="sub">The licence will be switched off on the device that uses it now, and switched on here — in one step, so it's never active on two devices. Enter your key and the email it was bought with.</div>
          <div className="stack">
            <input className="input mono" placeholder="XDMM-XXXXX-XXXXX-XXXXX-XXXXX" value={key} onChange={(e) => setKey(formatKey(e.target.value))} />
            <input className="input" placeholder="Purchase email" type="email" value={email} onChange={(e) => setEmail(e.target.value)} />
            <div className="row">
              <button className="btn" onClick={() => setMode("main")}>Back</button>
              <div className="grow" />
              <button className="btn primary" disabled={busy || !key || !email.includes("@")} onClick={() => run(async () => {
                const r = await api.licenseTransfer(key, email);
                if (r.previous_device) toast("info", `“${r.previous_device}” no longer has the licence.`);
              }, "Licence transferred to this device")}>{busy ? "Transferring…" : "Confirm transfer"}</button>
            </div>
          </div>
        </div>
      )}

      {mode === "main" && license.licensed && (
        <div className="row wrap">
          <button className="btn" onClick={() => run(() => api.licenseValidate(), "Licence checked")} disabled={busy}><RefreshCw {...ICON} />Check now</button>
          <button className="btn" onClick={() => setMode("transfer")}><ArrowLeftRight {...ICON} />Transfer licence</button>
          <div className="grow" />
          <button className="btn danger" onClick={() => setMode("confirm-deactivate")}><LogOut {...ICON} />Deactivate this device</button>
        </div>
      )}

      {mode === "confirm-deactivate" && (
        <div className="card">
          <h3><LogOut />Deactivate this device?</h3>
          <div className="sub">Downloads stop here and the licence becomes free to activate on another device.</div>
          <div className="row"><button className="btn" onClick={() => setMode("main")}>Cancel</button><div className="grow" /><button className="btn danger solid" disabled={busy} onClick={() => run(() => api.licenseDeactivate(), "This device was deactivated")}>Deactivate</button></div>
        </div>
      )}

      {license.licensed && history.length > 0 && (
        <div className="card">
          <h3><History />Activation history</h3>
          <div className="list">
            {history.map((h, i) => (
              <div className="list-row" key={i}>
                <div className="iconbox"><Laptop {...ICON} /></div>
                <div className="grow"><div>{h.device_name}</div><div className="tiny muted">{h.platform} · {fmtDate(h.activated_at)}{h.deactivated_at ? ` → ${fmtDate(h.deactivated_at)}` : ""}</div></div>
                <span className={`badge ${h.status === "active" ? "ok" : ""}`}>{h.status}</span>
              </div>
            ))}
          </div>
        </div>
      )}
    </Dialog>
  );
}
