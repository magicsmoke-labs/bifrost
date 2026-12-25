import { useCallback, useEffect, useRef, useState } from "react";
import {
  getDashboardSnapshot,
  listenFileDrop,
  listenStateUpdated,
  MOCK_SNAPSHOT,
  notifyFrontendReady,
  sendFilesByPath,
} from "../lib/tauri";
import type { DashboardSnapshotDto, NavTab, ToastMessage } from "../types";

const TAB_ORDER: NavTab[] = [
  "mesh",
  "clipboard",
  "transfers",
  "stream",
  "notifications",
  "settings",
];

export function useBifrostDashboard() {
  const [snapshot, setSnapshot] = useState<DashboardSnapshotDto>(MOCK_SNAPSHOT);
  const [activeTab, setActiveTab] = useState<NavTab>("mesh");
  const [selectedTransferTarget, setSelectedTransferTarget] = useState<string | null>(null);
  const [selectedStreamPeer, setSelectedStreamPeer] = useState<string | null>(null);
  const [streamMode, setStreamMode] = useState<"screen" | "camera">("screen");
  const [dragHoverCount, setDragHoverCount] = useState<number>(0);
  const [toasts, setToasts] = useState<ToastMessage[]>([]);

  const toastIdRef = useRef(1);
  const inFlightRef = useRef(false);
  const queuedRef = useRef(false);
  const targetRef = useRef<string | null>(null);
  targetRef.current = selectedTransferTarget;

  const pushToast = useCallback((kind: ToastMessage["kind"], text: string) => {
    const id = toastIdRef.current++;
    setToasts((prev) => [...prev.slice(-3), { id, kind, text }]);
    window.setTimeout(() => {
      setToasts((prev) => prev.filter((t) => t.id !== id));
    }, 3400);
  }, []);

  const refreshSnapshot = useCallback(async () => {
    if (inFlightRef.current) {
      queuedRef.current = true;
      return;
    }
    inFlightRef.current = true;
    try {
      const next = await getDashboardSnapshot();
      setSnapshot(next);
    } catch (err) {
      console.error("Failed to fetch Bifrost dashboard snapshot:", err);
    } finally {
      inFlightRef.current = false;
      if (queuedRef.current) {
        queuedRef.current = false;
        void refreshSnapshot();
      }
    }
  }, []);

  // Initial hydration + reveal window with zero flash
  useEffect(() => {
    let active = true;
    (async () => {
      try {
        const initial = await getDashboardSnapshot();
        if (active) {
          setSnapshot(initial);
        }
      } catch (err) {
        console.error("Initial snapshot failed:", err);
      } finally {
        await notifyFrontendReady().catch(() => {});
      }
    })();
    return () => {
      active = false;
    };
  }, []);

  // Coalesced Rust push events
  useEffect(() => {
    let unlistenState: (() => void) | null = null;
    let unlistenDrop: (() => void) | null = null;
    let disposed = false;

    void listenStateUpdated(() => {
      if (!disposed) {
        void refreshSnapshot();
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlistenState = fn;
    });

    void listenFileDrop((ev) => {
      if (disposed) return;
      if (ev.phase === "enter") {
        setDragHoverCount(Math.max(1, ev.paths.length));
      } else if (ev.phase === "leave") {
        setDragHoverCount(0);
      } else if (ev.phase === "drop") {
        setDragHoverCount(0);
        if (ev.paths.length > 0) {
          setActiveTab("transfers");
          void sendFilesByPath(ev.paths, targetRef.current)
            .then(() => {
              pushToast(
                "success",
                `Queued ${ev.paths.length} file${ev.paths.length === 1 ? "" : "s"} for transfer`
              );
            })
            .catch((err) => {
              pushToast("error", `Drop transfer failed: ${String(err)}`);
            });
        }
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlistenDrop = fn;
    });

    return () => {
      disposed = true;
      if (unlistenState) unlistenState();
      if (unlistenDrop) unlistenDrop();
    };
  }, [pushToast, refreshSnapshot]);

  // Global keyboard shortcuts: Ctrl+1..6
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey) {
        const idx = Number(e.key) - 1;
        if (idx >= 0 && idx < TAB_ORDER.length) {
          e.preventDefault();
          setActiveTab(TAB_ORDER[idx]);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  // Auto-select default stream peer when peers appear
  useEffect(() => {
    if (!selectedStreamPeer && snapshot.peers.length > 0) {
      const preferred =
        snapshot.peers.find((p) => p.platform === "android") ?? snapshot.peers[0];
      setSelectedStreamPeer(preferred.device_id);
    }
  }, [selectedStreamPeer, snapshot.peers]);

  return {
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
  };
}
