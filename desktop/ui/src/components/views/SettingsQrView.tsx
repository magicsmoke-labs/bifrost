import {
  Check,
  Copy,
  Eye,
  EyeOff,
  KeyRound,
  Nfc,
  RefreshCw,
  Save,
} from "lucide-react";
import { useEffect, useState } from "react";
import type { DesktopSettingsDto, PairingInfoDto } from "../../types";

interface SettingsQrViewProps {
  pairing: PairingInfoDto;
  settings: DesktopSettingsDto;
  onSaveSettings: (next: DesktopSettingsDto) => Promise<void>;
  onCopyLocalText: (text: string, label: string) => Promise<void>;
  onGenerateKey: () => Promise<string>;
}

export function SettingsQrView({
  pairing,
  settings,
  onSaveSettings,
  onCopyLocalText,
  onGenerateKey,
}: SettingsQrViewProps) {
  const [draft, setDraft] = useState<DesktopSettingsDto>(settings);
  const [peerUrlsText, setPeerUrlsText] = useState(settings.peer_urls.join("\n"));
  const [showKey, setShowKey] = useState(false);
  const [saving, setSaving] = useState(false);
  const [notice, setNotice] = useState<{ kind: "ok" | "err"; text: string } | null>(null);
  const [copiedUri, setCopiedUri] = useState(false);

  useEffect(() => {
    setDraft(settings);
    setPeerUrlsText(settings.peer_urls.join("\n"));
  }, [settings]);

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    setNotice(null);
    const peerUrls = peerUrlsText
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean);
    try {
      await onSaveSettings({
        ...draft,
        peer_urls: peerUrls,
      });
      setNotice({ kind: "ok", text: "Settings saved to bifrost.toml" });
    } catch (err) {
      setNotice({ kind: "err", text: String(err) });
    } finally {
      setSaving(false);
    }
  };

  const handleCopyUri = async () => {
    await onCopyLocalText(pairing.pairing_uri, "Pairing URI");
    setCopiedUri(true);
    window.setTimeout(() => setCopiedUri(false), 1800);
  };

  const compactNfcTapUri = `bifrost://tap?id=${encodeURIComponent(
    pairing.device_id
  )}&name=${encodeURIComponent(pairing.device_name)}`;

  const handleRotateKey = async () => {
    const fresh = await onGenerateKey();
    setDraft((prev) => ({ ...prev, pairing_key: fresh }));
    setShowKey(true);
    setNotice({
      kind: "ok",
      text: "Generated fresh 64-hex key — click Save Settings to apply and re-pair peers.",
    });
  };

  return (
    <div className="space-y-5">
      <div>
        <h1 className="view-title">
          Settings &amp; QR Pairing
        </h1>
        <p className="view-subtitle">
          Scan from Bifrost Android to pair instantly over LAN &amp; Tailscale, or tune desktop daemon
          preferences.
        </p>
      </div>

      {/* QR Pairing Card */}
      <section className="glass-card p-5">
        <div className="flex flex-col gap-5 sm:flex-row sm:items-center">
          <div className="flex h-48 w-48 shrink-0 items-center justify-center rounded-[22px] bg-white p-3 shadow-[0_0_0_6px_rgba(255,255,255,0.04),0_20px_50px_-12px_rgba(10,132,255,0.45)]">
            {pairing.qr_svg ? (
              <div
                aria-label="Bifrost QR pairing code"
                className="h-full w-full [&>svg]:h-full [&>svg]:w-full"
                dangerouslySetInnerHTML={{ __html: pairing.qr_svg }}
              />
            ) : (
              <span className="text-xs font-medium text-slate-600">QR unavailable</span>
            )}
          </div>

          <div className="min-w-0 flex-1 space-y-3">
            <div>
              <h2 className="text-base font-semibold text-slate-100">
                Scan with Bifrost Android
              </h2>
              <p className="view-subtitle">
                Encodes your auto-detected LAN &amp; Tailscale WebSocket endpoints and 256-bit
                Pre-Shared Key.
              </p>
            </div>

            <div className="flex flex-wrap gap-1.5">
              {pairing.pairing_urls.map((u) => {
                const isTs = u.includes("100.");
                const isWfd =
                  u.includes("192.168.137.") ||
                  u.includes("192.168.49.") ||
                  u.includes("192.168.173.");
                return (
                  <span
                    key={u}
                    className={`rounded-lg border px-2.5 py-1 font-mono text-[11px] ${
                      isWfd
                        ? "border-cyan-400/35 bg-cyan-500/15 text-cyan-200"
                        : isTs
                          ? "border-purple-500/25 bg-purple-500/15 text-purple-200"
                          : "border-emerald-500/25 bg-emerald-500/15 text-emerald-200"
                    }`}
                  >
                    {u}
                  </span>
                );
              })}
            </div>

            <div className="flex flex-wrap items-center gap-2 pt-1">
              <button type="button" onClick={() => void handleCopyUri()} className="btn-primary">
                {copiedUri ? (
                  <>
                    <Check className="h-3.5 w-3.5" aria-hidden="true" />
                    Copied Pairing URI
                  </>
                ) : (
                  <>
                    <Copy className="h-3.5 w-3.5" aria-hidden="true" />
                    Copy Pairing URI
                  </>
                )}
              </button>
              <button
                type="button"
                onClick={() => void onCopyLocalText(draft.pairing_key, "Pairing key")}
                className="btn-secondary"
              >
                <KeyRound className="h-3.5 w-3.5" aria-hidden="true" />
                Copy PSK
              </button>
              <button
                type="button"
                onClick={() => void onCopyLocalText(compactNfcTapUri, "NFC Tap URI")}
                className="btn-secondary"
              >
                <Nfc className="h-3.5 w-3.5" aria-hidden="true" />
                Copy NFC Tap URI
              </button>
            </div>
            <p className="text-[11px] text-slate-500">
              NFC Tap-to-Send: tap <span className="text-slate-300">Write Tag</span> in Bifrost Android to program an NFC sticker for this PC (or write the NFC Tap URI directly).
            </p>
          </div>
        </div>
      </section>

      {/* Desktop Configuration Form */}
      <form onSubmit={(e) => void handleSave(e)} className="glass-card space-y-4 p-5">
        <div className="flex items-center justify-between">
          <h2 className="text-sm font-semibold text-slate-100">Desktop Configuration</h2>
          <span className="font-mono text-[11px] text-slate-400">bifrost.toml</span>
        </div>

        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
          <label className="space-y-1.5">
            <span className="block text-xs font-medium text-slate-300">Device Name</span>
            <input
              type="text"
              value={draft.device_name}
              onChange={(e) => setDraft((p) => ({ ...p, device_name: e.target.value }))}
              className="input-field"
            />
          </label>

          <label className="space-y-1.5">
            <span className="block text-xs font-medium text-slate-300">
              Hub Listen Address (empty = client-only)
            </span>
            <input
              type="text"
              value={draft.listen_addr}
              onChange={(e) => setDraft((p) => ({ ...p, listen_addr: e.target.value }))}
              placeholder="0.0.0.0:9477"
              className="input-field font-mono"
            />
          </label>
        </div>

        {/* Pairing Key */}
        <div className="space-y-1.5">
          <span className="block text-xs font-medium text-slate-300">
            Pre-Shared Pairing Key (64-char hex)
          </span>
          <div className="flex items-center gap-2">
            <input
              type={showKey ? "text" : "password"}
              aria-label="Pre-Shared Pairing Key"
              value={draft.pairing_key}
              onChange={(e) => setDraft((p) => ({ ...p, pairing_key: e.target.value }))}
              className="input-field flex-1 font-mono"
            />
            <button
              type="button"
              onClick={() => setShowKey((v) => !v)}
              aria-label={showKey ? "Hide pairing key" : "Reveal pairing key"}
              className="btn-secondary px-2.5 py-2"
            >
              {showKey ? (
                <EyeOff className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <Eye className="h-3.5 w-3.5" aria-hidden="true" />
              )}
            </button>
            <button
              type="button"
              onClick={() => void handleRotateKey()}
              className="btn-secondary shrink-0"
            >
              <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
              Generate
            </button>
          </div>
        </div>

        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
          <label className="space-y-1.5">
            <div className="flex justify-between text-xs font-medium text-slate-300">
              <span>Max Clipboard Payload</span>
              <span className="font-mono text-blue-300">{draft.max_clipboard_mb} MiB</span>
            </div>
            <input
              type="range"
              min={1}
              max={32}
              value={draft.max_clipboard_mb}
              onChange={(e) =>
                setDraft((p) => ({ ...p, max_clipboard_mb: Number(e.target.value) }))
              }
              className="w-full accent-blue-500"
            />
          </label>

          <label className="space-y-1.5">
            <span className="block text-xs font-medium text-slate-300">
              Heartbeat Interval (seconds, min 5)
            </span>
            <input
              type="number"
              min={5}
              max={600}
              value={draft.heartbeat_secs}
              onChange={(e) =>
                setDraft((p) => ({ ...p, heartbeat_secs: Number(e.target.value) }))
              }
              className="input-field font-mono"
            />
          </label>
        </div>

        <label className="block space-y-1.5">
          <span className="block text-xs font-medium text-slate-300">Download Directory</span>
          <input
            type="text"
            value={draft.download_dir}
            onChange={(e) => setDraft((p) => ({ ...p, download_dir: e.target.value }))}
            className="input-field font-mono"
          />
        </label>

        <label className="block space-y-1.5">
          <span className="block text-xs font-medium text-slate-300">
            Explicit Peer URLs (one ws:// or wss:// URL per line)
          </span>
          <textarea
            rows={3}
            value={peerUrlsText}
            onChange={(e) => setPeerUrlsText(e.target.value)}
            placeholder="ws://192.168.1.50:9477/v2/bifrost"
            className="input-field font-mono"
          />
        </label>

        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2 lg:grid-cols-4">
          <label className="flex cursor-pointer items-center gap-2.5 glass-inset rounded-xl px-3 py-2.5 text-xs text-slate-200">
            <input
              type="checkbox"
              checked={draft.autostart}
              onChange={(e) => setDraft((p) => ({ ...p, autostart: e.target.checked }))}
              className="h-3.5 w-3.5 accent-blue-500"
            />
            Start on login (minimized)
          </label>
          <label className="flex cursor-pointer items-center gap-2.5 glass-inset rounded-xl px-3 py-2.5 text-xs text-slate-200">
            <input
              type="checkbox"
              checked={draft.enable_notifications}
              onChange={(e) =>
                setDraft((p) => ({ ...p, enable_notifications: e.target.checked }))
              }
              className="h-3.5 w-3.5 accent-blue-500"
            />
            Native desktop toasts
          </label>
          <label className="flex cursor-pointer items-center gap-2.5 glass-inset rounded-xl px-3 py-2.5 text-xs text-slate-200">
            <input
              type="checkbox"
              checked={draft.enable_tray}
              onChange={(e) => setDraft((p) => ({ ...p, enable_tray: e.target.checked }))}
              className="h-3.5 w-3.5 accent-blue-500"
            />
            System tray icon
          </label>
          <label className="flex cursor-pointer items-center gap-2.5 glass-inset rounded-xl px-3 py-2.5 text-xs text-slate-200">
            <input
              type="checkbox"
              checked={draft.wifi_direct_enabled}
              onChange={(e) =>
                setDraft((p) => ({ ...p, wifi_direct_enabled: e.target.checked }))
              }
              className="h-3.5 w-3.5 accent-cyan-400"
            />
            Auto-start Wi-Fi Direct
          </label>
        </div>

        <div className="flex flex-wrap items-center gap-3 pt-1">
          <button type="submit" disabled={saving} className="btn-primary">
            <Save className="h-3.5 w-3.5" aria-hidden="true" />
            {saving ? "Saving..." : "Save Settings"}
          </button>

          {notice && (
            <span
              role="status"
              className={`text-xs font-medium ${
                notice.kind === "err" ? "text-red-300" : "text-emerald-300"
              }`}
            >
              {notice.text}
            </span>
          )}
        </div>
      </form>
    </div>
  );
}
