import {
  ArrowLeftRight,
  Bell,
  ClipboardList,
  Laptop,
  Minimize2,
  MonitorSmartphone,
  Network,
  Pause,
  Play,
  Settings,
} from "lucide-react";
import type { ComponentType } from "react";
import type { NavTab } from "../types";

interface SidebarProps {
  activeTab: NavTab;
  onSelectTab: (tab: NavTab) => void;
  appVersion: string;
  peerCount: number;
  activeTransferCount: number;
  notifCount: number;
  syncPaused: boolean;
  listenAddr: string | null;
  onTogglePause: () => void;
  onMinimizeToTray: () => void;
}

const NAV_ITEMS: Array<{
  id: NavTab;
  label: string;
  shortcut: string;
  Icon: ComponentType<{ className?: string }>;
  tint: string;
}> = [
  { id: "mesh", label: "Mesh Hub", shortcut: "1", Icon: Network, tint: "from-[#0A84FF] to-[#0060DF]" },
  { id: "clipboard", label: "Clipboard Hub", shortcut: "2", Icon: ClipboardList, tint: "from-[#40C8E0] to-[#1E9BB5]" },
  { id: "transfers", label: "File Transfer", shortcut: "3", Icon: ArrowLeftRight, tint: "from-[#30D158] to-[#1FA344]" },
  { id: "stream", label: "Screen & Camera", shortcut: "4", Icon: MonitorSmartphone, tint: "from-[#BF5AF2] to-[#8E3BC4]" },
  { id: "notifications", label: "Notifs & Media", shortcut: "5", Icon: Bell, tint: "from-[#FF453A] to-[#D12B22]" },
  { id: "settings", label: "Settings & QR", shortcut: "6", Icon: Settings, tint: "from-[#8E8E93] to-[#5E5E63]" },
];

function BifrostMark() {
  return (
    <svg aria-hidden="true" viewBox="0 0 24 24" className="h-[18px] w-[18px]" fill="none">
      <path
        d="M4 16.5C5.6 10.6 9 7.5 12 7.5C15 7.5 18.4 10.6 20 16.5"
        stroke="url(#bifrostArc)"
        strokeWidth="2.3"
        strokeLinecap="round"
      />
      <path
        d="M7.5 16.5C8.6 12.8 10.3 11 12 11C13.7 11 15.4 12.8 16.5 16.5"
        stroke="#BF5AF2"
        strokeWidth="1.9"
        strokeLinecap="round"
      />
      <circle cx="5.5" cy="16.5" r="1.8" fill="#0A84FF" />
      <circle cx="18.5" cy="16.5" r="1.8" fill="#30D158" />
      <defs>
        <linearGradient id="bifrostArc" x1="4" y1="12" x2="20" y2="12">
          <stop stopColor="#0A84FF" />
          <stop offset="0.5" stopColor="#40C8E0" />
          <stop offset="1" stopColor="#30D158" />
        </linearGradient>
      </defs>
    </svg>
  );
}

