import React, { createContext, useContext, useEffect, useRef, useState } from "react";
import {
  AlertCircle, AppWindow, Archive, CheckCircle2, Clock, Cog, File, FileText, Film, Image, Loader2, Music, PauseCircle, ShieldCheck, Smartphone, Wifi, Network, Cable, X, Info,
} from "lucide-react";
import type { Download } from "./api";

export const ICON = { size: 16, strokeWidth: 1.75 } as const;

export function FileIcon({ category }: { category: string }) {
  const map: Record<string, React.ReactNode> = {
    video: <Film {...ICON} />,
    audio: <Music {...ICON} />,
    document: <FileText {...ICON} />,
    image: <Image {...ICON} />,
    archive: <Archive {...ICON} />,
    application: <AppWindow {...ICON} />,
  };
  const c = map[category] ? category : "other";
  return <div className={`ficon ${c}`} title={categoryName(c)}>{map[category] ?? <File {...ICON} />}</div>;
}

export function categoryName(c: string): string {
  return ({ video: "Video", audio: "Audio", document: "Document", image: "Image", archive: "Archive", application: "Application", other: "Other" } as Record<string, string>)[c] ?? "Other";
}

export function typeLabel(d: Download): string {
  const ext = d.file_name.includes(".") ? d.file_name.split(".").pop()!.toUpperCase() : "";
  return ext && ext.length <= 6 ? ext : categoryName(d.category);
}

export const STATUS_TEXT: Record<string, string> = {
  downloading: "Downloading",
  completed: "Completed",
  paused: "Paused",
  queued: "Waiting",
  failed: "Failed",
  processing: "Processing",
  verifying: "Verifying",
};

export function StatusPill({ d }: { d: Download }) {
  const s = d.status;
  const icon =
    s === "completed" ? <CheckCircle2 size={14} strokeWidth={2} /> :
    s === "failed" ? <AlertCircle size={14} strokeWidth={2} /> :
    s === "paused" ? <PauseCircle size={14} strokeWidth={2} /> :
    s === "queued" ? <Clock size={14} strokeWidth={2} /> :
    s === "verifying" ? <ShieldCheck size={14} strokeWidth={2} /> :
    s === "processing" ? <Cog size={14} strokeWidth={2} className="spin" /> :
    <Loader2 size={14} strokeWidth={2} className="spin" />;
  const label = s === "processing" && d.stage ? d.stage : STATUS_TEXT[s] ?? s;
  return <span className={`status ${s}`} title={d.error ?? d.stage ?? label}>{icon}{label}</span>;
}

export function NetIcon({ kind, size = 14 }: { kind: string; size?: number }) {
  if (kind === "wifi") return <Wifi size={size} strokeWidth={1.75} />;
  if (kind === "mobile") return <Smartphone size={size} strokeWidth={1.75} />;
  if (kind === "ethernet") return <Cable size={size} strokeWidth={1.75} />;
  return <Network size={size} strokeWidth={1.75} />;
}

export function Switch({ on, onChange, label, testId }: { on: boolean; onChange: (v: boolean) => void; label?: string; testId?: string }) {
  return <button type="button" role="switch" aria-checked={on} aria-label={label} data-testid={testId} className={`switch ${on ? "on" : ""}`} onClick={() => onChange(!on)} />;
}

export function Dialog({ title, icon, onClose, children, footer, wide, testId }: { title: string; icon?: React.ReactNode; onClose: () => void; children: React.ReactNode; footer?: React.ReactNode; wide?: boolean; testId?: string }) {
  useEffect(() => {
    const k = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [onClose]);
  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className={`dialog ${wide ? "wide" : ""}`} role="dialog" aria-label={title} data-testid={testId}>
        <div className="dialog-head">
          {icon}
          <h2>{title}</h2>
          <button className="btn ghost icon sm" onClick={onClose} title="Close" aria-label="Close"><X {...ICON} /></button>
        </div>
        <div className="dialog-body">{children}</div>
        {footer && <div className="dialog-foot">{footer}</div>}
      </div>
    </div>
  );
}

type Toast = { id: number; kind: "ok" | "bad" | "info"; text: string };
const ToastCtx = createContext<(kind: Toast["kind"], text: string) => void>(() => {});
export const useToast = () => useContext(ToastCtx);

export function ToastHost({ children }: { children: React.ReactNode }) {
  const [list, setList] = useState<Toast[]>([]);
  const n = useRef(0);
  const push = (kind: Toast["kind"], text: string) => {
    const id = ++n.current;
    setList((l) => [...l.slice(-3), { id, kind, text }]);
    setTimeout(() => setList((l) => l.filter((t) => t.id !== id)), kind === "bad" ? 9000 : 4500);
  };
  return (
    <ToastCtx.Provider value={push}>
      {children}
      <div className="toasts" aria-live="polite">
        {list.map((t) => (
          <div key={t.id} className={`toast ${t.kind}`} data-testid="toast">
            {t.kind === "ok" ? <CheckCircle2 {...ICON} /> : t.kind === "bad" ? <AlertCircle {...ICON} /> : <Info {...ICON} />}
            <div className="grow">{t.text}</div>
          </div>
        ))}
      </div>
    </ToastCtx.Provider>
  );
}

export type MenuItem = { label: string; icon?: React.ReactNode; onClick?: () => void; disabled?: boolean; danger?: boolean; sep?: boolean; testId?: string };

export function Menu({ x, y, items, onClose }: { x: number; y: number; items: MenuItem[]; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ x, y });
  useEffect(() => {
    const r = ref.current?.getBoundingClientRect();
    if (r) setPos({ x: Math.min(x, window.innerWidth - r.width - 8), y: Math.min(y, window.innerHeight - r.height - 8) });
    const close = () => onClose();
    const t = setTimeout(() => {
      window.addEventListener("mousedown", close);
      window.addEventListener("blur", close);
    }, 0);
    return () => {
      clearTimeout(t);
      window.removeEventListener("mousedown", close);
      window.removeEventListener("blur", close);
    };
  }, [x, y, onClose]);
  return (
    <div className="menu" ref={ref} style={{ left: pos.x, top: pos.y }} onMouseDown={(e) => e.stopPropagation()} role="menu">
      {items.map((it, i) =>
        it.sep ? <hr key={i} /> : (
          <button key={i} role="menuitem" disabled={it.disabled} className={it.danger ? "danger" : ""} data-testid={it.testId} onClick={() => { onClose(); it.onClick?.(); }}>
            {it.icon}{it.label}
          </button>
        ),
      )}
    </div>
  );
}
