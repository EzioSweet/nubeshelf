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

export function kindLabel(kind: ItemKind): string {
  return LABELS[kind];
}
