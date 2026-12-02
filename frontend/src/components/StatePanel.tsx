/**
 * The shared shell for the two navbar panels, 收藏 and 最近访问 (spec §6.8).
 *
 * They are the same thing — a floating list of saved snapshots, each row an icon, a name, a path and a
 * relative date — so they share one component and one stylesheet rather than two files that would drift
 * the first time one of them gains a row. What differs is the data, the empty copy, and the extra control
 * a favourite offers (remove it); all three are props. `FavoritesPanel` and `RecentPanel` are those three
 * differences and nothing else.
 *
 * A panel is an overlay anchored under the navbar, not a modal: it has no dark scrim, and clicking
 * anywhere else closes it. That is the shape the spec asks for (导航栏入口 + 浮层), and it is what lets a
 * visitor keep the listing they are looking at while they decide which saved thing to open.
 */

import { For, Match, onCleanup, Show, Switch, type JSX } from "solid-js";

import { formatAgo, kindIconFor } from "../lib/format";
import { PANEL_LABELS, type PanelKind } from "../stores/panel";
import styles from "./StatePanel.module.scss";

/** One row, in the shape both endpoints already agree on (the backend stores these fields verbatim). */
export interface StateRow {
  itemId: string;
  name: string;
  path: string;
  kind: string;
  /** Epoch milliseconds; `addedAt` for a favourite, `openedAt` for a recent. */
  at: number;
}

export interface StatePanelProps {
  /** Which panel this is; decides the title. */
  kind: PanelKind;
  /** Newest first, exactly as the server sent it. */
  rows: StateRow[];
  loading: boolean;
  /** Whether the list has been fetched at least once, so an empty list is a fact, not a first frame. */
  loaded: boolean;
  /** Why the last load failed, in Chinese; `""` when it did not. */
  error: string;
  /** What to say when the list is genuinely empty. */
  emptyText: string;
  /** Closes the panel. */
  onClose: () => void;
  /** Opens a row's item in the browser. */
  onOpen: (row: StateRow) => void;
  /** Removes a favourite; omitted for 最近访问, which has no per-row action. */
  onRemove?: (row: StateRow) => void;
}

/**
 * Escape closes the panel.
 *
 * Bound on `window` in the **capture** phase, and removed the same way (a listener is keyed by its capture
 * flag), for the reason the preview overlay learned the same lesson: nothing inside a freshly opened panel
 * has focus, so an element-scoped listener would miss the first press and every one after it.
 *
 * The panel is only ever mounted while it is open (both wrappers put it in a `Show`), so there is no "while
 * active" condition to track here — the component's existence is the condition.
 *
 * When a preview is open behind the panel, the overlay's own capture listener on `window` was bound first
 * and runs first; it defers Escape whenever a panel is open, which is what makes one press close the panel
 * and the next close the file. The `stopPropagation` below is the second half of that: it keeps the key from
 * reaching anything inside the panel or the player.
 */
function useEscapeClose(close: () => void): void {
  function onKeyDown(event: KeyboardEvent): void {
    if (event.key === "Escape") {
      event.stopPropagation();
      close();
    }
  }
  window.addEventListener("keydown", onKeyDown, true);
  onCleanup(() => window.removeEventListener("keydown", onKeyDown, true));
}

export function StatePanel(props: StatePanelProps): JSX.Element {
  useEscapeClose(() => props.onClose());

  return (
    <>
      {/*
       * A transparent full-screen layer behind the panel, so a click anywhere else closes it. It carries
       * no background and sits under the panel, which is what makes this a popover rather than a modal:
       * the listing stays visible and readable while the list is open.
       */}
      <div class={styles.backdrop} onClick={() => props.onClose()} aria-hidden="true" />

      <section class={styles.panel} role="dialog" aria-label={PANEL_LABELS[props.kind]}>
        <header class={styles.head}>
          <span class={styles.title}>{PANEL_LABELS[props.kind]}</span>
          <button class={styles.close} type="button" onClick={() => props.onClose()} title="关闭（Esc）">
            关闭
          </button>
        </header>

        {/*
         * A `Switch`, not nested `Show`s with `fallback`s: `fallback` is a *prop*, and Solid evaluates
         * props eagerly, so `<Show fallback={<Rows …/>}>` would build the whole list — every row, every
         * relative date — on a panel that is still loading. A `Match`'s children are a branch, and only
         * the matched one runs. The three states are exclusive, which is what `Switch` is for.
         */}
        <Switch>
          <Match when={props.error !== ""}>
            <p class={styles.error}>{props.error}</p>
          </Match>
          <Match when={props.loading && !props.loaded}>
            <p class={styles.note}>加载中…</p>
          </Match>
          <Match when>
            <Rows {...props} />
          </Match>
        </Switch>
      </section>
    </>
  );
}

/** The list, or the empty state. A refetch while rows are on screen keeps the rows rather than flashing. */
function Rows(props: StatePanelProps): JSX.Element {
  return (
    <Show when={props.rows.length > 0} fallback={<p class={styles.empty}>{props.emptyText}</p>}>
      <ul class={styles.list}>
        <For each={props.rows}>
          {(row) => (
            <li class={styles.row}>
              {/*
               * A button, not a link: opening a row is two actions (navigate, then preview) that one
               * `href` cannot express, and the target may be a stale snapshot whose directory 404s — a
               * link the address bar commits to before the failure is known is worse than a click that
               * stays put.
               */}
              <button class={styles.open} type="button" title={row.path} onClick={() => props.onOpen(row)}>
                <span class={styles.icon} aria-hidden="true">
                  {kindIconFor(row.kind)}
                </span>
                <span class={styles.body}>
                  {/* The snapshot's own name is the truth the row was saved with; the path is the address. */}
                  <span class={styles.name}>{row.name}</span>
                  <span class={styles.path}>{row.path}</span>
                </span>
                <span class={styles.when}>{formatAgo(row.at, Date.now())}</span>
              </button>

              {/* Only 收藏 has a per-row action; 最近访问 is a read-only history the server trims. */}
              <Show when={props.onRemove} keyed>
                {(remove) => (
                  <button
                    class={styles.remove}
                    type="button"
                    title="取消收藏"
                    aria-label={`取消收藏 ${row.name}`}
                    onClick={() => remove(row)}
                  >
                    ♥
                  </button>
                )}
              </Show>
            </li>
          )}
        </For>
      </ul>
    </Show>
  );
}
