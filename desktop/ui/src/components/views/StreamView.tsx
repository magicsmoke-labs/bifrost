import {
  Camera,
  ChevronLeft,
  Circle,
  CornerDownLeft,
  Lock,
  Play,
  RefreshCw,
  Send,
  Smartphone,
  Square,
  SquareStack,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { fetchStreamFrame, listenStreamFrame } from "../../lib/tauri";
import type {
  CameraSessionDto,
  PeerDto,
  ScreenSessionDto,
} from "../../types";

interface StreamViewProps {
  peers: PeerDto[];
  mode: "screen" | "camera";
  onModeChange: (mode: "screen" | "camera") => void;
  selectedPeer: string | null;
  onSelectPeer: (peerId: string | null) => void;
  screenSession: ScreenSessionDto | null;
  cameraSession: CameraSessionDto | null;
  onStartScreen: (peerId: string, maxWidth: number, fps: number, quality: number) => Promise<void>;
  onStopScreen: (peerId: string, sessionId: string) => Promise<void>;
  onConfigureScreen: (
    peerId: string,
    sessionId: string,
    maxWidth: number,
    fps: number,
    quality: number
  ) => Promise<void>;
  onSendInput: (args: {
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
  }) => Promise<void>;
  onStartCamera: (peerId: string, facing: string, quality: number) => Promise<void>;
  onStopCamera: (peerId: string, sessionId: string) => Promise<void>;
  onSwitchCamera: (peerId: string, sessionId: string, facing: string) => Promise<void>;
  onCapturePhoto: (peerId: string, sessionId: string) => Promise<void>;
}

export function StreamView({
  peers,
  mode,
  onModeChange,
  selectedPeer,
  onSelectPeer,
  screenSession,
  cameraSession,
  onStartScreen,
  onStopScreen,
  onConfigureScreen,
  onSendInput,
  onStartCamera,
  onStopCamera,
  onSwitchCamera,
  onCapturePhoto,
}: StreamViewProps) {
  const [fps, setFps] = useState(20);
  const [quality, setQuality] = useState(70);
  const [maxWidth] = useState(1080);
  const [facing, setFacing] = useState<"back" | "front">("back");
  const [cameraQuality] = useState(75);
  const [remoteText, setRemoteText] = useState("");
  const [hasFrame, setHasFrame] = useState(false);
  const [frameStats, setFrameStats] = useState<{ w: number; h: number; seq: number } | null>(null);
  const [ripple, setRipple] = useState<{ x: number; y: number; key: number } | null>(null);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const inFlightRef = useRef(false);
  const dragStartRef = useRef<{ x: number; y: number } | null>(null);

  const drawLatestFrame = useCallback(async (kind: "screen" | "camera", codec: "jpeg" | "png") => {
    if (inFlightRef.current) return;
    inFlightRef.current = true;
    try {
      const bytes = await fetchStreamFrame(kind);
      if (!bytes.byteLength) return;
      const mime = codec === "png" ? "image/png" : "image/jpeg";
      const blob = new Blob([bytes.buffer as ArrayBuffer], { type: mime });
      const bitmap = await createImageBitmap(blob);
      try {
        const canvas = canvasRef.current;
        if (canvas) {
          if (canvas.width !== bitmap.width || canvas.height !== bitmap.height) {
            canvas.width = bitmap.width;
            canvas.height = bitmap.height;
          }
          const ctx = canvas.getContext("2d");
          ctx?.drawImage(bitmap, 0, 0);
          setHasFrame(true);
        }
      } finally {
        bitmap.close();
      }
    } catch {
      // Drop malformed/stale frame silently
    } finally {
      inFlightRef.current = false;
    }
  }, []);

  useEffect(() => {
    setHasFrame(false);
    setFrameStats(null);
    let disposed = false;
    let unlisten: (() => void) | null = null;

    void listenStreamFrame((ev) => {
      if (disposed || ev.kind !== mode) return;
      setFrameStats({ w: ev.width, h: ev.height, seq: ev.frame_seq });
      void drawLatestFrame(ev.kind, ev.codec);
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });

    return () => {
      disposed = true;
      if (unlisten) unlisten();
    };
  }, [drawLatestFrame, mode]);

  const toNorm = (e: React.PointerEvent<HTMLCanvasElement> | React.WheelEvent<HTMLCanvasElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const nx = Math.min(1, Math.max(0, (e.clientX - rect.left) / Math.max(1, rect.width)));
    const ny = Math.min(1, Math.max(0, (e.clientY - rect.top) / Math.max(1, rect.height)));
    return { nx, ny };
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (mode !== "screen" || !screenSession?.active) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    const { nx, ny } = toNorm(e);
    dragStartRef.current = { x: nx, y: ny };
    setRipple({ x: nx * 100, y: ny * 100, key: Date.now() });
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (mode !== "screen" || !screenSession?.active) return;
    const start = dragStartRef.current;
    dragStartRef.current = null;
    if (!start) return;
    const { nx, ny } = toNorm(e);
    const dist = Math.hypot(nx - start.x, ny - start.y);
    const kind = dist < 0.02 ? "tap" : "swipe";
    const durationMs = kind === "tap" ? 50 : 220;
    void onSendInput({
      targetDeviceId: screenSession.peer_device_id,
      sessionId: screenSession.session_id,
      kind,
      normX: start.x,
      normY: start.y,
      endNormX: nx,
      endNormY: ny,
      durationMs,
    });
  };

  const handleWheel = (e: React.WheelEvent<HTMLCanvasElement>) => {
    if (mode !== "screen" || !screenSession?.active) return;
    const { nx, ny } = toNorm(e);
    void onSendInput({
      targetDeviceId: screenSession.peer_device_id,
      sessionId: screenSession.session_id,
      kind: "scroll",
      normX: nx,
      normY: ny,
      endNormX: nx,
      endNormY: ny,
      durationMs: 100,
      scrollDx: -e.deltaX,
      scrollDy: -e.deltaY,
    });
  };

  const isScreenActive = Boolean(screenSession?.active);
  const isCameraActive = Boolean(cameraSession?.active);
  const activeError = mode === "screen" ? screenSession?.error : cameraSession?.error;

  return (
    <div className="flex h-full flex-col gap-3.5">
      {/* Header + Mode Switcher */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-bold tracking-tight text-slate-50">
            Screen Mirror &amp; Remote Camera
          </h1>
          <p className="mt-0.5 text-xs text-slate-400">
            Low-latency Home Screen+ viewer with remote touch injection and CameraX preview.
          </p>
        </div>

        <div className="inline-flex rounded-xl border border-white/[0.08] bg-obsidian-900 p-1">
          <button
            type="button"
            onClick={() => onModeChange("screen")}
            className={`inline-flex cursor-pointer items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors ${
              mode === "screen"
                ? "bg-blue-500/20 text-blue-300"
                : "text-slate-400 hover:text-slate-100"
            }`}
          >
            <Smartphone className="h-3.5 w-3.5" aria-hidden="true" />
            Home Screen+
          </button>
          <button
            type="button"
            onClick={() => onModeChange("camera")}
            className={`inline-flex cursor-pointer items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors ${
              mode === "camera"
                ? "bg-purple-500/20 text-purple-300"
                : "text-slate-400 hover:text-slate-100"
            }`}
          >
            <Camera className="h-3.5 w-3.5" aria-hidden="true" />
            Remote Camera
          </button>
        </div>
      </div>

      {/* Studio Control Bar */}
      <div className="glass-card flex flex-wrap items-center gap-3 px-4 py-3">
        <div className="flex items-center gap-2">
          <label htmlFor="stream-peer" className="text-xs text-slate-400">
            Device
          </label>
          <select
            id="stream-peer"
            value={selectedPeer ?? ""}
            onChange={(e) => onSelectPeer(e.target.value || null)}
            className="input-field w-44 cursor-pointer"
          >
            <option value="">Select peer...</option>
            {peers.map((p) => (
              <option key={p.device_id} value={p.device_id}>
                {p.device_name}
              </option>
            ))}
          </select>
        </div>

        {mode === "screen" ? (
          <>
            <label className="flex items-center gap-2 text-xs text-slate-300">
              <span className="text-slate-400">FPS</span>
              <input
                type="range"
                min={5}
                max={30}
                value={fps}
                onChange={(e) => setFps(Number(e.target.value))}
                className="w-20 accent-blue-500"
              />
              <span className="w-6 font-mono text-[11px]">{fps}</span>
            </label>

            <label className="flex items-center gap-2 text-xs text-slate-300">
              <span className="text-slate-400">Quality</span>
              <input
                type="range"
                min={30}
                max={95}
                value={quality}
                onChange={(e) => setQuality(Number(e.target.value))}
                className="w-20 accent-blue-500"
              />
              <span className="w-7 font-mono text-[11px]">{quality}%</span>
            </label>

            <div className="ml-auto flex items-center gap-2">
              {isScreenActive && screenSession ? (
                <>
                  <button
                    type="button"
                    onClick={() =>
                      void onConfigureScreen(
                        screenSession.peer_device_id,
                        screenSession.session_id,
                        maxWidth,
                        fps,
                        quality
                      )
                    }
                    className="btn-secondary"
                  >
                    Apply
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      void onStopScreen(
                        screenSession.peer_device_id,
                        screenSession.session_id
                      )
                    }
                    className="btn-danger"
                  >
                    <Square className="h-3 w-3" aria-hidden="true" />
                    Stop Stream
                  </button>
                </>
              ) : (
                <button
                  type="button"
                  disabled={!selectedPeer}
                  onClick={() => {
                    if (selectedPeer) {
                      void onStartScreen(selectedPeer, maxWidth, fps, quality);
                    }
                  }}
                  className="btn-primary"
                >
                  <Play className="h-3.5 w-3.5" aria-hidden="true" />
                  Start Stream
                </button>
              )}
            </div>
          </>
        ) : (
          <div className="ml-auto flex flex-wrap items-center gap-2">
            {isCameraActive && cameraSession ? (
              <>
                <button
                  type="button"
                  onClick={() => {
                    const next = facing === "back" ? "front" : "back";
                    setFacing(next);
                    void onSwitchCamera(
                      cameraSession.peer_device_id,
                      cameraSession.session_id,
                      next
                    );
                  }}
                  className="btn-secondary"
                >
                  <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                  Switch ({facing === "back" ? "Rear" : "Front"})
                </button>
                <button
                  type="button"
                  onClick={() =>
                    void onCapturePhoto(
                      cameraSession.peer_device_id,
                      cameraSession.session_id
                    )
                  }
                  className="btn-primary"
                >
                  <Camera className="h-3.5 w-3.5" aria-hidden="true" />
                  Capture Photo to PC
                </button>
                <button
                  type="button"
                  onClick={() =>
                    void onStopCamera(
                      cameraSession.peer_device_id,
                      cameraSession.session_id
                    )
                  }
                  className="btn-danger"
                >
                  <Square className="h-3 w-3" aria-hidden="true" />
                  Stop Camera
                </button>
              </>
            ) : (
              <button
                type="button"
                disabled={!selectedPeer}
                onClick={() => {
                  if (selectedPeer) {
                    void onStartCamera(selectedPeer, facing, cameraQuality);
                  }
                }}
                className="btn-primary"
              >
                <Camera className="h-3.5 w-3.5" aria-hidden="true" />
                Start Camera Preview
              </button>
            )}
          </div>
        )}
      </div>

      {activeError && (
        <div className="rounded-xl border border-red-500/30 bg-red-500/15 px-3.5 py-2 text-xs text-red-200">
          Stream error: {activeError}
        </div>
      )}

      {/* Viewport Canvas */}
      <div className="glass-card relative flex min-h-[280px] flex-1 items-center justify-center overflow-hidden bg-obsidian-950/90 p-3">
        {(isScreenActive || isCameraActive) && frameStats && (
          <div className="pointer-events-none absolute left-3 top-3 z-10 flex items-center gap-2 rounded-full border border-white/10 bg-black/60 px-2.5 py-1 font-mono text-[10.5px] text-slate-200 backdrop-blur-sm">
            <span className="h-2 w-2 rounded-full bg-emerald-400" />
            <span>LIVE</span>
            <span className="text-slate-400">
              {frameStats.w}×{frameStats.h} · #{frameStats.seq}
            </span>
          </div>
        )}

        <div className="relative flex max-h-full max-w-full items-center justify-center">
          <canvas
            ref={canvasRef}
            onPointerDown={handlePointerDown}
            onPointerUp={handlePointerUp}
            onWheel={handleWheel}
            className={`max-h-[420px] max-w-full rounded-xl border border-white/10 shadow-2xl ${
              hasFrame ? "block" : "hidden"
            } ${mode === "screen" && isScreenActive ? "cursor-crosshair" : ""}`}
          />
          {ripple && hasFrame && mode === "screen" && (
            <span
              key={ripple.key}
              style={{ left: `${ripple.x}%`, top: `${ripple.y}%` }}
              className="pointer-events-none absolute h-7 w-7 -translate-x-1/2 -translate-y-1/2 animate-ping rounded-full border border-blue-400/70 bg-blue-400/20"
            />
          )}
        </div>

        {!hasFrame && (
          <div className="text-center">
            <p className="text-sm font-medium text-slate-300">
              {mode === "screen"
                ? "Click 'Start Stream' to mirror your Android screen."
                : "Click 'Start Camera Preview' to stream your Android camera."}
            </p>
            <p className="mt-1 text-xs text-slate-400">
              Closing the Bifrost window to tray automatically stops active streams to save battery.
            </p>
          </div>
        )}
      </div>

      {/* Android Navigation & Text Injection Dock */}
      {mode === "screen" && screenSession && (
        <div className="glass-card flex flex-wrap items-center gap-2 px-3.5 py-2.5">
          {[
            { label: "Back", kind: "nav_back", Icon: ChevronLeft },
            { label: "Home", kind: "nav_home", Icon: Circle },
            { label: "Recents", kind: "nav_recents", Icon: SquareStack },
            { label: "Lock", kind: "nav_lock", Icon: Lock },
          ].map(({ label, kind, Icon }) => (
            <button
              key={kind}
              type="button"
              onClick={() =>
                void onSendInput({
                  targetDeviceId: screenSession.peer_device_id,
                  sessionId: screenSession.session_id,
                  kind,
                })
              }
              className="btn-secondary"
            >
              <Icon className="h-3.5 w-3.5" aria-hidden="true" />
              {label}
            </button>
          ))}

          <form
            className="ml-auto flex flex-1 items-center gap-2 sm:max-w-md"
            onSubmit={(e) => {
              e.preventDefault();
              if (!remoteText.trim()) return;
              const txt = remoteText;
              setRemoteText("");
              void onSendInput({
                targetDeviceId: screenSession.peer_device_id,
                sessionId: screenSession.session_id,
                kind: "text",
                text: txt,
              });
            }}
          >
            <input
              type="text"
              value={remoteText}
              onChange={(e) => setRemoteText(e.target.value)}
              placeholder="Type text to inject on phone..."
              aria-label="Text to send to mirrored device"
              className="input-field flex-1"
            />
            <button type="submit" disabled={!remoteText.trim()} className="btn-primary shrink-0">
              <Send className="h-3.5 w-3.5" aria-hidden="true" />
              Send
            </button>
            <button
              type="button"
              onClick={() =>
                void onSendInput({
                  targetDeviceId: screenSession.peer_device_id,
                  sessionId: screenSession.session_id,
                  kind: "key",
                  keyCode: 66,
                })
              }
              title="Send Android Enter key"
              className="btn-secondary shrink-0"
            >
              <CornerDownLeft className="h-3.5 w-3.5" aria-hidden="true" />
              Enter
            </button>
          </form>
        </div>
      )}
    </div>
  );
}
