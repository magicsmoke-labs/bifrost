import {
  BatteryCharging,
  BellOff,
  BellRing,
  Camera,
  ExternalLink,
  Monitor,
  Network,
  QrCode,
  Send,
  Smartphone,
  Terminal,
  Upload,
} from "lucide-react";
import { useState } from "react";
import type { PeerDto } from "../../types";

interface MeshHubViewProps {
  peers: PeerDto[];
  listenAddr: string | null;
  syncPaused: boolean;
  onOpenQrPairing: () => void;
  onMirrorPeer: (peerId: string) => void;
  onCameraPeer: (peerId: string) => void;
  onSendFileToPeer: (peerId: string) => void;
  onRingPeer: (peerId: string, enable: boolean) => void;
  onOpenUrlOnPeer: (peerId: string, url: string) => Promise<void>;
}

function PlatformIcon({ platform }: { platform: PeerDto["platform"] }) {
  if (platform === "android") {
    return <Smartphone className="h-4.5 w-4.5 text-emerald-400" aria-hidden="true" />;
  }
  if (platform === "windows") {
    return <Monitor className="h-4.5 w-4.5 text-blue-400" aria-hidden="true" />;
  }
  return <Terminal className="h-4.5 w-4.5 text-amber-400" aria-hidden="true" />;
}

function transportBadgeClasses(kind: PeerDto["transport_kind"]): string {
  switch (kind) {
    case "lan":
      return "border-emerald-500/25 bg-emerald-500/15 text-emerald-300";
    case "tailscale":
      return "border-purple-500/25 bg-purple-500/15 text-purple-300";
    case "wan":
      return "border-amber-500/25 bg-amber-500/15 text-amber-300";
    default:
      return "border-white/10 bg-white/5 text-slate-300";
  }
}

