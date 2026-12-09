/**
 * The shared shell for the navbar panels — 收藏 and 最近访问 (spec §6.8).
 *
 * `PanelShell` is the chrome: the click-away layer, the anchored card, the header with its title and close
 * button, and Escape. Everything that hangs off the navbar lives in it, so the app has exactly one panel
 * style and exactly one place where a panel's width, z-index and way out are decided.
 *
 * `StatePanel` is what the two list panels put inside that shell. They are the same thing — a floating list
 * of saved snapshots, each row an icon, a name, a path and a relative date — so they share one component
 * and one stylesheet rather than two files that would drift the first time one of them gains a row. What
 * differs is the data, the empty copy, and the extra control a favourite offers (remove it); all three are
 * props. `FavoritesPanel` and `RecentPanel` are those three differences and nothing else.
 *
 * The 设置 panel used to be a third body here. It is the page at `/admin` now (spec §6.2), and its `wide`
 * prop and `.wide` / `.formBody` rules went with it — a form is not a floating list, and the page owns its
 * own scroll container.
 *
 * A panel is an overlay anchored under the navbar, not a modal: it has no dark scrim, and clicking
 * anywhere else closes it. That is the shape the spec asks for (导航栏入口 + 浮层), and it is what lets a
 * visitor keep the listing they are looking at while they decide which saved thing to open.
 */

import { For, Match, onCleanup, Show, Switch, type JSX } from "solid-js";

import { formatAgo, HIDDEN_ROW_HINT, HIDDEN_ROW_LABEL, isHiddenRow, kindIconFor } from "../lib/format";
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
 * The panel is only ever mounted while it is open (every wrapper puts it in a `Show`), so there is no "while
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

export interface PanelShellProps {
  /** The header text, and the dialog's accessible name. */
  title: string;
  /** Closes the panel; also bound to Escape. */
  onClose: () => void;
  children?: JSX.Element;
}

/**
 * The panel chrome: click-away layer, anchored card, header, Escape.
 *
 * The shell takes no opinion on what goes inside it — every caller puts a list here — which is the whole
 * reason it is a separate export: a second panel style would be a second place to get the z-index wrong.
 * `layers.test.ts` reads the stylesheet this component uses, so every panel inherits the layering it pins.
 *
 * It used to take a `wide` prop for the settings form, which needed two columns of inputs. The settings
 * are a page now (spec §6.2), so the prop, its class expression and the `.wide` / `.formBody` rules that
 * backed it were deleted rather than left behind: a branch no caller can reach is a shape the next panel
 * author would copy.
 */
export function PanelShell(props: PanelShellProps): JSX.Element {
  useEscapeClose(() => props.onClose());

  return (
    <>
      {/*
       * A transparent full-screen layer behind the panel, so a click anywhere else closes it. It carries
       * no background and sits under the panel, which is what makes this a popover rather than a modal: the
       * listing stays visible and readable while the list is open.
       */}
      <div class={styles.backdrop} onClick={() => props.onClose()} aria-hidden="true" />

      <section class={styles.panel} role="dialog" aria-label={props.title}>
        <header class={styles.head}>
          <span class={styles.title}>{props.title}</span>
          <button class={styles.close} type="button" onClick={() => props.onClose()} title="关闭（Esc）">
            关闭
          </button>
        </header>
        {props.children}
      </section>
    </>
  );
}

export function StatePanel(props: StatePanelProps): JSX.Element {
  return (
    <PanelShell title={PANEL_LABELS[props.kind]} onClose={() => props.onClose()}>
      {/*
       * A `Switch`, because the three states are exclusive: a note while loading and a refusal on
       * failure must never both be on screen, and `Match` branches read as one list of conditions
       * rather than as nested `Show`s with `fallback`s.
       *
       * (Not a laziness trick, as an earlier note here claimed: the Solid compiler compiles JSX props to
       * getters, so a `Show`'s `fallback` is already built only when its branch is taken. The shape is
       * the reason, not the performance.)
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
    </PanelShell>
  );
}

/** The list, or the empty state. A refetch while rows are on screen keeps the rows rather than flashing. */
function Rows(props: StatePanelProps): JSX.Element {
  /**
   * One "now" for the whole list, computed once per render of these rows.
   *
   * `formatAgo` takes its clock as a parameter for exactly this reason: a row that called `Date.now()`
   * for itself would give every line a slightly different "just now", and a long list rendered across a
   * minute boundary would disagree with itself about what 刚刚 means.
   */
  const now = Date.now();
  return (
    <Show when={props.rows.length > 0} fallback={<p class={styles.empty}>{props.emptyText}</p>}>
      <ul class={styles.list}>
        <For each={props.rows}>
          {(row) => (
            <li class={styles.row}>
              {/*
               * A row whose directory is locked comes back with no name and no path (the server redacts
               * both — see `locked_row_dirs` in `src/web/api.rs`). There is nothing to open and nothing
               * to navigate to, so it is a line of text rather than a button: a click would have no
               * destination, and a blank row would read as a broken one.
               */}
              <Show
                when={!isHiddenRow(row.name, row.path)}
                fallback={
                  <span class={styles.hidden}>
                    <span class={styles.icon} aria-hidden="true">
                      🔒
                    </span>
                    <span class={styles.body}>
                      <span class={styles.name}>{HIDDEN_ROW_LABEL}</span>
                      <span class={styles.path}>{HIDDEN_ROW_HINT}</span>
                    </span>
                    <span class={styles.when}>{formatAgo(row.at, now)}</span>
                  </span>
                }
              >
                <button class={styles.open} type="button" title={row.path} onClick={() => props.onOpen(row)}>
                  <span class={styles.icon} aria-hidden="true">
                    {kindIconFor(row.kind)}
                  </span>
                  <span class={styles.body}>
                    {/* The snapshot's own name is the truth the row was saved with; the path is the address. */}
                    <span class={styles.name}>{row.name}</span>
                    <span class={styles.path}>{row.path}</span>
                  </span>
                  <span class={styles.when}>{formatAgo(row.at, now)}</span>
                </button>
              </Show>

              {/* Only 收藏 has a per-row action; 最近访问 is a read-only history the server trims. A
                  redacted row can still be unfavourited — the id is known, only the name is not — so the
                  accessible name falls back to the generic label rather than announcing "取消收藏 ". */}
              <Show when={props.onRemove} keyed>
                {(remove) => (
                  <button
                    class={styles.remove}
                    type="button"
                    title="取消收藏"
                    aria-label={
                      row.name === "" ? "取消收藏（文件名已加锁隐藏）" : `取消收藏 ${row.name}`
                    }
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
