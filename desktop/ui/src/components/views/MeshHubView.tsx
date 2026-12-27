import {
  BellOff,
  BellRing,
  Camera,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  Gauge,
  Monitor,
  Network,
  QrCode,
  Radio,
  Send,
  Server,
  ShieldCheck,
  Smartphone,
  Terminal,
  Upload,
  Users,
  Wifi,
  Zap,
} from "lucide-react";
import type { ComponentType, ReactNode } from "react";
import { useState } from "react";
import type { PeerDto, WifiDirectStatusDto } from "../../types";

interface MeshHubViewProps {
  peers: PeerDto[];
  listenAddr: string | null;
  syncPaused: boolean;
  wifiDirect: WifiDirectStatusDto;
  onToggleWifiDirect: (enabled: boolean) => Promise<void>;
  onCopyLocalText: (text: string, label: string) => Promise<void>;
  onOpenQrPairing: () => void;
  onMirrorPeer: (peerId: string) => void;
  onCameraPeer: (peerId: string) => void;
  onSendFileToPeer: (peerId: string) => void;
  onRingPeer: (peerId: string, enable: boolean) => void;
  onOpenUrlOnPeer: (peerId: string, url: string) => Promise<void>;
}

const PLATFORM_META: Record<
  PeerDto["platform"],
  { Icon: ComponentType<{ className?: string }>; label: string; glow: string; tint: string }
> = {
  android: {
    Icon: Smartphone,
    label: "Android",
    glow: "bg-continuity-green/25",
    tint: "text-continuity-green",
  },
  windows: {
    Icon: Monitor,
    label: "Windows",
    glow: "bg-continuity-blue/25",
    tint: "text-continuity-blue",
  },
  linux: {
    Icon: Terminal,
    label: "Linux",
    glow: "bg-continuity-amber/25",
    tint: "text-continuity-amber",
  },
};

function transportBadgeClasses(kind: PeerDto["transport_kind"]): string {
  switch (kind) {
    case "wifi_direct":
      return "border-continuity-teal/35 bg-continuity-teal/15 text-[#7CE6FF]";
    case "lan":
      return "border-continuity-green/25 bg-continuity-green/10 text-[#7EE8A0]";
    case "tailscale":
      return "border-continuity-violet/25 bg-continuity-violet/10 text-[#DDA8F7]";
    case "wan":
      return "border-continuity-amber/25 bg-continuity-amber/10 text-[#FFD08A]";
    default:
      return "border-white/10 bg-white/5 text-slate-300";
  }
}

function transportLabel(kind: PeerDto["transport_kind"]): string {
  return kind === "wifi_direct" ? "WI-FI DIRECT" : kind;
}

function BatteryGlyph({ percent, charging }: { percent: number | null; charging: boolean | null }) {
  if (percent === null) {
    return (
      <span className="chip">
        <Zap className="h-3 w-3 text-slate-400" aria-hidden="true" />
        AC
      </span>
    );
  }
  const clamped = Math.max(0, Math.min(100, percent));
  const fill = charging
    ? "bg-continuity-green"
    : clamped <= 20
      ? "bg-continuity-red"
      : "bg-white/85";
  return (
    <span className="flex items-center gap-1.5 text-[11px] font-medium tabular-nums text-slate-200">
      {charging ? <Zap className="h-3 w-3 text-continuity-green" aria-hidden="true" /> : null}
      <span>{`${clamped}%`}</span>
      <span aria-hidden="true" className="relative flex h-[11px] w-[22px] items-center">
        <span className="absolute inset-0 rounded-[3.5px] border border-white/40" />
        <span
          className={`ml-[2px] h-[7px] rounded-[1.5px] transition-[width] duration-700 ease-apple ${fill}`}
          style={{ width: `${(clamped / 100) * 16}px` }}
        />
        <span className="absolute -right-[3px] h-[4px] w-[1.5px] rounded-r-sm bg-white/40" />
      </span>
    </span>
  );
}

function StatTile({
  label,
  icon,
  children,
}: {
  label: string;
  icon: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="glass-card p-4">
      <div className="flex items-center justify-between">
        <div className="stat-label">{label}</div>
        <span className="text-slate-500">{icon}</span>
      </div>
      <div className="mt-2">{children}</div>
    </div>
  );
}

