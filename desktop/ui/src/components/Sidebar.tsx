import {
  ArrowLeftRight,
  Bell,
  ClipboardList,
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
}> = [
  { id: "mesh", label: "Mesh Hub", shortcut: "1", Icon: Network },
  { id: "clipboard", label: "Clipboard Hub", shortcut: "2", Icon: ClipboardList },
  { id: "transfers", label: "File Transfer", shortcut: "3", Icon: ArrowLeftRight },
  { id: "stream", label: "Screen & Camera", shortcut: "4", Icon: MonitorSmartphone },
  { id: "notifications", label: "Notifs & Media", shortcut: "5", Icon: Bell },
  { id: "settings", label: "Settings & QR", shortcut: "6", Icon: Settings },
];

export function Sidebar({
  activeTab,
  onSelectTab,
  appVersion,
  peerCount,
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

  return (
    <aside
      aria-label="Primary navigation"
      className="flex h-full w-60 shrink-0 flex-col border-r border-white/[0.07] bg-obsidian-900/95 px-3.5 py-4"
    >
      {/* Brand header */}
      <div className="flex items-center justify-between px-1.5">
        <div className="flex items-center gap-2.5">
          <div className="flex h-8 w-8 items-center justify-center rounded-xl border border-white/10 bg-gradient-to-br from-blue-500/20 via-cyan-500/15 to-emerald-500/20 shadow-inner">
            <svg
              aria-hidden="true"
              viewBox="0 0 24 24"
              className="h-4.5 w-4.5"
              fill="none"
            >
              <path
                d="M4 16.5C5.6 10.6 9 7.5 12 7.5C15 7.5 18.4 10.6 20 16.5"
                stroke="url(#bifrostArc)"
                strokeWidth="2.3"
                strokeLinecap="round"
              />
              <path
                d="M7.5 16.5C8.6 12.8 10.3 11 12 11C13.7 11 15.4 12.8 16.5 16.5"
                stroke="#A855F7"
                strokeWidth="1.9"
                strokeLinecap="round"
              />
              <circle cx="5.5" cy="16.5" r="1.8" fill="#60A5FA" />
              <circle cx="18.5" cy="16.5" r="1.8" fill="#22C55E" />
              <defs>
                <linearGradient id="bifrostArc" x1="4" y1="12" x2="20" y2="12">
                  <stop stopColor="#3B82F6" />
                  <stop offset="0.5" stopColor="#38BDF8" />
                  <stop offset="1" stopColor="#22C55E" />
                </linearGradient>
              </defs>
            </svg>
          </div>
          <div>
            <div className="flex items-center gap-1.5">
              <span className="text-sm font-bold tracking-tight text-slate-50">Bifrost</span>
              <span className="rounded-md bg-white/[0.06] px-1.5 py-0.5 text-[10px] font-semibold text-slate-300">
                v{appVersion}
              </span>
            </div>
            <p className="text-[11px] text-slate-400">HyperConnect Mesh</p>
          </div>
        </div>
      </div>

      {/* Live status pill */}
      <div className="mt-4 rounded-xl border border-white/[0.07] bg-obsidian-850/90 px-3 py-2.5">
        <div className="flex items-center gap-2">
          <span className="relative flex h-2.5 w-2.5 shrink-0">
            {!syncPaused && peerCount > 0 && (
              <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-emerald-400 opacity-45" />
            )}
            <span
              className={`relative inline-flex h-2.5 w-2.5 rounded-full ${
                syncPaused
                  ? "bg-amber-400"
                  : peerCount > 0
                    ? "bg-emerald-400"
                    : "bg-slate-500"
              }`}
            />
          </span>
          <span
            className={`text-xs font-medium ${
              syncPaused
                ? "text-amber-300"
                : peerCount > 0
                  ? "text-slate-100"
                  : "text-slate-300"
            }`}
          >
            {statusText}
          </span>
        </div>
        {listenAddr && (
          <div className="mt-1 truncate font-mono text-[10.5px] text-slate-400">
            Hub {listenAddr}
          </div>
        )}
      </div>

      {/* Navigation list */}
      <nav className="mt-4 flex-1 space-y-1">
        {NAV_ITEMS.map(({ id, label, shortcut, Icon }) => {
          const isActive = activeTab === id;
          const badge =
            id === "mesh" ? peerCount : id === "notifications" ? notifCount : 0;
          return (
            <button
              key={id}
              type="button"
              onClick={() => onSelectTab(id)}
              aria-current={isActive ? "page" : undefined}
              className={`group flex w-full cursor-pointer items-center justify-between rounded-xl px-3 py-2.5 text-left text-xs font-medium transition-colors duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400 ${
                isActive
                  ? "border border-blue-400/25 bg-blue-500/15 text-blue-300"
                  : "border border-transparent text-slate-300 hover:bg-white/[0.05] hover:text-slate-50"
              }`}
            >
              <span className="flex items-center gap-2.5">
                <Icon
                  className={`h-4 w-4 shrink-0 ${
                    isActive
                      ? "text-blue-400"
                      : "text-slate-400 group-hover:text-slate-200"
                  }`}
                />
                <span>{label}</span>
              </span>
              <span className="flex items-center gap-1.5">
                {badge > 0 && (
                  <span
                    className={`rounded-full px-1.5 py-0.5 text-[10px] font-semibold leading-none ${
                      isActive
                        ? "bg-blue-400/25 text-blue-200"
                        : "bg-white/[0.08] text-slate-200"
                    }`}
                  >
                    {badge}
                  </span>
                )}
                <kbd className="hidden rounded bg-white/[0.05] px-1 py-0.5 font-mono text-[9.5px] text-slate-400 group-hover:inline">
                  ^{shortcut}
                </kbd>
              </span>
            </button>
          );
        })}
      </nav>

      {/* Footer actions */}
      <div className="space-y-2 border-t border-white/[0.07] pt-3">
        <button
          type="button"
          onClick={onTogglePause}
          className={`flex w-full cursor-pointer items-center justify-center gap-2 rounded-xl border px-3 py-2 text-xs font-semibold transition-colors duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400 ${
            syncPaused
              ? "border-amber-500/30 bg-amber-500/15 text-amber-200 hover:bg-amber-500/25"
              : "border-white/[0.1] bg-obsidian-800 text-slate-100 hover:bg-obsidian-750"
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
          className="flex w-full cursor-pointer items-center justify-between rounded-xl border border-white/[0.07] bg-obsidian-850/90 px-3 py-2 text-left transition-colors duration-150 hover:border-white/[0.15] hover:bg-obsidian-800 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400"
        >
          <div>
            <div className="text-[11.5px] font-medium text-slate-200">Minimize to Tray</div>
            <div className="text-[10px] text-slate-400">Kills WebView · 0 MB UI RAM</div>
          </div>
          <Minimize2 className="h-3.5 w-3.5 shrink-0 text-slate-400" aria-hidden="true" />
        </button>
      </div>
    </aside>
  );
}