export function Sidebar({
  activeTab,
  onSelectTab,
  appVersion,
  peerCount,
  activeTransferCount,
  notifCount,
  syncPaused,
  listenAddr,
  onTogglePause,
  onMinimizeToTray,
}: SidebarProps) {
  const statusText = syncPaused
    ? "Sync Paused"
    : peerCount === 1
      ? "1 device online"
      : `${peerCount} devices online`;

  const online = !syncPaused && peerCount > 0;

  return (
    <aside
      aria-label="Primary navigation"
      className="glass-panel relative z-10 flex h-full w-[248px] shrink-0 flex-col border-r px-3 py-4"
    >
      {/* Brand header */}
      <div className="flex items-center gap-2.5 px-2">
        <div className="icon-tile flex h-8 w-8 items-center justify-center rounded-[10px]">
          <BifrostMark />
        </div>
        <div className="min-w-0">
          <div className="flex items-center gap-1.5">
            <span className="font-display text-[15px] font-semibold tracking-[-0.02em] text-white">
              Bifrost
            </span>
            <span className="rounded-md border border-white/[0.06] bg-white/[0.05] px-1.5 py-px text-[9.5px] font-semibold tracking-wide text-slate-400">
              v{appVersion}
            </span>
          </div>
          <p className="text-[11px] text-slate-500">HyperConnect Mesh</p>
        </div>
      </div>

      {/* "This PC" Continuity device card */}
      <div className="glass-card mt-4 overflow-hidden px-3 py-3">
        <div
          aria-hidden="true"
          className={`pointer-events-none absolute -right-8 -top-10 h-24 w-24 rounded-full blur-2xl transition-colors duration-700 ${
            syncPaused ? "bg-continuity-amber/20" : online ? "bg-continuity-green/20" : "bg-continuity-blue/15"
          }`}
        />
        <div className="relative flex items-center gap-2.5">
          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl border border-white/[0.08] bg-white/[0.06]">
            <Laptop className="h-[18px] w-[18px] text-slate-200" aria-hidden="true" />
          </div>
          <div className="min-w-0 flex-1">
            <div className="text-[12px] font-semibold text-white">This PC</div>
            <div className="mt-0.5 flex items-center gap-1.5">
              <span className="relative flex h-2 w-2 shrink-0">
                {online && (
                  <span className="absolute inline-flex h-full w-full animate-breathe rounded-full bg-continuity-green" />
                )}
                <span
                  className={`status-dot ${
                    syncPaused
                      ? "bg-continuity-amber"
                      : online
                        ? "bg-continuity-green shadow-glow-green"
                        : "bg-slate-500"
                  }`}
                />
              </span>
              <span
                className={`truncate text-[11px] font-medium ${
                  syncPaused ? "text-amber-300" : online ? "text-slate-200" : "text-slate-400"
                }`}
              >
                {statusText}
              </span>
            </div>
          </div>
        </div>
        {listenAddr && (
          <div className="relative mt-2.5 truncate rounded-lg bg-black/20 px-2 py-1 font-mono text-[10px] text-slate-400">
            Hub {listenAddr}
          </div>
        )}
      </div>

      {/* Navigation list */}
      <nav className="mt-4 flex-1 space-y-0.5">
        <div className="section-label px-2.5 pb-1.5">Workspace</div>
        {NAV_ITEMS.map(({ id, label, shortcut, Icon, tint }) => {
          const isActive = activeTab === id;
          const badge =
            id === "mesh"
              ? peerCount
              : id === "transfers"
                ? activeTransferCount
                : id === "notifications"
                  ? notifCount
                  : 0;
          return (
            <button
              key={id}
              type="button"
              onClick={() => onSelectTab(id)}
              aria-current={isActive ? "page" : undefined}
              className={`group relative flex w-full cursor-pointer items-center justify-between rounded-[11px] px-2 py-[7px] text-left text-[12.5px] font-medium transition-[background-color,color] duration-200 ease-apple focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-continuity-blue/70 ${
                isActive
                  ? "bg-white/[0.09] text-white shadow-[inset_0_1px_0_rgba(255,255,255,0.06)]"
                  : "text-slate-300 hover:bg-white/[0.045] hover:text-white"
              }`}
            >
              <span className="flex items-center gap-2.5">
                <span
                  className={`flex h-6 w-6 items-center justify-center rounded-[7px] bg-gradient-to-b shadow-[inset_0_1px_0_rgba(255,255,255,0.25)] transition-transform duration-300 ease-spring group-active:scale-90 ${tint} ${
                    isActive ? "opacity-100" : "opacity-80 group-hover:opacity-100"
                  }`}
                >
                  <Icon className="h-3.5 w-3.5 text-white" />
                </span>
                <span>{label}</span>
              </span>
              <span className="flex items-center gap-1.5">
                {badge > 0 && (
                  <span
                    className={`min-w-[18px] rounded-full px-1.5 py-0.5 text-center text-[10px] font-semibold leading-none tabular-nums ${
                      id === "notifications"
                        ? "bg-continuity-red text-white"
                        : isActive
                          ? "bg-white/20 text-white"
                          : "bg-white/[0.08] text-slate-200"
                    }`}
                  >
                    {badge}
                  </span>
                )}
                <kbd className="hidden rounded-md border border-white/[0.06] bg-white/[0.04] px-1 py-px font-mono text-[9.5px] text-slate-500 group-hover:inline">
                  ^{shortcut}
                </kbd>
              </span>
            </button>
          );
        })}
      </nav>

      {/* Footer actions */}
      <div className="space-y-2 border-t border-white/[0.06] pt-3">
        <button
          type="button"
          onClick={onTogglePause}
          className={`btn-base w-full border py-2 font-semibold ${
            syncPaused
              ? "border-continuity-amber/30 bg-continuity-amber/15 text-amber-200 hover:bg-continuity-amber/25"
              : "border-white/[0.08] bg-white/[0.06] text-slate-100 hover:bg-white/[0.1]"
          }`}
        >
          {syncPaused ? (
            <>
              <Play className="h-3.5 w-3.5" aria-hidden="true" />
              Resume Sync
            </>
          ) : (
            <>
              <Pause className="h-3.5 w-3.5" aria-hidden="true" />
              Pause Sync
            </>
          )}
        </button>

        <button
          type="button"
          onClick={onMinimizeToTray}
          title="Close window and destroy WebView to free RAM while keeping Bifrost active in the system tray"
          className="group flex w-full cursor-pointer items-center justify-between rounded-2xl border border-white/[0.06] bg-white/[0.025] px-3 py-2 text-left transition-[background-color,border-color,transform] duration-200 ease-apple hover:border-white/[0.12] hover:bg-white/[0.05] active:scale-[0.98] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-continuity-blue/70"
        >
          <div>
            <div className="text-[11.5px] font-medium text-slate-200">Minimize to Tray</div>
            <div className="text-[10px] text-slate-500">Kills WebView · 0 MB UI RAM</div>
          </div>
          <Minimize2
            className="h-3.5 w-3.5 shrink-0 text-slate-500 transition-colors group-hover:text-slate-300"
            aria-hidden="true"
          />
        </button>
      </div>
    </aside>
  );
}
