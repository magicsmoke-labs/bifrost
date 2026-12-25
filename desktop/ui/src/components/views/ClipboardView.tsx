import {
  Check,
  ClipboardList,
  Code2,
  Copy,
  Image as ImageIcon,
  Pause,
  Play,
  Search,
  Send,
  Trash2,
  X,
} from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { formatBytes, formatRelativeTime } from "../../lib/format";
import { fetchClipboardImage } from "../../lib/tauri";
import type { ClipboardItemDto } from "../../types";

interface ClipboardViewProps {
  history: ClipboardItemDto[];
  syncPaused: boolean;
  onRecopy: (id: number) => Promise<void>;
  onPushText: (text: string) => Promise<void>;
  onClearHistory: () => Promise<void>;
  onTogglePause: () => Promise<void>;
}

function ClipboardThumbnail({
  id,
  onZoom,
}: {
  id: number;
  onZoom: (url: string) => void;
}) {
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let active = true;
    let objectUrl: string | null = null;
    void fetchClipboardImage(id)
      .then((bytes) => {
        if (!active || bytes.byteLength === 0) return;
        const blob = new Blob([bytes.buffer as ArrayBuffer], { type: "image/png" });
        objectUrl = URL.createObjectURL(blob);
        setUrl(objectUrl);
      })
      .catch(() => {
        if (active) setFailed(true);
      });
    return () => {
      active = false;
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [id]);

  if (failed) {
    return <p className="text-xs text-slate-400">(PNG image preview unavailable)</p>;
  }
  if (!url) {
    return <div className="h-24 w-40 animate-pulse rounded-lg bg-white/[0.06]" />;
  }
  return (
    <button
      type="button"
      onClick={() => onZoom(url)}
      className="group relative inline-block cursor-pointer overflow-hidden rounded-xl border border-white/[0.08] bg-obsidian-950 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400"
      aria-label="Preview clipboard image full size"
    >
      <img
        src={url}
        alt="Synced clipboard PNG"
        className="max-h-40 max-w-xs object-contain transition-transform duration-150 group-hover:scale-[1.02]"
      />
    </button>
  );
}

