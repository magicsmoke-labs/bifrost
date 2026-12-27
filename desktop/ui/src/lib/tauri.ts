import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  DashboardSnapshotDto,
  DesktopSettingsDto,
  FileDropEvent,
  PairingInfoDto,
  StateUpdatedEvent,
  StreamFrameEvent,
} from "../types";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function toUint8Array(raw: unknown): Uint8Array {
  if (raw instanceof ArrayBuffer) {
    return new Uint8Array(raw);
  }
  if (raw instanceof Uint8Array) {
    return raw;
  }
  if (Array.isArray(raw)) {
    return new Uint8Array(raw as number[]);
  }
  return new Uint8Array();
}

export const MOCK_SNAPSHOT: DashboardSnapshotDto = {
  revision: 0,
  app_version: "2.0.0",
  protocol_version: 2,
  local_device_id: "desktop-preview",
  local_device_name: "Bifrost-Desktop",
  listen_addr: "0.0.0.0:9477",
  sync_paused: false,
  ring_active: false,
  last_opened_url: null,
  status_banner: null,
  peers: [],
  clipboard_history: [],
  active_transfers: [],
  transfer_history: [],
  notifications: [],
  active_call: null,
  remote_media: null,
  screen_session: null,
  camera_session: null,
  wifi_direct: {
    supported: true,
    active: false,
    ssid: null,
    passphrase: null,
    host_ip: null,
    port: 9477,
    endpoint_url: null,
    connected_clients: 0,
    error: null,
  },
  pairing: {
    pairing_uri: "bifrost://pair?v=2",
    qr_svg: "",
    pairing_urls: ["ws://127.0.0.1:9477/v2/bifrost"],
    device_id: "desktop-preview",
    device_name: "Bifrost-Desktop",
  },
  settings: {
    device_id: "desktop-preview",
    device_name: "Bifrost-Desktop",
    pairing_key: "0".repeat(64),
    listen_addr: "0.0.0.0:9477",
    peer_urls: [],
    download_dir: "Downloads/Bifrost",
    heartbeat_secs: 60,
    max_clipboard_mb: 16,
    autostart: true,
    enable_notifications: true,
    enable_tray: true,
    wifi_direct_enabled: false,
  },
};

export async function notifyFrontendReady(): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke("frontend_ready");
}

export async function getDashboardSnapshot(): Promise<DashboardSnapshotDto> {
  if (!isTauriRuntime()) return MOCK_SNAPSHOT;
  return invoke<DashboardSnapshotDto>("get_dashboard_snapshot");
}

export async function toggleSyncPause(): Promise<void> {
  await invoke("toggle_sync_pause");
}

export async function stopLocalRing(): Promise<void> {
  await invoke("stop_local_ring");
}

export async function recopyClipboardItem(id: number): Promise<void> {
  await invoke("recopy_clipboard_item", { id });
}

export async function pushTextClipboard(text: string): Promise<void> {
  await invoke("push_text_clipboard", { text });
}

export async function clearClipboardHistory(): Promise<void> {
  await invoke("clear_clipboard_history");
}

export async function fetchClipboardImage(id: number): Promise<Uint8Array> {
  const res = await invoke<ArrayBuffer>("fetch_clipboard_image", { id });
  return toUint8Array(res);
}

export async function pickAndSendFile(targetDeviceId: string | null): Promise<string | null> {
  return invoke<string | null>("pick_and_send_file", {
    targetDeviceId,
  });
}

export async function sendFilesByPath(
  paths: string[],
  targetDeviceId: string | null
): Promise<void> {
  await invoke("send_files_by_path", {
    paths,
    targetDeviceId,
  });
}

export async function cancelTransfer(transferId: string): Promise<void> {
  await invoke("cancel_transfer", { transferId });
}

export async function openDownloadsFolder(): Promise<void> {
  await invoke("open_downloads_folder");
}

export async function startScreenMirror(
  targetDeviceId: string,
  maxWidth: number,
  fps: number,
  quality: number
): Promise<void> {
  await invoke("start_screen_mirror", {
    targetDeviceId,
    maxWidth,
    fps,
    quality,
  });
}

export async function stopScreenMirror(
  targetDeviceId: string,
  sessionId: string
): Promise<void> {
  await invoke("stop_screen_mirror", { targetDeviceId, sessionId });
}

export async function configureScreenMirror(
  targetDeviceId: string,
  sessionId: string,
  maxWidth: number,
  fps: number,
  quality: number
): Promise<void> {
  await invoke("configure_screen_mirror", {
    targetDeviceId,
    sessionId,
    maxWidth,
    fps,
    quality,
  });
}

