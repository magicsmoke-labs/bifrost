import {
  Bell,
  Music,
  Pause,
  PhoneIncoming,
  PhoneOff,
  Play,
  Search,
  Send,
  SkipBack,
  SkipForward,
  Trash2,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { formatRelativeTime } from "../../lib/format";
import type { ActiveCallDto, NotificationDto, RemoteMediaDto } from "../../types";

interface NotificationsMediaViewProps {
  activeCall: ActiveCallDto | null;
  remoteMedia: RemoteMediaDto | null;
  notifications: NotificationDto[];
  onCallAction: (
    targetDeviceId: string,
    callId: string,
    action: string,
    callerName: string,
    callerNumber: string
  ) => Promise<void>;
  onMediaCommand: (
    targetDeviceId: string | null,
    command: string,
    volumePercent: number | null
  ) => Promise<void>;
  onDismissNotification: (notifKey: string) => Promise<void>;
  onClearAllNotifications: () => Promise<void>;
  onReplyNotification: (
    targetDeviceId: string,
    notifKey: string,
    replyText: string
  ) => Promise<void>;
}

export function NotificationsMediaView({
  activeCall,
  remoteMedia,
  notifications,
  onCallAction,
  onMediaCommand,
  onDismissNotification,
  onClearAllNotifications,
  onReplyNotification,
}: NotificationsMediaViewProps) {
  const [query, setQuery] = useState("");
  const [replyDrafts, setReplyDrafts] = useState<Record<string, string>>({});
  const [volume, setVolume] = useState(60);

  useEffect(() => {
    if (remoteMedia?.volume_percent !== null && remoteMedia?.volume_percent !== undefined) {
      setVolume(remoteMedia.volume_percent);
    }
  }, [remoteMedia?.volume_percent]);

  const filteredNotifs = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return notifications;
    return notifications.filter(
      (n) =>
        n.app_name.toLowerCase().includes(q) ||
        n.title.toLowerCase().includes(q) ||
        n.body.toLowerCase().includes(q)
    );
  }, [notifications, query]);

  const mediaSubtitle = remoteMedia
    ? [remoteMedia.artist, remoteMedia.album].filter(Boolean).join(" — ")
    : "";

  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-xl font-bold tracking-tight text-slate-50">
          Notifications, Calls &amp; Media
        </h1>
        <p className="mt-0.5 text-xs text-slate-400">
          Mirrored Android alerts with inline quick-reply, live call actions, and cross-device media.
        </p>
      </div>

      {/* Active / Incoming Call Alert */}
      {activeCall && (
        <div className="rounded-2xl border border-red-500/40 bg-gradient-to-r from-red-950/75 via-rose-950/60 to-obsidian-850 p-4 shadow-lg">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-3">
              <div className="flex h-10 w-10 items-center justify-center rounded-xl bg-red-500/20 text-red-300">
                <PhoneIncoming className="h-5 w-5" aria-hidden="true" />
              </div>
              <div>
                <div className="flex items-center gap-2">
                  <span className="text-sm font-bold text-slate-50">
                    {activeCall.caller_name || "Incoming Call"}
                  </span>
                  <span className="rounded-full border border-red-400/30 bg-red-500/20 px-2 py-0.5 text-[10px] font-semibold uppercase text-red-200">
                    {activeCall.state}
                  </span>
                </div>
                {activeCall.caller_number && (
                  <p className="font-mono text-xs text-slate-300">{activeCall.caller_number}</p>
                )}
              </div>
            </div>

            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() =>
                  void onCallAction(
                    activeCall.from_device_id,
                    activeCall.call_id,
                    "mute_ring",
                    activeCall.caller_name,
                    activeCall.caller_number
                  )
                }
                className="btn-secondary"
              >
                <VolumeX className="h-3.5 w-3.5" aria-hidden="true" />
                Mute Ring
              </button>
              <button
                type="button"
                onClick={() =>
                  void onCallAction(
                    activeCall.from_device_id,
                    activeCall.call_id,
                    "decline",
                    activeCall.caller_name,
                    activeCall.caller_number
                  )
                }
                className="btn-danger"
              >
                <PhoneOff className="h-3.5 w-3.5" aria-hidden="true" />
                Decline
              </button>
              <button
                type="button"
                onClick={() =>
                  void onCallAction(
                    activeCall.from_device_id,
                    activeCall.call_id,
                    "dismiss",
                    activeCall.caller_name,
                    activeCall.caller_number
                  )
                }
                className="btn-secondary"
              >
                Dismiss
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Cross-Device Media Deck */}
      <section className="glass-card p-4">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="flex items-center gap-3 min-w-0">
            <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-blue-400/20 bg-blue-500/15 text-blue-300">
              <Music className="h-5 w-5" aria-hidden="true" />
            </div>
            <div className="min-w-0">
              <div className="truncate text-sm font-semibold text-slate-100">
                {remoteMedia?.title || "No active remote media session"}
              </div>
              {mediaSubtitle ? (
                <div className="truncate text-xs text-slate-400">{mediaSubtitle}</div>
              ) : (
                <div className="text-xs text-slate-400">
                  Play media on a paired device to control playback here.
                </div>
              )}
            </div>
          </div>

          <div className="flex items-center gap-1.5">
            <button
              type="button"
              aria-label="Previous track"
              onClick={() =>
                void onMediaCommand(remoteMedia?.from_device_id ?? null, "previous", null)
              }
              className="btn-secondary px-2.5 py-2"
            >
              <SkipBack className="h-4 w-4" aria-hidden="true" />
            </button>
            <button
              type="button"
              aria-label={remoteMedia?.is_playing ? "Pause media" : "Play media"}
              onClick={() =>
                void onMediaCommand(remoteMedia?.from_device_id ?? null, "play_pause", null)
              }
              className="btn-primary px-3.5 py-2"
            >
              {remoteMedia?.is_playing ? (
                <Pause className="h-4 w-4" aria-hidden="true" />
              ) : (
                <Play className="h-4 w-4" aria-hidden="true" />
              )}
            </button>
            <button
              type="button"
              aria-label="Next track"
              onClick={() =>
                void onMediaCommand(remoteMedia?.from_device_id ?? null, "next", null)
              }
              className="btn-secondary px-2.5 py-2"
            >
              <SkipForward className="h-4 w-4" aria-hidden="true" />
            </button>
          </div>
        </div>

        <div className="mt-3.5 flex items-center gap-3 border-t border-white/[0.07] pt-3">
          <Volume2 className="h-4 w-4 shrink-0 text-slate-400" aria-hidden="true" />
          <input
            type="range"
            min={0}
            max={100}
            value={volume}
            aria-label="Remote media volume"
            onChange={(e) => setVolume(Number(e.target.value))}
            onMouseUp={() =>
              void onMediaCommand(remoteMedia?.from_device_id ?? null, "set_volume", volume)
            }
            onKeyUp={() =>
              void onMediaCommand(remoteMedia?.from_device_id ?? null, "set_volume", volume)
            }
            className="flex-1 accent-blue-500"
          />
          <span className="w-10 text-right font-mono text-xs text-slate-300">{volume}%</span>
        </div>
      </section>

      {/* Mirrored Notifications */}
      <section className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2.5">
          <h2 className="text-xs font-semibold uppercase tracking-wider text-slate-400">
            Mirrored Notifications ({notifications.length})
          </h2>
          <div className="flex items-center gap-2">
            <div className="relative w-52">
              <Search
                className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-slate-400"
                aria-hidden="true"
              />
              <input
                type="search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="Filter alerts..."
                aria-label="Filter notifications"
                className="input-field pl-8"
              />
            </div>
            <button
              type="button"
              disabled={notifications.length === 0}
              onClick={() => void onClearAllNotifications()}
              className="btn-secondary"
            >
              <Trash2 className="h-3.5 w-3.5 text-red-400" aria-hidden="true" />
              Clear All
            </button>
          </div>
        </div>

        {filteredNotifs.length === 0 ? (
          <div className="glass-card flex flex-col items-center justify-center px-6 py-12 text-center">
            <div className="flex h-11 w-11 items-center justify-center rounded-2xl border border-blue-400/25 bg-blue-500/15">
              <Bell className="h-5 w-5 text-blue-400" aria-hidden="true" />
            </div>
            <h3 className="mt-3 text-sm font-semibold text-slate-100">No mirrored notifications</h3>
            <p className="mt-1 text-xs text-slate-400">
              Notifications from your paired Android devices will appear here in real time.
            </p>
          </div>
        ) : (
          <div className="space-y-2.5">
            {filteredNotifs.map((n) => (
              <article key={n.notif_key} className="glass-card-hover p-4">
                <div className="flex items-start justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="rounded-full border border-blue-500/25 bg-blue-500/15 px-2 py-0.5 text-[10.5px] font-semibold text-blue-300">
                      {n.app_name}
                    </span>
                    <h3 className="text-xs font-semibold text-slate-100">{n.title}</h3>
                    {n.received_at_ms > 0 && (
                      <span className="text-[10.5px] text-slate-400">
                        {formatRelativeTime(n.received_at_ms)}
                      </span>
                    )}
                  </div>

                  {n.dismissible && (
                    <button
                      type="button"
                      onClick={() => void onDismissNotification(n.notif_key)}
                      aria-label={`Dismiss notification ${n.title}`}
                      className="btn-secondary px-2 py-1 text-[11px]"
                    >
                      <X className="h-3 w-3" aria-hidden="true" />
                      Dismiss
                    </button>
                  )}
                </div>

                {n.body && <p className="mt-1.5 text-xs leading-relaxed text-slate-300">{n.body}</p>}

                {n.can_reply && (
                  <form
                    className="mt-3 flex items-center gap-2"
                    onSubmit={(e) => {
                      e.preventDefault();
                      const text = (replyDrafts[n.notif_key] ?? "").trim();
                      if (!text) return;
                      setReplyDrafts((prev) => ({ ...prev, [n.notif_key]: "" }));
                      void onReplyNotification(n.from_device_id, n.notif_key, text);
                    }}
                  >
                    <input
                      type="text"
                      value={replyDrafts[n.notif_key] ?? ""}
                      onChange={(e) =>
                        setReplyDrafts((prev) => ({
                          ...prev,
                          [n.notif_key]: e.target.value,
                        }))
                      }
                      placeholder="Quick reply..."
                      aria-label={`Quick reply to ${n.title}`}
                      className="input-field flex-1"
                    />
                    <button
                      type="submit"
                      disabled={!(replyDrafts[n.notif_key] ?? "").trim()}
                      className="btn-primary shrink-0"
                    >
                      <Send className="h-3.5 w-3.5" aria-hidden="true" />
                      Reply
                    </button>
                  </form>
                )}
              </article>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
