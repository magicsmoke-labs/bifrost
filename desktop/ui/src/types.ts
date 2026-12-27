export type NavTab =
  | "mesh"
  | "clipboard"
  | "transfers"
  | "stream"
  | "notifications"
  | "settings";

export type PlatformKind = "windows" | "linux" | "android";
export type TransportKind = "wifi_direct" | "lan" | "tailscale" | "wan" | "relay";

export interface WifiDirectStatusDto {
  supported: boolean;
  active: boolean;
  ssid: string | null;
  passphrase: string | null;
  host_ip: string | null;
  port: number;
  endpoint_url: string | null;
  connected_clients: number;
  error: string | null;
}

export interface PeerDto {
  device_id: string;
  device_name: string;
  platform: PlatformKind;
  app_version: string;
  battery_percent: number | null;
  is_charging: boolean | null;
  screen_on: boolean;
  clipboard_mode: string;
  sync_paused: boolean;
  transport_kind: TransportKind;
  rtt_ms: number | null;
}

export interface ClipboardItemDto {
  id: number;
  mime: string;
  sha256: string;
  byte_len: number;
  text_preview: string | null;
  from_device: string;
  captured_at_ms: number;
}

export interface TransferDto {
  transfer_id: string;
  file_name: string;
  direction: "outgoing" | "incoming";
  peer_name: string;
  transferred_bytes: number;
  total_bytes: number;
  speed_mbps: number;
  state: "in_progress" | "completed" | "cancelled" | "failed";
  error: string | null;
  final_path: string | null;
}

export interface NotificationDto {
  notif_key: string;
  from_device_id: string;
  app_name: string;
  title: string;
  body: string;
  dismissible: boolean;
  can_reply: boolean;
  received_at_ms: number;
}

export interface ActiveCallDto {
  from_device_id: string;
  call_id: string;
  state: string;
  caller_name: string;
  caller_number: string;
}

export interface RemoteMediaDto {
  from_device_id: string;
  title: string;
  artist: string;
  album: string;
  is_playing: boolean;
  volume_percent: number | null;
}

export interface ScreenSessionDto {
  peer_device_id: string;
  session_id: string;
  active: boolean;
  max_width: number;
  fps: number;
  quality: number;
  frame_counter: number;
  frame_width: number | null;
  frame_height: number | null;
  error: string | null;
}

export interface CameraSessionDto {
  peer_device_id: string;
  session_id: string;
  active: boolean;
  facing: string;
  quality: number;
  frame_counter: number;
  frame_width: number | null;
  frame_height: number | null;
  error: string | null;
}

export interface PairingInfoDto {
  pairing_uri: string;
  qr_svg: string;
  pairing_urls: string[];
  device_id: string;
  device_name: string;
}

export interface DesktopSettingsDto {
  device_id: string;
  device_name: string;
  pairing_key: string;
  listen_addr: string;
  peer_urls: string[];
  download_dir: string;
  heartbeat_secs: number;
  max_clipboard_mb: number;
  autostart: boolean;
  enable_notifications: boolean;
  enable_tray: boolean;
  wifi_direct_enabled: boolean;
}

export interface DashboardSnapshotDto {
  revision: number;
  app_version: string;
  protocol_version: number;
  local_device_id: string;
  local_device_name: string;
  listen_addr: string | null;
  sync_paused: boolean;
  ring_active: boolean;
  last_opened_url: string | null;
  status_banner: string | null;
  peers: PeerDto[];
  clipboard_history: ClipboardItemDto[];
  active_transfers: TransferDto[];
  transfer_history: TransferDto[];
  notifications: NotificationDto[];
  active_call: ActiveCallDto | null;
  remote_media: RemoteMediaDto | null;
  screen_session: ScreenSessionDto | null;
  camera_session: CameraSessionDto | null;
  wifi_direct: WifiDirectStatusDto;
  pairing: PairingInfoDto;
  settings: DesktopSettingsDto;
}

export interface StateUpdatedEvent {
  revision: number;
}

export interface StreamFrameEvent {
  kind: "screen" | "camera";
  session_id: string;
  frame_seq: number;
  width: number;
  height: number;
  codec: "jpeg" | "png";
}

export interface FileDropEvent {
  phase: "enter" | "drop" | "leave";
  paths: string[];
}

export interface ToastMessage {
  id: number;
  kind: "info" | "success" | "error";
  text: string;
}
