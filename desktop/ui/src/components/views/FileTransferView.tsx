import {
  ArrowDownLeft,
  ArrowUpRight,
  FolderOpen,
  UploadCloud,
  XCircle,
} from "lucide-react";
import { formatBytes, formatEta, formatSpeed } from "../../lib/format";
import type { PeerDto, TransferDto } from "../../types";

interface FileTransferViewProps {
  peers: PeerDto[];
  selectedTarget: string | null;
  onSelectTarget: (targetId: string | null) => void;
  activeTransfers: TransferDto[];
  history: TransferDto[];
  onPickAndSend: () => Promise<void>;
  onCancelTransfer: (transferId: string) => Promise<void>;
  onOpenDownloads: () => Promise<void>;
}

function statusPillClasses(state: TransferDto["state"]): string {
  switch (state) {
    case "completed":
      return "border-emerald-500/25 bg-emerald-500/15 text-emerald-300";
    case "cancelled":
      return "border-amber-500/25 bg-amber-500/15 text-amber-300";
    case "failed":
      return "border-red-500/25 bg-red-500/15 text-red-300";
    default:
      return "border-blue-500/25 bg-blue-500/15 text-blue-300";
  }
}

export function FileTransferView({
  peers,
  selectedTarget,
  onSelectTarget,
  activeTransfers,
  history,
  onPickAndSend,
  onCancelTransfer,
  onOpenDownloads,
}: FileTransferViewProps) {
  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="view-title">File Transfer</h1>
          <p className="view-subtitle">
            Streamed 256 KiB chunked file drops with end-to-end AES-256-GCM &amp; SHA-256 verification.
          </p>
        </div>
        <button type="button" onClick={() => void onOpenDownloads()} className="btn-secondary">
          <FolderOpen className="h-3.5 w-3.5 text-amber-400" aria-hidden="true" />
          Open Downloads Folder
        </button>
      </div>

      {/* Drop Zone & Target Selector */}
      <div className="glass-card border-dashed border-blue-400/30 p-5">
        <div className="flex flex-col items-center justify-between gap-4 sm:flex-row">
          <div className="flex items-center gap-3.5">
            <div className="flex h-11 w-11 shrink-0 items-center justify-center icon-tile">
              <UploadCloud className="h-5 w-5 text-continuity-blue" aria-hidden="true" />
            </div>
            <div>
              <h2 className="text-sm font-semibold text-slate-100">
                Drag &amp; drop files anywhere in this window
              </h2>
              <p className="view-subtitle">
                Or choose a target peer and select files from disk.
              </p>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor="transfer-target" className="sr-only">
              Target Device
            </label>
            <select
              id="transfer-target"
              value={selectedTarget ?? ""}
              onChange={(e) => onSelectTarget(e.target.value || null)}
              className="input-field w-48 cursor-pointer"
            >
              <option value="">All Connected Devices</option>
              {peers.map((p) => (
                <option key={p.device_id} value={p.device_id}>
                  {p.device_name}
                </option>
              ))}
            </select>

            <button
              type="button"
              onClick={() => void onPickAndSend()}
              className="btn-primary shrink-0"
            >
              Choose File...
            </button>
          </div>
        </div>
      </div>

      {/* Active Transfers */}
      <section className="space-y-2.5">
        <h2 className="section-label">
          Active Transfers ({activeTransfers.length})
        </h2>
        {activeTransfers.length === 0 ? (
          <p className="text-xs text-slate-400">No active file transfers.</p>
        ) : (
          activeTransfers.map((tr) => {
            const pct =
              tr.total_bytes > 0
                ? Math.min(100, Math.round((tr.transferred_bytes / tr.total_bytes) * 100))
                : 0;
            const eta = formatEta(tr.transferred_bytes, tr.total_bytes, tr.speed_mbps);
            const isVerifying = tr.direction === "outgoing" && tr.total_bytes > 0 && pct >= 100;
            return (
              <div key={tr.transfer_id} className="glass-card p-4">
                <div className="flex items-center justify-between gap-3">
                  <div className="flex items-center gap-2 min-w-0">
                    {tr.direction === "outgoing" ? (
                      <ArrowUpRight className="h-4 w-4 shrink-0 text-continuity-blue" aria-hidden="true" />
                    ) : (
                      <ArrowDownLeft
                        className="h-4 w-4 shrink-0 text-emerald-400"
                        aria-hidden="true"
                      />
                    )}
                    <span className="truncate text-xs font-semibold text-slate-100">
                      {tr.file_name}
                    </span>
                    <span className="shrink-0 text-[11px] text-slate-400">
                      {tr.direction === "outgoing" ? "→" : "←"} {tr.peer_name}
                    </span>
                  </div>
                  <div className="flex shrink-0 items-center gap-3">
                    <span className="rounded-full border border-blue-400/20 bg-blue-500/10 px-2.5 py-0.5 font-mono text-xs font-semibold tabular-nums text-blue-200">
                      {formatSpeed(tr.speed_mbps)}
                    </span>
                    <button
                      type="button"
                      onClick={() => void onCancelTransfer(tr.transfer_id)}
                      className="btn-danger px-2.5 py-1 text-[11px]"
                    >
                      <XCircle className="h-3.5 w-3.5" aria-hidden="true" />
                      Cancel
                    </button>
                  </div>
                </div>

                <div className="mt-3 h-2.5 w-full overflow-hidden rounded-full bg-black/35 shadow-[inset_0_1px_2px_rgba(0,0,0,0.45)]">
                  <div
                    className={`h-full rounded-full transition-[width] duration-150 ease-apple ${
                      tr.direction === "outgoing"
                        ? "bg-gradient-to-r from-continuity-blue to-continuity-teal shadow-[0_0_12px_rgba(10,132,255,0.5)]"
                        : "bg-gradient-to-r from-emerald-500 to-continuity-teal shadow-[0_0_12px_rgba(48,209,88,0.45)]"
                    }`}
                    style={{ width: `${pct}%` }}
                  />
                </div>
                <div className="mt-1.5 flex items-center justify-between font-mono text-[10.5px] tabular-nums text-slate-400">
                  <span>
                    {formatBytes(tr.transferred_bytes)} / {formatBytes(tr.total_bytes)}
                    {isVerifying ? " · Verifying checksum…" : eta ? ` · ${eta}` : ""}
                  </span>
                  <span className="font-semibold text-slate-200">{pct}%</span>
                </div>
              </div>
            );
          })
        )}
      </section>

      {/* Transfer History */}
      <section className="space-y-2.5">
        <h2 className="section-label">
          Transfer History ({history.length})
        </h2>
        {history.length === 0 ? (
          <div className="glass-card flex flex-col items-center justify-center px-6 py-10 text-center">
            <p className="text-sm font-semibold text-slate-200">No completed transfers yet</p>
            <p className="mt-1 text-xs text-slate-400">
              Completed incoming and outgoing file drops will be logged here.
            </p>
          </div>
        ) : (
          <div className="space-y-2">
            {history.map((tr) => (
              <div
                key={`${tr.transfer_id}-${tr.state}`}
                className="glass-card flex flex-wrap items-center justify-between gap-3 px-4 py-3"
              >
                <div className="flex items-center gap-2.5 min-w-0">
                  {tr.direction === "outgoing" ? (
                    <ArrowUpRight className="h-4 w-4 shrink-0 text-continuity-blue" aria-hidden="true" />
                  ) : (
                    <ArrowDownLeft
                      className="h-4 w-4 shrink-0 text-emerald-400"
                      aria-hidden="true"
                    />
                  )}
                  <div className="min-w-0">
                    <div className="truncate text-xs font-semibold text-slate-100">
                      {tr.file_name}
                    </div>
                    <div className="truncate text-[11px] text-slate-400">
                      {tr.peer_name} · {formatBytes(tr.total_bytes)}
                      {tr.state === "completed" && tr.speed_mbps > 0.01
                        ? ` · ${formatSpeed(tr.speed_mbps)}`
                        : ""}
                      {tr.final_path ? ` · ${tr.final_path}` : ""}
                    </div>
                  </div>
                </div>

                <span
                  title={tr.error ?? undefined}
                  className={`rounded-full border px-2.5 py-0.5 text-[10.5px] font-semibold capitalize ${statusPillClasses(
                    tr.state
                  )}`}
                >
                  {tr.state.replace("_", " ")}
                </span>
              </div>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
