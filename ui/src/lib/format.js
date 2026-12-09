export const STATE_LABEL = {
  running: "运行中",
  starting: "启动中",
  stopping: "停止中",
  crashed: "崩溃",
  idle: "未启动",
};

export function uptime(ms) {
  if (ms == null) return "—";
  const s = Math.floor(ms / 1000);
  if (s < 60) return s + "s";
  if (s < 3600) return Math.floor(s / 60) + "m" + (s % 60) + "s";
  return Math.floor(s / 3600) + "h" + Math.floor((s % 3600) / 60) + "m";
}

export function shortUptime(ms) {
  if (ms == null || ms < 0) return null;
  const s = Math.floor(ms / 1000);
  if (s < 60) return s + "s";
  if (s < 3600) return Math.floor(s / 60) + "m";
  if (s < 86400) return Math.floor(s / 3600) + "h";
  return Math.floor(s / 86400) + "d";
}

export function liveUptimeMs(status, nowMs = Date.now()) {
  if (!status || (status.state !== "running" && status.state !== "starting")) return null;
  if (status.started_at_ms != null) return Math.max(0, nowMs - status.started_at_ms);
  return status.uptime_ms ?? null;
}

export function formatDuration(ms) {
  if (ms == null || Number.isNaN(ms)) return "—";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const s = ms / 1000;
  if (s < 60) return `${s.toFixed(1)}s`;
  const totalSec = Math.floor(s);
  const m = Math.floor(totalSec / 60);
  const rem = totalSec % 60;
  return `${m}m${rem}s`;
}

export function formatElapsed(startedAtMs, nowMs = Date.now()) {
  if (!startedAtMs) return "0s";
  const sec = Math.max(0, Math.floor((nowMs - startedAtMs) / 1000));
  if (sec < 60) return `${sec}s`;
  const m = Math.floor(sec / 60);
  const rem = sec % 60;
  return `${m}m${rem}s`;
}

export function levelOf(text) {
  if (/error|exception|fatal|panic/i.test(text)) return "error";
  if (/warn/i.test(text)) return "warn";
  return "info";
}