export function ClipboardView({
  history,
  syncPaused,
  onRecopy,
  onPushText,
  onClearHistory,
  onTogglePause,
}: ClipboardViewProps) {
  const [filter, setFilter] = useState<"all" | "text" | "image">("all");
  const [query, setQuery] = useState("");
  const [quickText, setQuickText] = useState("");
  const [copiedId, setCopiedId] = useState<number | null>(null);
  const [monoMode, setMonoMode] = useState(false);
  const [zoomUrl, setZoomUrl] = useState<string | null>(null);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return history.filter((item) => {
      const isImg = item.mime.startsWith("image/");
      if (filter === "text" && isImg) return false;
      if (filter === "image" && !isImg) return false;
      if (!q) return true;
      return (
        (item.text_preview ?? "").toLowerCase().includes(q) ||
        item.from_device.toLowerCase().includes(q)
      );
    });
  }, [history, filter, query]);

  const handleRecopy = async (id: number) => {
    await onRecopy(id);
    setCopiedId(id);
    window.setTimeout(() => {
      setCopiedId((curr) => (curr === id ? null : curr));
    }, 1600);
  };

  const handleBroadcastText = async () => {
    const trimmed = quickText.trim();
    if (!trimmed) return;
    await onPushText(trimmed);
    setQuickText("");
  };

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-bold tracking-tight text-slate-50">Clipboard Hub</h1>
          <p className="mt-0.5 text-xs text-slate-400">
            Live bidirectional UTF-8 text &amp; PNG image history (up to 50 entries).
          </p>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setMonoMode((v) => !v)}
            className="btn-secondary"
            aria-pressed={monoMode}
          >
            <Code2 className="h-3.5 w-3.5" aria-hidden="true" />
            {monoMode ? "Sans View" : "Mono View"}
          </button>
          <button type="button" onClick={() => void onTogglePause()} className="btn-secondary">
            {syncPaused ? (
              <>
                <Play className="h-3.5 w-3.5 text-amber-400" aria-hidden="true" />
                Resume
              </>
            ) : (
              <>
                <Pause className="h-3.5 w-3.5" aria-hidden="true" />
                Pause
              </>
            )}
          </button>
          <button
            type="button"
            onClick={() => void onClearHistory()}
            disabled={history.length === 0}
            className="btn-secondary"
          >
            <Trash2 className="h-3.5 w-3.5 text-red-400" aria-hidden="true" />
            Clear
          </button>
        </div>
      </div>

      {/* Quick broadcast text bar */}
      <form
        className="glass-card flex items-center gap-2 p-3"
        onSubmit={(e) => {
          e.preventDefault();
          void handleBroadcastText();
        }}
      >
        <input
          type="text"
          value={quickText}
          onChange={(e) => setQuickText(e.target.value)}
          placeholder="Type or paste a quick text snippet to broadcast to all connected peers..."
          aria-label="Quick clipboard text to broadcast"
          className="input-field flex-1"
        />
        <button
          type="submit"
          disabled={!quickText.trim()}
          className="btn-primary shrink-0"
        >
          <Send className="h-3.5 w-3.5" aria-hidden="true" />
          Broadcast
        </button>
      </form>

      {/* Filter & search bar */}
      <div className="flex flex-wrap items-center justify-between gap-2.5">
        <div className="inline-flex rounded-xl border border-white/[0.08] bg-obsidian-900 p-1">
          {(
            [
              ["all", "All"],
              ["text", "Text"],
              ["image", "Images"],
            ] as const
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              onClick={() => setFilter(id)}
              className={`cursor-pointer rounded-lg px-3 py-1 text-xs font-medium transition-colors ${
                filter === id
                  ? "bg-blue-500/20 text-blue-300"
                  : "text-slate-400 hover:text-slate-100"
              }`}
            >
              {label}
            </button>
          ))}
        </div>

        <div className="relative w-full sm:w-64">
          <Search
            className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-slate-400"
            aria-hidden="true"
          />
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Filter clipboard history..."
            aria-label="Filter clipboard history"
            className="input-field pl-8"
          />
        </div>
      </div>

      {/* History list */}
      {filtered.length === 0 ? (
        <div className="glass-card flex flex-col items-center justify-center px-6 py-12 text-center">
          <div className="flex h-11 w-11 items-center justify-center rounded-2xl border border-blue-400/25 bg-blue-500/15">
            <ClipboardList className="h-5 w-5 text-blue-400" aria-hidden="true" />
          </div>
          <h2 className="mt-3.5 text-sm font-semibold text-slate-100">
            {history.length === 0 ? "Clipboard history is empty" : "No matching clipboard entries"}
          </h2>
          <p className="mt-1 text-xs text-slate-400">
            {history.length === 0
              ? "Copy text or an image on any connected device to sync it here instantly."
              : "Try clearing your search or switching the MIME filter."}
          </p>
        </div>
      ) : (
        <div className="space-y-2.5">
          {filtered.map((item) => {
            const isImg = item.mime.startsWith("image/");
            const isCopied = copiedId === item.id;
            return (
              <article key={item.id} className="glass-card-hover p-4">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2 text-[11px] text-slate-400">
                    <span
                      className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10px] font-semibold ${
                        isImg
                          ? "border-purple-500/25 bg-purple-500/15 text-purple-300"
                          : "border-blue-500/25 bg-blue-500/15 text-blue-300"
                      }`}
                    >
                      {isImg ? (
                        <ImageIcon className="h-3 w-3" aria-hidden="true" />
                      ) : null}
                      {isImg ? "PNG IMAGE" : "TEXT"}
                    </span>
                    <span className="font-medium text-slate-300">{item.from_device}</span>
                    <span>·</span>
                    <span>{formatBytes(item.byte_len)}</span>
                    {item.captured_at_ms > 0 && (
                      <>
                        <span>·</span>
                        <span>{formatRelativeTime(item.captured_at_ms)}</span>
                      </>
                    )}
                  </div>

                  <button
                    type="button"
                    onClick={() => void handleRecopy(item.id)}
                    className="btn-secondary"
                  >
                    {isCopied ? (
                      <>
                        <Check className="h-3.5 w-3.5 text-emerald-400" aria-hidden="true" />
                        Copied
                      </>
                    ) : (
                      <>
                        <Copy className="h-3.5 w-3.5" aria-hidden="true" />
                        Re-Copy
                      </>
                    )}
                  </button>
                </div>

                <div className="mt-2.5">
                  {isImg ? (
                    <ClipboardThumbnail id={item.id} onZoom={setZoomUrl} />
                  ) : (
                    <p
                      className={`whitespace-pre-wrap break-words text-xs leading-relaxed text-slate-100 ${
                        monoMode ? "font-mono text-[11.5px]" : ""
                      }`}
                    >
                      {(item.text_preview ?? "").slice(0, 600)}
                    </p>
                  )}
                </div>
              </article>
            );
          })}
        </div>
      )}

      {/* Lightbox modal for PNG inspection */}
      {zoomUrl && (
        <div
          role="dialog"
          aria-modal="true"
          aria-label="Clipboard image preview"
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/80 p-6 backdrop-blur-sm"
          onClick={() => setZoomUrl(null)}
        >
          <div
            className="relative max-h-[88vh] max-w-[88vw] rounded-2xl border border-white/15 bg-obsidian-900 p-3 shadow-2xl"
            onClick={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              onClick={() => setZoomUrl(null)}
              aria-label="Close preview"
              className="btn-secondary absolute right-4 top-4"
            >
              <X className="h-4 w-4" aria-hidden="true" />
            </button>
            <img
              src={zoomUrl}
              alt="Full-size clipboard PNG"
              className="max-h-[82vh] max-w-[84vw] rounded-xl object-contain"
            />
          </div>
        </div>
      )}
    </div>
  );
}
