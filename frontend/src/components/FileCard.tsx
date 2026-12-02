import { Show, type JSX } from "solid-js";

import { formatDate, formatSize, kindIcon, kindLabel } from "../lib/format";
import type { ViewMode } from "../lib/viewMode";
import type { Item } from "../types";
import styles from "./FileCard.module.scss";

export interface FileCardProps {
  item: Item;
  /** Grid draws a tile, list draws a row. Same data, same click, different shape. */
  mode: ViewMode;
  /**
   * What a click does — a folder navigates, a file opens a preview.
   *
   * The card does not decide which: it knows `kind` only to pick an icon, and the caller (BrowserView)
   * owns navigation. Task 18 replaces the file branch with a preview; nothing here changes.
   */
  onOpen: (item: Item) => void;
}

/**
 * One entry of a directory, as a tile (grid) or a row (list).
 *
 * A button rather than a link: the action is "open this item", which for a file is a preview overlay
 * (Task 18) rather than a URL a drive path could fill. Keyboard access comes free with the element.
 *
 * `item.progress` is deliberately unused here — the "已看 xx%" bar is Task 19's, and drawing a
 * half-populated one now would promise a feature that is not wired.
 */
export function FileCard(props: FileCardProps): JSX.Element {
  const size = () => formatSize(props.item.size);
  const modified = () => formatDate(props.item.modified);
  /** A tile has one quiet line under the name; a row gives each field its own column. */
  const tileMeta = () => [size(), modified()].filter((part) => part !== "").join(" · ");

  function open(): void {
    props.onOpen(props.item);
  }

  return (
    <button
      type="button"
      class={props.mode === "grid" ? styles.tile : styles.row}
      onClick={open}
      title={props.item.name}
    >
      <span class={styles.icon} aria-hidden="true">
        {kindIcon(props.item.kind)}
      </span>

      <Show when={props.mode === "list"} fallback={<span class={styles.tileBody}>{props.item.name}</span>}>
        <span class={styles.rowName}>{props.item.name}</span>
        <span class={styles.rowKind}>{kindLabel(props.item.kind)}</span>
        <span class={styles.rowSize}>{size() || "—"}</span>
        <span class={styles.rowDate}>{modified() || "—"}</span>
      </Show>

      <Show when={props.mode === "grid"}>
        <span class={styles.tileMeta}>{tileMeta() || kindLabel(props.item.kind)}</span>
      </Show>
    </button>
  );
}
