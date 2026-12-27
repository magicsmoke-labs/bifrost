import {
  AlertCircle,
  ArrowDownLeft,
  ArrowUpRight,
  BellOff,
  BellRing,
  CheckCircle2,
  Info,
  UploadCloud,
} from "lucide-react";
import { Sidebar } from "./components/Sidebar";
import { ClipboardView } from "./components/views/ClipboardView";
import { FileTransferView } from "./components/views/FileTransferView";
import { MeshHubView } from "./components/views/MeshHubView";
import { NotificationsMediaView } from "./components/views/NotificationsMediaView";
import { SettingsQrView } from "./components/views/SettingsQrView";
import { StreamView } from "./components/views/StreamView";
import { useBifrostDashboard } from "./hooks/useBifrostDashboard";
import { formatBytes, formatSpeed } from "./lib/format";
import * as api from "./lib/tauri";

export function App() {
  const {
    snapshot,
    activeTab,
    setActiveTab,
    selectedTransferTarget,
    setSelectedTransferTarget,
    selectedStreamPeer,
    setSelectedStreamPeer,
    streamMode,
    setStreamMode,
    dragHoverCount,
    toasts,
    pushToast,
    refreshSnapshot,
  } = useBifrostDashboard();

  const handleTogglePause = async () => {
    await api.toggleSyncPause();
    await refreshSnapshot();
  };

  const handlePickAndSend = async (targetOverride?: string | null) => {
    const target = targetOverride !== undefined ? targetOverride : selectedTransferTarget;
    const chosen = await api.pickAndSendFile(target);
    if (chosen) {
      setActiveTab("transfers");
      pushToast("success", `Sending ${chosen}`);
    }
  };

  const handleMirrorPeer = (peerId: string) => {
    setSelectedStreamPeer(peerId);
    setStreamMode("screen");
    setActiveTab("stream");
    void api.startScreenMirror(peerId, 1080, 20, 70);
  };

  const handleCameraPeer = (peerId: string) => {
    setSelectedStreamPeer(peerId);
    setStreamMode("camera");
    setActiveTab("stream");
    void api.startRemoteCamera(peerId, "back", 75);
  };

  return (
    <div className="relative flex h-screen w-screen overflow-hidden bg-obsidian-950 text-slate-50">
      <Sidebar
        activeTab={activeTab}
        onSelectTab={setActiveTab}
        appVersion={snapshot.app_version}
        peerCount={snapshot.peers.length}
        activeTransferCount={snapshot.active_transfers.length}
        notifCount={snapshot.notifications.length}
        syncPaused={snapshot.sync_paused}
        listenAddr={snapshot.listen_addr}
        onTogglePause={() => void handleTogglePause()}
        onMinimizeToTray={() => void api.closeToTray()}
      />

      <main className="relative flex-1 overflow-y-auto px-7 py-6">
        {/* Global Live File Transfer Bar (visible while browsing other tabs) */}
        {activeTab !== "transfers" && snapshot.active_transfers.length > 0 && (() => {
          const primary = snapshot.active_transfers[0];
          const pct =
            primary.total_bytes > 0
              ? Math.min(100, Math.round((primary.transferred_bytes / primary.total_bytes) * 100))
              : 0;
          return (
            <button
              type="button"
              onClick={() => setActiveTab("transfers")}
              className="mb-5 block w-full cursor-pointer rounded-2xl border border-continuity-blue/30 bg-gradient-to-r from-continuity-blue/[0.14] to-continuity-teal/[0.06] px-4 py-3 text-left shadow-glass transition hover:border-continuity-blue/50"
            >
              <div className="flex items-center justify-between gap-3">
                <div className="flex min-w-0 items-center gap-2 text-xs font-semibold text-slate-100">
                  {primary.direction === "outgoing" ? (
                    <ArrowUpRight className="h-4 w-4 shrink-0 text-continuity-blue" aria-hidden="true" />
                  ) : (
                    <ArrowDownLeft className="h-4 w-4 shrink-0 text-emerald-400" aria-hidden="true" />
                  )}
                  <span className="truncate">
                    {primary.direction === "outgoing" ? "Sending" : "Receiving"} {primary.file_name}
                  </span>
                  {snapshot.active_transfers.length > 1 && (
                    <span className="shrink-0 rounded-full bg-white/10 px-2 py-0.5 text-[10px] text-slate-300">
                      +{snapshot.active_transfers.length - 1} more
                    </span>
                  )}
                </div>
                <div className="flex shrink-0 items-center gap-2.5 font-mono text-[11px] tabular-nums">
                  <span className="font-semibold text-blue-200">{formatSpeed(primary.speed_mbps)}</span>
                  <span className="text-slate-400">
                    {formatBytes(primary.transferred_bytes)} / {formatBytes(primary.total_bytes)}
                  </span>
                  <span className="font-semibold text-white">{pct}%</span>
                </div>
              </div>
              <div className="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-black/35">
                <div
                  className="h-full rounded-full bg-gradient-to-r from-continuity-blue to-continuity-teal transition-[width] duration-150 ease-apple"
                  style={{ width: `${pct}%` }}
                />
              </div>
            </button>
          );
        })()}
        {/* Global Find My Device ring banner */}
        {snapshot.ring_active && (
          <div className="mb-5 flex animate-slide-down items-center justify-between gap-3 rounded-2xl border border-continuity-amber/30 bg-gradient-to-r from-continuity-amber/[0.16] to-continuity-amber/[0.06] px-4 py-2.5 shadow-glass">
            <div className="flex items-center gap-2.5 text-xs font-semibold text-amber-100">
              <span className="flex h-7 w-7 items-center justify-center rounded-full bg-continuity-amber/25">
                <BellRing className="h-3.5 w-3.5 animate-bounce text-amber-200" aria-hidden="true" />
              </span>
              <span>{snapshot.status_banner || "Find My Device alert is ringing on this PC"}</span>
            </div>
            <button
              type="button"
              onClick={() => void api.stopLocalRing()}
              className="btn-danger"
            >
              <BellOff className="h-3.5 w-3.5" aria-hidden="true" />
              Stop Ringing
            </button>
          </div>
        )}

        {!snapshot.ring_active && snapshot.status_banner && (
          <div className="mb-5 flex animate-slide-down items-center gap-2 rounded-2xl border border-white/[0.07] bg-white/[0.04] px-3.5 py-2 text-xs text-amber-200 shadow-glass">
            <Info className="h-3.5 w-3.5 shrink-0 text-continuity-amber" aria-hidden="true" />
            {snapshot.status_banner}
          </div>
        )}

        <div
          key={activeTab}
          className={`view-enter mx-auto w-full max-w-[1180px] ${activeTab === "stream" ? "h-full" : ""}`}
        >
        {activeTab === "mesh" && (
          <MeshHubView
            peers={snapshot.peers}
            listenAddr={snapshot.listen_addr}
            syncPaused={snapshot.sync_paused}
            wifiDirect={snapshot.wifi_direct}
            onToggleWifiDirect={async (enabled) => {
              try {
                const st = await api.setWifiDirectEnabled(enabled);
                await refreshSnapshot();
                if (st?.error) {
                  pushToast("error", st.error);
                } else {
                  pushToast(
                    "success",
                    st?.active
                      ? `Wi-Fi Direct active (${st.ssid ?? "Direct P2P"})`
                      : "Wi-Fi Direct stopped"
                  );
                }
              } catch (err) {
                pushToast("error", String(err));
              }
            }}
            onCopyLocalText={async (text, label) => {
              await api.copyTextLocal(text);
              pushToast("success", `${label} copied`);
            }}
            onOpenQrPairing={() => setActiveTab("settings")}
            onMirrorPeer={handleMirrorPeer}
            onCameraPeer={handleCameraPeer}
            onSendFileToPeer={(peerId) => void handlePickAndSend(peerId)}
            onRingPeer={(peerId, enable) => {
              void api.ringPeer(peerId, enable, enable ? "Find My Device" : "Stopped");
              pushToast("info", enable ? "Ringing peer device..." : "Stopped ring alert");
            }}
            onOpenUrlOnPeer={async (peerId, url) => {
              try {
                await api.openUrlOnPeer(peerId, url);
                pushToast("success", "Sent URL to peer");
              } catch (err) {
                pushToast("error", String(err));
              }
            }}
          />
        )}

        {activeTab === "clipboard" && (
          <ClipboardView
            history={snapshot.clipboard_history}
            syncPaused={snapshot.sync_paused}
            onRecopy={async (id) => {
              await api.recopyClipboardItem(id);
              pushToast("success", "Copied to local & mesh clipboard");
            }}
            onPushText={async (text) => {
              await api.pushTextClipboard(text);
              pushToast("success", "Broadcast text to connected peers");
            }}
            onClearHistory={async () => {
              await api.clearClipboardHistory();
              pushToast("info", "Cleared clipboard history");
            }}
            onTogglePause={handleTogglePause}
          />
        )}

        {activeTab === "transfers" && (
          <FileTransferView
            peers={snapshot.peers}
            selectedTarget={selectedTransferTarget}
            onSelectTarget={setSelectedTransferTarget}
            activeTransfers={snapshot.active_transfers}
            history={snapshot.transfer_history}
            onPickAndSend={() => handlePickAndSend()}
            onCancelTransfer={async (id) => {
              await api.cancelTransfer(id);
              pushToast("info", "Transfer cancelled");
            }}
            onOpenDownloads={api.openDownloadsFolder}
          />
        )}

        {activeTab === "stream" && (
          <StreamView
            peers={snapshot.peers}
            mode={streamMode}
            onModeChange={setStreamMode}
            selectedPeer={selectedStreamPeer}
            onSelectPeer={setSelectedStreamPeer}
            screenSession={snapshot.screen_session}
            cameraSession={snapshot.camera_session}
            onStartScreen={api.startScreenMirror}
            onStopScreen={api.stopScreenMirror}
            onConfigureScreen={api.configureScreenMirror}
            onSendInput={api.sendRemoteInput}
            onStartCamera={api.startRemoteCamera}
            onStopCamera={api.stopRemoteCamera}
            onSwitchCamera={api.switchRemoteCamera}
            onCapturePhoto={async (peerId, sessionId) => {
              await api.captureRemotePhoto(peerId, sessionId);
              pushToast("success", "Photo capture requested — saving to Downloads");
            }}
          />
        )}

        {activeTab === "notifications" && (
          <NotificationsMediaView
            activeCall={snapshot.active_call}
            remoteMedia={snapshot.remote_media}
            notifications={snapshot.notifications}
            onCallAction={api.sendCallAction}
            onMediaCommand={api.sendMediaCommand}
            onDismissNotification={api.dismissNotification}
            onClearAllNotifications={api.clearAllNotifications}
            onReplyNotification={async (peerId, key, text) => {
              await api.replyNotification(peerId, key, text);
              pushToast("success", "Reply sent");
            }}
          />
        )}

        {activeTab === "settings" && (
          <SettingsQrView
            pairing={snapshot.pairing}
            settings={snapshot.settings}
            onSaveSettings={async (next) => {
              await api.saveSettings(next);
              await refreshSnapshot();
              pushToast("success", "Settings saved");
            }}
            onCopyLocalText={async (text, label) => {
              await api.copyTextLocal(text);
              pushToast("success", `${label} copied`);
            }}
            onGenerateKey={api.generateNewPairingKey}
          />
        )}
        </div>
      </main>

      {/* Global Native Drag-and-Drop Overlay */}
      {dragHoverCount > 0 && (
        <div className="pointer-events-none fixed inset-0 z-40 flex animate-fade-in items-center justify-center bg-obsidian-950/60 backdrop-blur-xl">
          <div className="glass-popover flex animate-scale-in flex-col items-center rounded-[28px] px-14 py-11 text-center">
            <div className="relative flex h-20 w-20 items-center justify-center">
              <span className="absolute inset-0 animate-breathe rounded-full bg-continuity-blue/30" />
              <span className="icon-tile relative flex h-16 w-16 items-center justify-center rounded-full">
                <UploadCloud className="h-8 w-8 text-continuity-blue" aria-hidden="true" />
              </span>
            </div>
            <p className="mt-4 font-display text-lg font-semibold tracking-tight text-white">
              Drop {dragHoverCount} file{dragHoverCount === 1 ? "" : "s"} to send
            </p>
            <p className="mt-1.5 text-xs text-slate-400">
              Target:{" "}
              {selectedTransferTarget
                ? snapshot.peers.find((p) => p.device_id === selectedTransferTarget)
                    ?.device_name ?? selectedTransferTarget
                : "All Connected Devices"}
            </p>
          </div>
        </div>
      )}

      {/* Toast Stack */}
      <div
        aria-live="polite"
        className="pointer-events-none fixed bottom-4 right-4 z-50 flex flex-col gap-2"
      >
        {toasts.map((t) => (
          <div
            key={t.id}
            className="glass-popover flex animate-toast-in items-center gap-2.5 rounded-full py-2 pl-2.5 pr-4 text-xs font-medium text-slate-100"
          >
            {t.kind === "error" ? (
              <AlertCircle className="h-4 w-4 shrink-0 text-continuity-red" aria-hidden="true" />
            ) : t.kind === "success" ? (
              <CheckCircle2 className="h-4 w-4 shrink-0 text-continuity-green" aria-hidden="true" />
            ) : (
              <Info className="h-4 w-4 shrink-0 text-continuity-blue" aria-hidden="true" />
            )}
            <span>{t.text}</span>
          </div>
        ))}
      </div>
    </div>
  );
}
export default App;
