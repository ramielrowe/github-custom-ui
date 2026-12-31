const UNITS = [
  ["year", 365 * 24 * 3600],
  ["month", 30 * 24 * 3600],
  ["day", 24 * 3600],
  ["hour", 3600],
  ["minute", 60],
] as const;

const words = new Intl.RelativeTimeFormat("en", { numeric: "auto" });

/** Such as "3 minutes ago". Both times are in milliseconds. */
export function timeAgo(at: number, now: number): string {
  const seconds = (now - at) / 1000;
  const unit = UNITS.find(([, length]) => seconds >= length);
  // The clocks of this computer and GitHub can differ, so the future counts as now.
  return unit ? words.format(-Math.floor(seconds / unit[1]), unit[0]) : "just now";
}

/** Such as "1h 5m" or "12s". Both times are in milliseconds. */
export function duration(from: number, to: number): string {
  const all = Math.max(0, Math.round((to - from) / 1000));
  const [hours, minutes, seconds] = [Math.floor(all / 3600), Math.floor(all / 60) % 60, all % 60];
  if (hours) return `${hours}h ${minutes}m`;
  return minutes ? `${minutes}m ${seconds}s` : `${seconds}s`;
}
