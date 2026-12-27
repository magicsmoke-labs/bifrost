import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import * as api from "../lib/tauri";

vi.mock("../lib/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../lib/tauri")>();
  return {
    ...actual,
    notifyFrontendReady: vi.fn().mockResolvedValue(undefined),
    getDashboardSnapshot: vi.fn().mockResolvedValue({
      ...actual.MOCK_SNAPSHOT,
      peers: [
        {
          device_id: "android-1",
          device_name: "Pixel 9 Pro",
          platform: "android",
          app_version: "2.0.0",
          battery_percent: 88,
          is_charging: true,
          screen_on: true,
          clipboard_mode: "privileged_root",
          sync_paused: false,
          transport_kind: "lan",
          rtt_ms: 4,
        },
      ],
      clipboard_history: [
        {
          id: 1,
          mime: "text/plain;charset=utf-8",
          sha256: "abc123",
          byte_len: 11,
          text_preview: "hello world",
          from_device: "Pixel 9 Pro",
          captured_at_ms: Date.now(),
        },
      ],
      notifications: [
        {
          notif_key: "n1",
          from_device_id: "android-1",
          app_name: "Messages",
          title: "Alice",
          body: "See you at 5!",
          dismissible: true,
          can_reply: true,
          received_at_ms: Date.now(),
        },
      ],
      active_transfers: [
        {
          transfer_id: "tx-1",
          file_name: "video.mp4",
          direction: "outgoing",
          peer_name: "Pixel 9 Pro",
          transferred_bytes: 25 * 1024 * 1024,
          total_bytes: 50 * 1024 * 1024,
          speed_mbps: 18.4,
          state: "in_progress",
          error: null,
          final_path: null,
        },
      ],
    }),
    toggleSyncPause: vi.fn().mockResolvedValue(undefined),
    setWifiDirectEnabled: vi.fn().mockResolvedValue({
      supported: true,
      active: true,
      ssid: "DIRECT-BF-Test",
      passphrase: "TESTPASSWORD1234",
      host_ip: "192.168.137.1",
      port: 9477,
      endpoint_url: "ws://192.168.137.1:9477/v1/bifrost",
      connected_clients: 0,
      error: null,
    }),
    recopyClipboardItem: vi.fn().mockResolvedValue(undefined),
    replyNotification: vi.fn().mockResolvedValue(undefined),
    closeToTray: vi.fn().mockResolvedValue(undefined),
    listenStateUpdated: vi.fn().mockResolvedValue(() => {}),
    listenStreamFrame: vi.fn().mockResolvedValue(() => {}),
    listenFileDrop: vi.fn().mockResolvedValue(() => {}),
  };
});

describe("Bifrost Desktop UI", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("hydrates dashboard snapshot, calls frontend_ready, and renders connected peer card", async () => {
    render(<App />);
    await waitFor(() => {
      expect(screen.getByText("Pixel 9 Pro")).toBeInTheDocument();
    });
    expect(api.notifyFrontendReady).toHaveBeenCalledTimes(1);
    expect(screen.getAllByText("4 ms").length).toBeGreaterThanOrEqual(2);
  });

  it("navigates across all 6 views via sidebar and Ctrl+number shortcuts", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByText("Pixel 9 Pro")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: /Clipboard Hub/i }));
    expect(screen.getByText("hello world")).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "3", ctrlKey: true });
    expect(screen.getByText(/Streamed 256 KiB chunked file drops/i)).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "4", ctrlKey: true });
    expect(screen.getByText(/Screen Mirror & Remote Camera/i)).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "5", ctrlKey: true });
    expect(screen.getByText("See you at 5!")).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "6", ctrlKey: true });
    expect(screen.getByText(/Settings & QR Pairing/i)).toBeInTheDocument();
  });

  it("invokes closeToTray when Minimize to Tray button is clicked", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByText("Pixel 9 Pro")).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: /Minimize to Tray/i }));
    expect(api.closeToTray).toHaveBeenCalledTimes(1);
  });

  it("submits quick reply on mirrored notifications", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByText("Pixel 9 Pro")).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: /Notifs & Media/i }));

    const input = screen.getByLabelText(/Quick reply to Alice/i);
    fireEvent.change(input, { target: { value: "On my way!" } });
    fireEvent.click(screen.getByRole("button", { name: /^Reply$/i }));

    await waitFor(() => {
      expect(api.replyNotification).toHaveBeenCalledWith("android-1", "n1", "On my way!");
    });
  });

  it("renders live transfer progress bar and speed globally and in File Transfer view", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByText(/Sending video\.mp4/i)).toBeInTheDocument());
    expect(screen.getByText("18.4 MB/s")).toBeInTheDocument();
    expect(screen.getByText("50%")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /File Transfer/i }));
    expect(screen.getByText("video.mp4")).toBeInTheDocument();
    expect(screen.getByText("18.4 MB/s")).toBeInTheDocument();
  });

  it("toggles Wi-Fi Direct direct link from Mesh Hub", async () => {
    render(<App />);
    const enableBtn = await screen.findByRole("button", { name: /Enable Wi-Fi Direct/i });
    fireEvent.click(enableBtn);
    await waitFor(() => {
      expect(api.setWifiDirectEnabled).toHaveBeenCalledWith(true);
    });
  });
});
