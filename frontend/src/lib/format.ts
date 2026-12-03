/**
 * Display helpers for a listing: how a size, a date and a kind are shown.
 *
 * Pure and Chinese, so the copy is one place and the formatting is testable without a DOM. Nothing
 * here decides *what* to show — only how a value the server already sent reads to a person.
 */

import type { ItemKind } from "../types";

/** The units a byte count is scaled through; 1024-based, as file managers conventionally are. */
const UNITS = ["B", "KB", "MB", "GB", "TB"] as const;

/**
 * A byte count as a short label, or `""` when there is no size to show.
 *
 * A folder reports `null`, and printing `0 B` for one would be a claim the drive never made — so the
 * empty string means "render nothing", which is also what lets the caller skip the element entirely.
 */
export function formatSize(bytes: number | null): string {
  if (bytes === null) {
    return "";
  }
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  // Bytes are whole; a scaled value gets one decimal, and a whole one does not get a `.0`.
  const text = unit === 0 ? String(Math.round(value)) : trimZero(value.toFixed(1));
  return `${text} ${UNITS[unit]}`;
}

/**
 * Whether a saved row (收藏 / 最近访问) came back with its name and path hidden.
 *
 * The server blanks both fields when the row's directory carries a `.password` this browser has not
 * unlocked (spec §10: an ancestor lock intercepts every read endpoint, and these two endpoints serve
 * stored snapshots rather than live listings). An empty name is therefore a fact about the lock, not a
 * missing value — which is why it renders as a row that says so instead of a blank line.
 */
export function isHiddenRow(name: string, path: string): boolean {
  return name === "" && path === "";
}

/** What a hidden row says instead of a name. */
export const HIDDEN_ROW_LABEL = "已加锁目录中的文件";

/** What a hidden row says instead of a path. */
export const HIDDEN_ROW_HINT = "解锁所在目录后即可看到文件名";

/**
 * The site logo as an image URL, or `null` when the value is not one.
 *
 * The setting is documented (README, the wizard and the panel) as accepting 一个 emoji，或图片地址, so the
 * top bar has to cope with both. An address becomes an `<img>`; anything else — an emoji, a word — stays
 * a text node, which is what an emoji needs and is the honest fallback.
 *
 * Two spellings count as an address: an absolute `http(s)` URL, and a root-relative path (`/logo.png`).
 * Neither can be mistaken for the other kind of value, because an emoji or a word never starts with `/`
 * and never carries a scheme. Any other scheme (`javascript:`, `data:`) is refused outright — the value
 * ends up in an `img src`, and only an image protocol belongs there.
 */
export function logoImage(value: string): string | null {
  const trimmed = value.trim();
  if (trimmed.startsWith("/")) {
    // A root-relative path, but not `//host/path`, which is a scheme-relative URL the owner did not mean.
    return trimmed.startsWith("//") ? null : trimmed;
  }
  return /^https?:\/\//i.test(trimmed) ? trimmed : null;
}

/** Drops a trailing `.0` so 2 MB reads as "2 MB", not "2.0 MB". */
function trimZero(text: string): string {
  return text.endsWith(".0") ? text.slice(0, -2) : text;
}

/**
 * An ISO timestamp as `YYYY-MM-DD HH:MM` in the visitor's own zone.
 *
 * Written by hand rather than with `toLocaleString` because the locale of the browser is not the
 * locale of the label: a Chinese UI that suddenly prints "6/1/24, 8:33 PM" is worse than a fixed,
 * sortable shape. An unparseable value yields `""` — the drive passes Graph's strings through, and a
 * listing must not break over one odd item.
 */
export function formatDate(iso: string | null): string {
  if (iso === null) {
    return "";
  }
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) {
    return "";
  }
  const pad = (value: number): string => String(value).padStart(2, "0");
  const day = `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
  return `${day} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/**
 * A media clock as `m:ss`, or `h:mm:ss` past an hour.
 *
 * `""` for nothing to show — an unknown duration (a stream that has not reported one yet, or a NaN from
 * a media element mid-load) must not read as "0:00", which would claim a zero-length file.
 */
export function formatClock(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds) || seconds < 0) {
    return "";
  }
  const total = Math.floor(seconds);
  const pad = (value: number): string => String(value).padStart(2, "0");
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  return hours === 0 ? `${minutes}:${pad(secs)}` : `${hours}:${pad(minutes)}:${pad(secs)}`;
}

/**
 * An epoch-milliseconds timestamp as a Chinese relative label.
 *
 * The state panels (收藏, 最近访问) store `addedAt`/`openedAt` as millisecond numbers, not ISO strings,
 * so `formatDate` cannot read them. Relative is also what these two lists mean: nobody scanning 最近访问
 * wants 2024-06-01 12:33, they want "just now" versus "three days ago".
 *
 * `now` is a parameter rather than `Date.now()` so the boundaries are testable — and so a caller that
 * renders a whole list cannot have each row compute a slightly different "now".
 *
 * Past a week the relative shape stops meaning anything ("80 days ago" is not information), so the
 * label falls back to the date. A future timestamp — a clock skew between this browser and the server,
 * which wrote the number — reads as 刚刚 rather than "-3分钟前".
 */
export function formatAgo(epochMs: number, now: number): string {
  if (!Number.isFinite(epochMs) || !Number.isFinite(now)) {
    return "";
  }
  const seconds = Math.max(0, Math.floor((now - epochMs) / 1000));
  if (seconds < 60) {
    return "刚刚";
  }
  if (seconds < 3600) {
    return `${Math.floor(seconds / 60)} 分钟前`;
  }
  if (seconds < 86_400) {
    return `${Math.floor(seconds / 3600)} 小时前`;
  }
  if (seconds < 604_800) {
    return `${Math.floor(seconds / 86_400)} 天前`;
  }
  return formatDate(new Date(epochMs).toISOString());
}

/** The icon per kind. Emoji, because `lucide-solid` is not installed yet and no dependency is added. */
const ICONS: Record<ItemKind, string> = {
  folder: "📁",
  image: "🖼️",
  video: "🎬",
  audio: "🎵",
  file: "📄",
};

/** The Chinese name per kind, used as the accessible label behind each icon. */
const LABELS: Record<ItemKind, string> = {
  folder: "文件夹",
  image: "图片",
  video: "视频",
  audio: "音频",
  file: "文件",
};

export function kindIcon(kind: ItemKind): string {
  return ICONS[kind];
}

/**
 * The icon for a kind that may not be one of the five the listing uses.
 *
 * `Favorite.kind` and `Recent.kind` are free strings on the wire — the backend stores what it is sent
 * (`ItemBody` in `src/web/api.rs`) — so a row saved by an older build, or by anything that is not this
 * frontend, can name a kind the drive never produces. An unknown kind gets the document icon rather than
 * an empty cell, which is the same shape as the file it probably is.
 */
export function kindIconFor(kind: string): string {
  return ICONS[kind as ItemKind] ?? ICONS.file;
}

export function kindLabel(kind: ItemKind): string {
  return LABELS[kind];
}