export interface RemoteInputArgs {
  targetDeviceId: string;
  sessionId: string;
  kind: string;
  normX?: number;
  normY?: number;
  endNormX?: number;
  endNormY?: number;
  durationMs?: number;
  scrollDx?: number;
  scrollDy?: number;
  keyCode?: number | null;
  text?: string | null;
}

export async function sendRemoteInput(args: RemoteInputArgs): Promise<void> {
  await invoke("send_remote_input", {
    targetDeviceId: args.targetDeviceId,
    sessionId: args.sessionId,
    kind: args.kind,
    normX: args.normX ?? 0,
    normY: args.normY ?? 0,
    endNormX: args.endNormX ?? 0,
    endNormY: args.endNormY ?? 0,
    durationMs: args.durationMs ?? 0,
    scrollDx: args.scrollDx ?? 0,
    scrollDy: args.scrollDy ?? 0,
    keyCode: args.keyCode ?? null,
    text: args.text ?? null,
  });
}

export async function startRemoteCamera(
  targetDeviceId: string,
  facing: string,
  quality: number
): Promise<void> {
  await invoke("start_remote_camera", { targetDeviceId, facing, quality });
}

export async function stopRemoteCamera(
  targetDeviceId: string,
  sessionId: string
): Promise<void> {
  await invoke("stop_remote_camera", { targetDeviceId, sessionId });
}

export async function switchRemoteCamera(
  targetDeviceId: string,
  sessionId: string,
  facing: string
): Promise<void> {
  await invoke("switch_remote_camera", { targetDeviceId, sessionId, facing });
}

export async function captureRemotePhoto(
  targetDeviceId: string,
  sessionId: string
): Promise<void> {
  await invoke("capture_remote_photo", { targetDeviceId, sessionId });
}

export async function fetchStreamFrame(kind: "screen" | "camera"): Promise<Uint8Array> {
  const res = await invoke<ArrayBuffer>("fetch_stream_frame", { kind });
  return toUint8Array(res);
}

export async function ringPeer(
  targetDeviceId: string,
  enable: boolean,
  reason?: string
): Promise<void> {
  await invoke("ring_peer", {
    targetDeviceId,
    enable,
    reason: reason ?? null,
  });
}

export async function openUrlOnPeer(targetDeviceId: string, url: string): Promise<void> {
  await invoke("open_url_on_peer", { targetDeviceId, url });
}

export async function dismissNotification(notifKey: string): Promise<void> {
  await invoke("dismiss_notification", { notifKey });
}

export async function clearAllNotifications(): Promise<void> {
  await invoke("clear_all_notifications");
}

export async function replyNotification(
  targetDeviceId: string,
  notifKey: string,
  replyText: string
): Promise<void> {
  await invoke("reply_notification", { targetDeviceId, notifKey, replyText });
}

export async function sendCallAction(
  targetDeviceId: string,
  callId: string,
  action: string,
  callerName: string,
  callerNumber: string
): Promise<void> {
  await invoke("send_call_action", {
    targetDeviceId,
    callId,
    action,
    callerName,
    callerNumber,
  });
}

export async function sendMediaCommand(
  targetDeviceId: string | null,
  command: string,
  volumePercent: number | null
): Promise<void> {
  await invoke("send_media_command", {
    targetDeviceId,
    command,
    volumePercent,
  });
}

export async function saveSettings(settings: DesktopSettingsDto): Promise<PairingInfoDto> {
  return invoke<PairingInfoDto>("save_settings", { settings });
}

export async function setWifiDirectEnabled(enabled: boolean): Promise<DashboardSnapshotDto["wifi_direct"]> {
  return invoke<DashboardSnapshotDto["wifi_direct"]>("set_wifi_direct_enabled", { enabled });
}

export async function refreshWifiDirect(): Promise<void> {
  await invoke("refresh_wifi_direct");
}

export async function generateNewPairingKey(): Promise<string> {
  return invoke<string>("generate_new_pairing_key");
}

export async function copyTextLocal(text: string): Promise<void> {
  await invoke("copy_text_local", { text });
}

export async function closeToTray(): Promise<void> {
  await invoke("close_to_tray");
}

export async function quitApp(): Promise<void> {
  await invoke("quit_app");
}

export async function listenStateUpdated(
  handler: (event: StateUpdatedEvent) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) return () => {};
  return listen<StateUpdatedEvent>("bifrost://state-updated", (e) => handler(e.payload));
}

export async function listenStreamFrame(
  handler: (event: StreamFrameEvent) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) return () => {};
  return listen<StreamFrameEvent>("bifrost://stream-frame", (e) => handler(e.payload));
}

export async function listenFileDrop(
  handler: (event: FileDropEvent) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) return () => {};
  return listen<FileDropEvent>("bifrost://file-drop", (e) => handler(e.payload));
}
