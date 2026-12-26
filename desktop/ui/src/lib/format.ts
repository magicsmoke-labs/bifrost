export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(1)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb.toFixed(2)} MB`;
  return `${(mb / 1024).toFixed(2)} GB`;
}

export function formatSpeed(speedMbps: number): string {
  if (!Number.isFinite(speedMbps) || speedMbps <= 0.001) return "—";
  if (speedMbps < 1) {
    return `${Math.round(speedMbps * 1024)} KB/s`;
  }
  return `${speedMbps.toFixed(speedMbps >= 100 ? 0 : 1)} MB/s`;
}

export function formatEta(
  transferredBytes: number,
  totalBytes: number,
  speedMbps: number
): string | null {
  if (
    !Number.isFinite(speedMbps) ||
    speedMbps <= 0.001 ||
    totalBytes <= 0 ||
    transferredBytes >= totalBytes
  ) {
    return null;
  }
  const remainingBytes = totalBytes - transferredBytes;
  const bytesPerSec = speedMbps * 1024 * 1024;
  const secs = Math.ceil(remainingBytes / bytesPerSec);
  if (secs < 1) return "<1s left";
  if (secs < 60) return `~${secs}s left`;
  const mins = Math.floor(secs / 60);
  const rem = secs % 60;
  return `~${mins}m ${rem}s left`;
}

export function formatRelativeTime(epochMs: number): string {
  if (!epochMs) return "";
  const diffSec = Math.max(0, Math.floor((Date.now() - epochMs) / 1000));
  if (diffSec < 10) return "Just now";
  if (diffSec < 60) return `${diffSec}s ago`;
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin}m ago`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return `${diffHr}h ago`;
  return new Date(epochMs).toLocaleDateString();
}
