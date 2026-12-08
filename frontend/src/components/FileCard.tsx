import { createSignal, Show, type JSX } from "solid-js";

import { progressLabel, progressPercent } from "../stores/progress";
import { thumbUrl } from "../api/preview";
import { formatDate, formatSize, kindIcon, kindLabel } from "../lib/format";
import { wantsThumbnail } from "./viewer/preview";
import type { ViewMode } from "../lib/viewMode";
import type { Item } from "../types";
import styles from "./FileCard.module.scss";

export interface FileCardProps {
  item: Item;
  /**
   * The entry's drive path, i.e. the directory it was listed in plus its own name.
   *
   * Needed for one thing: `/api/thumb` is keyed by path, not by id, precisely so the folder-lock check
   * applies to a thumbnail the same way it applies to the file (spec §6.4).
   */
  path: string;
  /** Grid draws a tile, list draws a row. Same data, same click, different shape. */
  mode: ViewMode;
  /**
   * What a click does — a folder navigates, a file opens a preview.
   *
   * The card does not decide which: it knows `kind` only to pick an icon, and the caller (BrowserView)
   * owns navigation.
   */
  onOpen: (item: Item) => void;
}

/**
 * One entry of a directory, as a tile (grid) or a row (list).
 *
 * A button rather than a link: the action is "open this item", which for a file is a preview overlay
 * rather than a URL a drive path could fill. Keyboard access comes free with the element.
 *
 * ### The thumbnail (spec §7.3)
 *
 * An image or video entry gets `<img src="/api/thumb?path=…">` in place of its emoji icon. The endpoint
 * 302s to a presigned thumbnail and 404s when the drive has none, so the image carries an `onerror`
 * handler that falls back to the icon the card would have shown — a drive without thumbnails looks
 * exactly like it did before this existed, which is the only honest degradation. `loading="lazy"` keeps
 * a folder of a thousand pictures from issuing a thousand requests up front.
 *
 * ### The progress line (spec §7.3)
 *
 * A media item whose listing row carries a saved position gets a bar and `已看 xx%`. The data is already
 * on the wire — `GET /api/list` fills `progress` for image/video/audio entries (Task 13) — so this is
 * rendering, not a second request.
 *
 * `progressLabel` returns `""` for anything that has no honest percentage: no saved row, a folder, an
 * ordinary file, or a duration of zero (a live stream, which the backend stores rather than deletes).
 * Both layouts therefore draw the *same* element and skip it on the same condition — a card either has
 * a real bar or has no bar at all, never a 0% one claiming someone started something they did not.
 *
 * In the row layout the bar sits inside the name column rather than as a sixth grid cell: the header in
 * `FileList` labels exactly five columns, and a column nobody labelled would misalign every row against
 * it (both read `$row-columns` from `styles/listing`).
 *
 * The heart toggle and the download link are deliberately **not** here: the card is a `<button>`, and
 * nested interactive content is invalid HTML and unreachable by keyboard. Both live in the preview
 * overlay's header, where the visitor has already confirmed this is the file they mean.
 */
export function FileCard(props: FileCardProps): JSX.Element {
  const size = () => formatSize(props.item.size);
  const modified = () => formatDate(props.item.modified);
  /** A tile has one quiet line under the name; a row gives each field its own column. */
  const tileMeta = () => [size(), modified()].filter((part) => part !== "").join(" · ");
  /** `已看 42%`, or `""` when there is nothing honest to say. */
  const watched = () => progressLabel(props.item.progress);

  /** The thumbnail request, or `null` for a kind the drive has no thumbnails for. */
  const thumb = () => (wantsThumbnail(props.item.kind) ? thumbUrl(props.path) : null);
  /** Set when the request failed — a 404 for "no thumbnail" is normal, so the icon comes back. */
  const [thumbFailed, setThumbFailed] = createSignal(false);
  /** The src to draw, or `null` to draw the emoji icon instead. */
  const thumbSrc = () => (thumbFailed() ? null : thumb());

  /** The bar and its label, as one line. Drawn only when `watched()` has something to say. */
  function progressLine(): JSX.Element {
    return (
      <span class={styles.progress}>
        <span class={styles.track} aria-hidden="true">
          {/* The width is a percentage of the track, from the same clamped number the label rounds. */}
          <span class={styles.fill} style={{ width: `${progressPercent(props.item.progress)}%` }} />
        </span>
        <span class={styles.watched}>{watched()}</span>
      </span>
    );
  }

  /** The icon slot: a thumbnail when there is one, the kind's emoji otherwise. */
  function icon(): JSX.Element {
    return (
      <Show
        when={thumbSrc()}
        fallback={
          <span class={styles.icon} aria-hidden="true">
            {kindIcon(props.item.kind)}
          </span>
        }
      >
        {(src) => (
          <img
            class={styles.thumb}
            src={src()}
            alt=""
            loading="lazy"
            onError={() => setThumbFailed(true)}
          />
        )}
      </Show>
    );
  }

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
      {icon()}

      <Show
        when={props.mode === "list"}
        fallback={
          <>
            <span class={styles.tileBody}>{props.item.name}</span>
            <span class={styles.tileMeta}>{tileMeta() || kindLabel(props.item.kind)}</span>
            <Show when={watched() !== ""}>{progressLine()}</Show>
          </>
        }
      >
        <span class={styles.rowNameCell}>
          <span class={styles.rowName}>{props.item.name}</span>
          <Show when={watched() !== ""}>{progressLine()}</Show>
        </span>
        <span class={styles.rowKind}>{kindLabel(props.item.kind)}</span>
        <span class={styles.rowSize}>{size() || "—"}</span>
        <span class={styles.rowDate}>{modified() || "—"}</span>
      </Show>
    </button>
  );
}