export function MeshHubView({
  peers,
  listenAddr,
  syncPaused,
  onOpenQrPairing,
  onMirrorPeer,
  onCameraPeer,
  onSendFileToPeer,
  onRingPeer,
  onOpenUrlOnPeer,
}: MeshHubViewProps) {
  const [urlDrawerPeer, setUrlDrawerPeer] = useState<string | null>(null);
  const [urlDrafts, setUrlDrafts] = useState<Record<string, string>>({});
  const [ringingPeers, setRingingPeers] = useState<Record<string, boolean>>({});

  const lowestRtt = peers
    .map((p) => p.rtt_ms)
    .filter((v): v is number => v !== null)
    .sort((a, b) => a - b)[0];

  const handleSendUrl = async (peerId: string) => {
    const raw = (urlDrafts[peerId] ?? "https://").trim();
    if (!raw) return;
    await onOpenUrlOnPeer(peerId, raw);
    setUrlDrawerPeer(null);
  };

  return (
    <div className="space-y-5">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-bold tracking-tight text-slate-50">Mesh Hub</h1>
          <p className="mt-0.5 text-xs text-slate-400">
            Connected devices over encrypted LAN &amp; Tailscale. Drag and drop files anywhere to send.
          </p>
        </div>
        <button type="button" onClick={onOpenQrPairing} className="btn-primary">
          <QrCode className="h-3.5 w-3.5" aria-hidden="true" />
          Pair Device via QR
        </button>
      </div>

      {/* Telemetry summary strip */}
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
        <div className="glass-card p-3.5">
          <div className="text-[11px] font-medium text-slate-400">Online Peers</div>
          <div className="mt-1 text-lg font-bold text-slate-50">{peers.length}</div>
        </div>
        <div className="glass-card p-3.5">
          <div className="text-[11px] font-medium text-slate-400">Mesh Status</div>
          <div
            className={`mt-1 text-sm font-semibold ${
              syncPaused ? "text-amber-300" : "text-emerald-400"
            }`}
          >
            {syncPaused ? "Paused" : "Active"}
          </div>
        </div>
        <div className="glass-card p-3.5">
          <div className="text-[11px] font-medium text-slate-400">Best Latency</div>
          <div className="mt-1 font-mono text-sm font-semibold text-slate-100">
            {lowestRtt !== undefined ? `${lowestRtt} ms` : "—"}
          </div>
        </div>
        <div className="glass-card p-3.5">
          <div className="text-[11px] font-medium text-slate-400">Local Hub</div>
          <div className="mt-1 truncate font-mono text-xs font-medium text-slate-200">
            {listenAddr ?? "Client Only"}
          </div>
        </div>
      </div>

      {/* Device grid or empty state */}
      {peers.length === 0 ? (
        <div className="glass-card flex flex-col items-center justify-center px-6 py-14 text-center">
          <div className="flex h-12 w-12 items-center justify-center rounded-2xl border border-blue-400/25 bg-blue-500/15">
            <Network className="h-6 w-6 text-blue-400" aria-hidden="true" />
          </div>
          <h2 className="mt-4 text-base font-semibold text-slate-100">
            No devices connected yet
          </h2>
          <p className="mt-1 max-w-md text-xs text-slate-400">
            Scan the desktop QR code from Bifrost Android or configure explicit LAN / Tailscale peer
            endpoints in Settings.
          </p>
          <button type="button" onClick={onOpenQrPairing} className="btn-primary mt-5">
            <QrCode className="h-3.5 w-3.5" aria-hidden="true" />
            Open QR Pairing
          </button>
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-3.5 lg:grid-cols-2">
          {peers.map((peer) => {
            const isRinging = Boolean(ringingPeers[peer.device_id]);
            const showUrlDrawer = urlDrawerPeer === peer.device_id;
            return (
              <article key={peer.device_id} className="glass-card-hover p-4">
                <div className="flex items-start justify-between gap-3">
                  <div className="flex items-center gap-3">
                    <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-white/[0.08] bg-obsidian-800">
                      <PlatformIcon platform={peer.platform} />
                    </div>
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <h2 className="truncate text-sm font-semibold text-slate-50">
                          {peer.device_name}
                        </h2>
                        <span
                          className={`rounded-full border px-2 py-0.5 text-[10px] font-semibold uppercase ${transportBadgeClasses(
                            peer.transport_kind
                          )}`}
                        >
                          {peer.transport_kind}
                        </span>
                        {peer.rtt_ms !== null && (
                          <span className="rounded-full border border-white/[0.08] bg-obsidian-950/60 px-2 py-0.5 font-mono text-[10px] text-slate-300">
                            {peer.rtt_ms} ms
                          </span>
                        )}
                      </div>
                      <p className="mt-0.5 truncate font-mono text-[11px] text-slate-400">
                        {peer.device_id} · v{peer.app_version} · {peer.clipboard_mode}
                      </p>
                    </div>
                  </div>

                  {/* Battery pill */}
                  <div className="flex shrink-0 items-center gap-1.5 rounded-lg border border-white/[0.08] bg-obsidian-950/70 px-2.5 py-1 text-xs font-medium text-slate-200">
                    {peer.is_charging ? (
                      <BatteryCharging
                        className="h-3.5 w-3.5 text-emerald-400"
                        aria-hidden="true"
                      />
                    ) : null}
                    <span>
                      {peer.battery_percent !== null ? `${peer.battery_percent}%` : "AC"}
                    </span>
                  </div>
                </div>

                {/* Action buttons */}
                <div className="mt-4 flex flex-wrap gap-2">
                  <button
                    type="button"
                    onClick={() => onMirrorPeer(peer.device_id)}
                    className="btn-secondary"
                  >
                    <Smartphone className="h-3.5 w-3.5 text-blue-400" aria-hidden="true" />
                    Mirror Screen
                  </button>
                  <button
                    type="button"
                    onClick={() => onSendFileToPeer(peer.device_id)}
                    className="btn-secondary"
                  >
                    <Upload className="h-3.5 w-3.5 text-emerald-400" aria-hidden="true" />
                    Send File
                  </button>
                  <button
                    type="button"
                    onClick={() => onCameraPeer(peer.device_id)}
                    className="btn-secondary"
                  >
                    <Camera className="h-3.5 w-3.5 text-purple-400" aria-hidden="true" />
                    Remote Camera
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      const next = !isRinging;
                      setRingingPeers((prev) => ({ ...prev, [peer.device_id]: next }));
                      onRingPeer(peer.device_id, next);
                    }}
                    className={isRinging ? "btn-danger" : "btn-secondary"}
                  >
                    {isRinging ? (
                      <>
                        <BellOff className="h-3.5 w-3.5" aria-hidden="true" />
                        Stop Ring
                      </>
                    ) : (
                      <>
                        <BellRing className="h-3.5 w-3.5 text-amber-400" aria-hidden="true" />
                        Find / Ring
                      </>
                    )}
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      setUrlDrawerPeer(showUrlDrawer ? null : peer.device_id)
                    }
                    className="btn-secondary"
                  >
                    <ExternalLink className="h-3.5 w-3.5 text-cyan-400" aria-hidden="true" />
                    Open URL
                  </button>
                </div>

                {/* Inline URL push drawer */}
                {showUrlDrawer && (
                  <form
                    className="mt-3 flex items-center gap-2 border-t border-white/[0.07] pt-3"
                    onSubmit={(e) => {
                      e.preventDefault();
                      void handleSendUrl(peer.device_id);
                    }}
                  >
                    <input
                      type="url"
                      aria-label={`URL to open on ${peer.device_name}`}
                      value={urlDrafts[peer.device_id] ?? "https://"}
                      onChange={(e) =>
                        setUrlDrafts((prev) => ({
                          ...prev,
                          [peer.device_id]: e.target.value,
                        }))
                      }
                      placeholder="https://example.com"
                      className="input-field flex-1"
                    />
                    <button type="submit" className="btn-primary shrink-0">
                      <Send className="h-3.5 w-3.5" aria-hidden="true" />
                      Send
                    </button>
                  </form>
                )}
              </article>
            );
          })}
        </div>
      )}
    </div>
  );
}
