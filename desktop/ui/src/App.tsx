import { BellOff, BellRing, UploadCloud } from "lucide-react";
import { Sidebar } from "./components/Sidebar";
import { ClipboardView } from "./components/views/ClipboardView";
import { FileTransferView } from "./components/views/FileTransferView";
import { MeshHubView } from "./components/views/MeshHubView";
import { NotificationsMediaView } from "./components/views/NotificationsMediaView";
import { SettingsQrView } from "./components/views/SettingsQrView";
import { StreamView } from "./components/views/StreamView";
import { useBifrostDashboard } from "./hooks/useBifrostDashboard";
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
        notifCount={snapshot.notifications.length}
        syncPaused={snapshot.sync_paused}
        listenAddr={snapshot.listen_addr}
        onTogglePause={() => void handleTogglePause()}
        onMinimizeToTray={() => void api.closeToTray()}
      />

      <main className="relative flex-1 overflow-y-auto px-6 py-5">
        {/* Global Find My Device ring banner */}
        {snapshot.ring_active && (
          <div className="mb-4 flex items-center justify-between gap-3 rounded-2xl border border-amber-400/40 bg-amber-500/15 px-4 py-2.5">
            <div className="flex items-center gap-2 text-xs font-semibold text-amber-200">
              <BellRing className="h-4 w-4 animate-bounce" aria-hidden="true" />
              <span>{snapshot.status_banner || "Find My Device alert is ringing on this PC"}</span>
            </div>
            <button
              type="button"
              onClick={() => void api.stopLocalRing()}
              className="btn-danger px-3 py-1"
            >
              <BellOff className="h-3.5 w-3.5" aria-hidden="true" />
              Stop Ringing
            </button>
          </div>
        )}

        {!snapshot.ring_active && snapshot.status_banner && (
          <div className="mb-4 rounded-xl border border-white/[0.08] bg-obsidian-800 px-3.5 py-2 text-xs text-amber-300">
            {snapshot.status_banner}
          </div>
        )}

        {activeTab === "mesh" && (
          <MeshHubView
            peers={snapshot.peers}
            listenAddr={snapshot.listen_addr}
            syncPaused={snapshot.sync_paused}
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
      </main>

      {/* Global Native Drag-and-Drop Overlay */}
      {dragHoverCount > 0 && (
        <div className="pointer-events-none fixed inset-0 z-40 flex items-center justify-center bg-obsidian-950/75 backdrop-blur-md">
          <div className="flex flex-col items-center rounded-3xl border-2 border-dashed border-blue-400/70 bg-obsidian-850/95 px-12 py-10 text-center shadow-2xl">
            <UploadCloud className="h-12 w-12 text-blue-400" aria-hidden="true" />
            <p className="mt-3 text-base font-bold text-slate-50">
              Drop {dragHoverCount} file{dragHoverCount === 1 ? "" : "s"} to send
            </p>
            <p className="mt-1 text-xs text-slate-300">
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
            className={`rounded-xl border px-3.5 py-2 text-xs font-medium shadow-xl backdrop-blur-md ${
              t.kind === "error"
                ? "border-red-500/40 bg-red-950/90 text-red-100"
                : t.kind === "success"
                  ? "border-emerald-500/40 bg-emerald-950/90 text-emerald-100"
                  : "border-white/15 bg-obsidian-800/95 text-slate-100"
            }`}
          >
            {t.text}
          </div>
        ))}
      </div>
    </div>
  );
}
export default App;
