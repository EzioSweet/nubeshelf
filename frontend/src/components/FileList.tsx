import { For, Show, type JSX } from "solid-js";

import { FileCard } from "./FileCard";
import { childPath } from "../lib/path";
import type { ViewMode } from "../lib/viewMode";
import type { Item } from "../types";
import styles from "./FileList.module.scss";

export interface FileListProps {
  /** Already sorted by the store; the list never re-orders on its own. */
  items: Item[];
  /** The directory the items came from — each card's path is this plus the entry's own name. */
  dir: string;
  mode: ViewMode;
  onOpen: (item: Item) => void;
}

/**
 * The list layout's column labels, one per column of `$row-columns` in `styles/listing` — the icon
 * column comes first and has no label. The template itself is shared with `.row`, so the two cannot
 * drift apart and misalign the header against every row.
 */
const HEADINGS: Array<{ label: string; right: boolean }> = [
  { label: "名称", right: false },
  { label: "类型", right: false },
  { label: "大小", right: true },
  { label: "修改时间", right: true },
];

/**
 * The listing itself: a grid of tiles or a table of rows, plus the empty state.
 *
 * The two layouts are one component because the data, the click and the empty message are identical
 * and only the container differs. The list header lives here too, since its columns only mean
 * something next to the rows they label.
 *
 * "Empty" is stated as a fact about *this* directory, never as an error: an empty folder is a normal
 * thing to find. Loading and failure are BrowserView's to render, and neither reaches this component.
 */
export function FileList(props: FileListProps): JSX.Element {
  return (
    <Show when={props.items.length > 0} fallback={<p class={styles.empty}>此目录为空</p>}>
      <div class={props.mode === "grid" ? styles.grid : styles.list}>
        <Show when={props.mode === "list"}>
          <div class={styles.head}>
            {/* The first column is the icon, which has no label. */}
            <span aria-hidden="true" />
            <For each={HEADINGS}>
              {(heading) => <span classList={{ [styles.right]: heading.right }}>{heading.label}</span>}
            </For>
          </div>
        </Show>
        <For each={props.items}>
          {(item) => (
            <FileCard
              item={item}
              path={childPath(props.dir, item.name)}
              mode={props.mode}
              onOpen={props.onOpen}
            />
          )}
        </For>
      </div>
    </Show>
  );
}