function ActionTile({
  label,
  onClick,
  icon,
  active = false,
  activeClass = "",
}: {
  label: string;
  onClick: () => void;
  icon: ReactNode;
  active?: boolean;
  activeClass?: string;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={`group flex min-w-0 cursor-pointer flex-col items-center gap-1.5 rounded-2xl px-1 py-2 text-[10.5px] font-medium transition-[background-color,transform] duration-200 ease-apple hover:bg-white/[0.04] active:scale-95 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-continuity-blue/70 ${
        active ? "text-white" : "text-slate-300 hover:text-white"
      }`}
    >
      <span
        className={`flex h-10 w-10 items-center justify-center rounded-full border transition-[background-color,border-color,box-shadow] duration-200 ease-apple ${
          active
            ? activeClass
            : "border-white/[0.08] bg-white/[0.07] shadow-[inset_0_1px_0_rgba(255,255,255,0.07)] group-hover:bg-white/[0.12]"
        }`}
      >
        {icon}
      </span>
      <span className="max-w-full truncate">{label}</span>
    </button>
  );
}

export function MeshHubView({
  peers,
  listenAddr,
  syncPaused,
  wifiDirect,
  onToggleWifiDirect,
  onCopyLocalText,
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
  const [wfdBusy, setWfdBusy] = useState(false);
  const [showWfdPass, setShowWfdPass] = useState(false);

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
    <div className="space-y-6">
      {/* Header */}
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="view-title">Mesh Hub</h1>
          <p className="view-subtitle">
            Connected devices over Wi-Fi Direct, LAN &amp; Tailscale. Drag and drop files anywhere to send.
          </p>
        </div>
        <button type="button" onClick={onOpenQrPairing} className="btn-primary">
          <QrCode className="h-3.5 w-3.5" aria-hidden="true" />
          Pair Device via QR
        </button>
      </div>

      {/* Telemetry summary strip */}
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
        <StatTile label="Online Peers" icon={<Users className="h-3.5 w-3.5" aria-hidden="true" />}>
          <div className="font-display text-2xl font-semibold tabular-nums tracking-tight text-white">
            {peers.length}
          </div>
        </StatTile>
        <StatTile label="Mesh Status" icon={<ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />}>
          <div className="flex items-center gap-2">
            <span
              className={`status-dot ${
                syncPaused ? "bg-continuity-amber" : "bg-continuity-green shadow-glow-green"
              }`}
            />
            <span
              className={`text-sm font-semibold ${
                syncPaused ? "text-amber-300" : "text-[#7EE8A0]"
              }`}
            >
              {syncPaused ? "Paused" : "Active"}
            </span>
          </div>
        </StatTile>
        <StatTile label="Best Latency" icon={<Gauge className="h-3.5 w-3.5" aria-hidden="true" />}>
          <div className="font-mono text-sm font-semibold tabular-nums text-slate-100">
            {lowestRtt !== undefined ? `${lowestRtt} ms` : "—"}
          </div>
        </StatTile>
        <StatTile label="Local Hub" icon={<Server className="h-3.5 w-3.5" aria-hidden="true" />}>
          <div className="truncate font-mono text-xs font-medium text-slate-200">
            {listenAddr ?? "Client Only"}
          </div>
        </StatTile>
      </div>

      {/* Wi-Fi Direct High-Speed P2P Card */}
      <section className="glass-card relative overflow-hidden p-5">
        {wifiDirect.active && (
          <div
            aria-hidden="true"
            className="pointer-events-none absolute -right-10 -top-12 h-40 w-40 rounded-full bg-continuity-teal/20 blur-3xl"
          />
        )}
        <div className="relative flex flex-wrap items-center justify-between gap-4">
          <div className="flex min-w-0 items-center gap-3.5">
            <div className="icon-tile flex h-11 w-11 shrink-0 items-center justify-center">
              {wifiDirect.active ? (
                <Radio className="h-5 w-5 text-continuity-teal" aria-hidden="true" />
              ) : (
                <Wifi className="h-5 w-5 text-slate-400" aria-hidden="true" />
              )}
            </div>
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <h2 className="font-display text-sm font-semibold text-white">
                  Wi-Fi Direct (No-LAN Direct Link)
                </h2>
                <span
                  className={`rounded-full border px-2 py-0.5 text-[10px] font-semibold uppercase tracking-wider ${
                    wifiDirect.active
                      ? "border-continuity-teal/35 bg-continuity-teal/15 text-[#7CE6FF]"
                      : "border-white/10 bg-white/5 text-slate-400"
                  }`}
                >
                  {wifiDirect.active ? "Active • Direct P2P" : "Off"}
                </span>
              </div>
              <p className="mt-0.5 text-xs text-slate-400">
                {wifiDirect.active
                  ? "Router-free 5 GHz direct hotspot active. Android phones connect at full local Wi-Fi speed even without a LAN."
                  : "Enable to spin up a direct peer-to-peer Wi-Fi link for maximum file transfer speed when no LAN is present."}
              </p>
            </div>
          </div>

          <button
            type="button"
            disabled={wfdBusy || !wifiDirect.supported}
            onClick={async () => {
              setWfdBusy(true);
              try {
                await onToggleWifiDirect(!wifiDirect.active);
              } finally {
                setWfdBusy(false);
              }
            }}
            className={wifiDirect.active ? "btn-secondary shrink-0" : "btn-primary shrink-0"}
          >
            <Wifi className="h-3.5 w-3.5" aria-hidden="true" />
            {wfdBusy
              ? wifiDirect.active
                ? "Stopping..."
                : "Starting..."
              : wifiDirect.active
                ? "Stop Wi-Fi Direct"
                : "Enable Wi-Fi Direct"}
          </button>
        </div>

        {wifiDirect.error && (
          <p className="relative mt-3 rounded-xl border border-continuity-red/30 bg-continuity-red/10 px-3 py-2 text-xs text-red-200">
            {wifiDirect.error}
          </p>
        )}

        {wifiDirect.active && wifiDirect.ssid && (
          <div className="relative mt-4 flex flex-wrap items-center gap-2 border-t border-white/[0.06] pt-3.5">
            <span className="rounded-lg border border-continuity-teal/25 bg-continuity-teal/10 px-2.5 py-1 font-mono text-[11px] text-[#7CE6FF]">
              SSID: {wifiDirect.ssid}
            </span>
            {wifiDirect.passphrase && (
              <span className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-black/25 px-2.5 py-1 font-mono text-[11px] text-slate-200">
                <span>
                  Pass: {showWfdPass ? wifiDirect.passphrase : "••••••••••••"}
                </span>
                <button
                  type="button"
                  aria-label={showWfdPass ? "Hide Wi-Fi Direct passphrase" : "Show Wi-Fi Direct passphrase"}
                  onClick={() => setShowWfdPass((v) => !v)}
                  className="text-slate-400 hover:text-white"
                >
                  {showWfdPass ? <EyeOff className="h-3 w-3" /> : <Eye className="h-3 w-3" />}
                </button>
                <button
                  type="button"
                  aria-label="Copy Wi-Fi Direct passphrase"
                  onClick={() => void onCopyLocalText(wifiDirect.passphrase!, "Wi-Fi Direct passphrase")}
                  className="text-slate-400 hover:text-white"
                >
                  <Copy className="h-3 w-3" />
                </button>
              </span>
            )}
            {wifiDirect.endpoint_url && (
              <span className="rounded-lg border border-white/10 bg-black/25 px-2.5 py-1 font-mono text-[11px] text-slate-300">
                {wifiDirect.endpoint_url}
              </span>
            )}
            <button
              type="button"
              onClick={onOpenQrPairing}
              className="ml-auto inline-flex items-center gap-1.5 rounded-full border border-continuity-blue/30 bg-continuity-blue/15 px-3 py-1 text-[11px] font-medium text-blue-200 hover:bg-continuity-blue/25"
            >
              <QrCode className="h-3 w-3" aria-hidden="true" />
              Show Direct QR
            </button>
          </div>
        )}
      </section>

      {/* Device grid or empty state */}
      {peers.length === 0 ? (
        <div className="glass-card flex flex-col items-center justify-center overflow-hidden px-6 py-16 text-center">
          <div className="relative flex h-24 w-24 items-center justify-center">
            <span className="absolute inset-0 animate-breathe rounded-full border border-continuity-blue/30" />
            <span
              className="absolute inset-3 animate-breathe rounded-full border border-continuity-blue/20"
              style={{ animationDelay: "0.8s" }}
            />
            <span className="icon-tile relative flex h-14 w-14 items-center justify-center rounded-full">
              <Network className="h-6 w-6 text-continuity-blue" aria-hidden="true" />
            </span>
          </div>
          <h2 className="mt-5 font-display text-base font-semibold tracking-tight text-white">
            No devices connected yet
          </h2>
          <p className="mt-1.5 max-w-md text-xs leading-relaxed text-slate-400">
            Scan the desktop QR code from Bifrost Android or configure explicit LAN / Tailscale peer
            endpoints in Settings.
          </p>
          <button type="button" onClick={onOpenQrPairing} className="btn-primary mt-6">
            <QrCode className="h-3.5 w-3.5" aria-hidden="true" />
            Open QR Pairing
          </button>
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
          {peers.map((peer, index) => {
            const isRinging = Boolean(ringingPeers[peer.device_id]);
            const showUrlDrawer = urlDrawerPeer === peer.device_id;
            const meta = PLATFORM_META[peer.platform] ?? PLATFORM_META.linux;
            const PlatformIcon = meta.Icon;
            return (
              <article
                key={peer.device_id}
                className="glass-card-hover animate-scale-in overflow-hidden p-5"
                style={{ animationDelay: `${Math.min(index, 6) * 45}ms` }}
              >
                {/* Ambient platform glow */}
                <div
                  aria-hidden="true"
                  className={`pointer-events-none absolute -left-10 -top-12 h-36 w-36 rounded-full blur-3xl ${meta.glow}`}
                />

                <div className="relative flex items-start justify-between gap-3">
                  <div className="flex min-w-0 items-center gap-3.5">
                    <div className="icon-tile relative flex h-12 w-12 shrink-0 items-center justify-center">
                      <PlatformIcon className={`h-[22px] w-[22px] ${meta.tint}`} aria-hidden="true" />
                      <span className="absolute -bottom-0.5 -right-0.5 flex h-3.5 w-3.5 items-center justify-center rounded-full bg-obsidian-950">
                        <span
                          className={`h-2 w-2 rounded-full ${
                            peer.sync_paused ? "bg-continuity-amber" : "bg-continuity-green"
                          }`}
                        />
                      </span>
                    </div>
                    <div className="min-w-0">
                      <h2 className="truncate font-display text-[15px] font-semibold tracking-[-0.01em] text-white">
                        {peer.device_name}
                      </h2>
                      <div className="mt-1 flex flex-wrap items-center gap-1.5">
                        <span
                          className={`rounded-full border px-2 py-px text-[9.5px] font-semibold uppercase tracking-wider ${transportBadgeClasses(
                            peer.transport_kind
                          )}`}
                        >
                          {transportLabel(peer.transport_kind)}
                        </span>
                        {peer.rtt_ms !== null && (
                          <span className="chip py-px font-mono tabular-nums">{peer.rtt_ms} ms</span>
                        )}
                        <span className="text-[10.5px] text-slate-500">{meta.label}</span>
                      </div>
                    </div>
                  </div>

                  <div className="shrink-0 rounded-full border border-white/[0.06] bg-black/20 px-2.5 py-1">
                    <BatteryGlyph percent={peer.battery_percent} charging={peer.is_charging} />
                  </div>
                </div>

                <p className="relative mt-3 truncate font-mono text-[10.5px] text-slate-500">
                  {peer.device_id} · v{peer.app_version} · {peer.clipboard_mode}
                </p>

                {/* Continuity action tiles */}
                <div className="relative mt-4 grid grid-cols-5 gap-1 border-t border-white/[0.05] pt-3">
                  <ActionTile
                    label="Mirror Screen"
                    onClick={() => onMirrorPeer(peer.device_id)}
                    icon={<Smartphone className="h-4 w-4 text-continuity-blue" aria-hidden="true" />}
                  />
                  <ActionTile
                    label="Send File"
                    onClick={() => onSendFileToPeer(peer.device_id)}
                    icon={<Upload className="h-4 w-4 text-continuity-green" aria-hidden="true" />}
                  />
                  <ActionTile
                    label="Remote Camera"
                    onClick={() => onCameraPeer(peer.device_id)}
                    icon={<Camera className="h-4 w-4 text-continuity-violet" aria-hidden="true" />}
                  />
                  <ActionTile
                    label={isRinging ? "Stop Ring" : "Find / Ring"}
                    active={isRinging}
                    activeClass="border-continuity-red/40 bg-continuity-red/25 shadow-[0_0_18px_rgba(255,69,58,0.35)]"
                    onClick={() => {
                      const next = !isRinging;
                      setRingingPeers((prev) => ({ ...prev, [peer.device_id]: next }));
                      onRingPeer(peer.device_id, next);
                    }}
                    icon={
                      isRinging ? (
                        <BellOff className="h-4 w-4 text-red-200" aria-hidden="true" />
                      ) : (
                        <BellRing className="h-4 w-4 text-continuity-amber" aria-hidden="true" />
                      )
                    }
                  />
                  <ActionTile
                    label="Open URL"
                    active={showUrlDrawer}
                    activeClass="border-continuity-teal/40 bg-continuity-teal/20"
                    onClick={() => setUrlDrawerPeer(showUrlDrawer ? null : peer.device_id)}
                    icon={<ExternalLink className="h-4 w-4 text-continuity-teal" aria-hidden="true" />}
                  />
                </div>

                {/* Inline URL push drawer */}
                {showUrlDrawer && (
                  <form
                    className="relative mt-3 flex animate-slide-down items-center gap-2"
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
                      className="input-field flex-1 rounded-full px-4"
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
