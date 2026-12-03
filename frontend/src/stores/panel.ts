/**
 * Which of the two navbar panels is open, and where a panel click sends the visitor (spec §6.8).
 *
 * One slot for the panels, not two booleans, because 收藏 and 最近访问 are the same shape in the same
 * corner of the screen: opening one while the other is open is a *switch*, never a stack. A
 * `PanelKind | null` makes the impossible state unrepresentable, which is also what makes the navbar
 * buttons behave — each one is a toggle, so clicking 收藏 while 收藏 is open closes it.
 *
 * ### The handoff to the browser
 *
 * A panel row is a promise about two things the panel does not own: which directory to show, and which
 * file to preview in it. Both belong to `BrowserView` — it owns the router, the listing store, and the
 * `?preview=` query. So a click writes a `PanelTarget` into the store, and the view consumes it. That
 * indirection is also what keeps the panels renderable from the app shell (they are in the navbar, above
 * the route) while the navigation itself happens where the router is.
 *
 * The decisions are here rather than in components because they are decisions, and small ones are only
 * worth their own file if they can be tested without a DOM.
 */

import { createContext, useContext } from "solid-js";
import { createStore } from "solid-js/store";

import { parentPath } from "../lib/path";

/** The three panels the navbar offers. */
export type PanelKind = "favorites" | "recent" | "settings";

/**
 * The panels the navbar offers, in the order a reader meets them.
 *
 * Load-bearing, not documentation: `App.tsx` renders the navbar by mapping over this list, so the order
 * here *is* the order on screen and a test can pin the two together. A new panel means a new label in
 * `PANEL_LABELS` and a mount in the shell; the entries and their `aria-expanded` states follow from here.
 */
export const PANELS: readonly PanelKind[] = ["favorites", "recent", "settings"];

/**
 * The Chinese label per panel, so the button and the panel header cannot drift.
 *
 * 设置 is the odd one: the other two name a list of the visitor's own things, while this one names the
 * owner's controls. It sits last for that reason, and the shell renders it as ⚙ rather than as a word —
 * `PANEL_LABELS.settings` is the accessible name and the panel's own header, not the button's glyph.
 */
export const PANEL_LABELS: Record<PanelKind, string> = {
  favorites: "收藏",
  recent: "最近访问",
  settings: "设置",
};

/**
 * The navbar glyph for a panel, for the entries that show an icon rather than a word.
 *
 * Only 设置 does. The two lists are labelled in words because their entries are the visitor's own stuff
 * and "♥ 收藏" reads as one thing; a gear for the settings entry matches the spec's own navbar sketch
 * (♥收藏 ⏱最近 ⚙设置) and keeps the owner's controls visually apart from the visitor's lists.
 */
export const PANEL_GLYPHS: Partial<Record<PanelKind, string>> = {
  settings: "⚙",
};

/**
 * What a panel row asks the browser to do: show `dir`, and preview `preview` inside it.
 *
 * `preview` is `null` for a folder, which is a plain navigation — a folder is not a file to play.
 */
export interface PanelTarget {
  dir: string;
  preview: string | null;
}

/**
 * The panel to show after the visitor asked for `next` while `current` was open.
 *
 * `null` means "nothing open", which is also the answer when the same panel is asked for twice: the
 * navbar entry is a toggle, and a button that only ever opens things is a button the visitor has to
 * hunt for the close of.
 */
export function openPanel(current: PanelKind | null, next: PanelKind | null): PanelKind | null {
  if (next === null) {
    return null;
  }
  return current === next ? null : next;
}

/**
 * Where a click on a saved row takes the visitor.
 *
 * A folder is a directory, so it is opened as one. Anything else is a file inside a directory: the view
 * must land on the *parent* listing and open the preview there, because the preview overlay reads the
 * listing it is sitting on for its caption, its image sequence and its heart state — a preview opened
 * over the wrong directory would show a file with no name, no neighbours and no way to unfavourite it.
 *
 * The path is a snapshot (spec §6.8): the file may have moved or been renamed since it was saved, in
 * which case the directory listing 404s and says so. That is the accepted cost of storing a path rather
 * than re-resolving an id, and the reason the target is derived here rather than cached anywhere.
 */
export function panelTarget(path: string, kind: string): PanelTarget {
  if (path === "") {
    // A row with no path — nothing to navigate to, so stay at the root rather than inventing one.
    return { dir: "/", preview: null };
  }
  if (kind === "folder") {
    return { dir: path, preview: null };
  }
  return { dir: parentPath(path), preview: path };
}

/** What a view may do to the panel state. */
export interface PanelStore {
  /** Which panel is open; `null` for none. */
  isOpen: (kind: PanelKind) => boolean;
  /** The open panel, or `null`. */
  current: () => PanelKind | null;
  /** The navbar click: open `kind`, or close it if it was already the open one. */
  toggle: (kind: PanelKind) => void;
  /** Close whatever is open. */
  close: () => void;
  /** The navigation a panel asked for, not yet picked up by the browser view. */
  pending: () => PanelTarget | null;
  /**
   * Asks the browser to show `target`, and closes the panel.
   *
   * Closing is part of the action, not a courtesy: a panel left open over the file it just opened would
   * cover the thing the click was for.
   */
  request: (target: PanelTarget) => void;
  /** Tells the store the view has taken `pending`, so the same navigation is not applied twice. */
  consume: () => void;
}

/**
 * Creates the panel store: one per app, made in `App.tsx` while a reactive root exists, and shared
 * through `PanelContext` — the navbar and the panels read it, `BrowserView` consumes `pending`.
 */
export function createPanelStore(): PanelStore {
  const [state, setState] = createStore<{ open: PanelKind | null; pending: PanelTarget | null }>({
    open: null,
    pending: null,
  });

  return {
    isOpen: (kind: PanelKind) => state.open === kind,
    current: () => state.open,
    toggle: (kind: PanelKind) => setState({ open: openPanel(state.open, kind) }),
    // "Nothing open" is the whole answer; there is no second state to compute from what was open, so the
    // store writes the constant rather than calling a function that ignored its argument.
    close: () => setState({ open: null }),
    pending: () => state.pending,
    request: (target: PanelTarget) => setState({ open: null, pending: target }),
    consume: () => setState({ pending: null }),
  };
}

/**
 * How a component reaches the store.
 *
 * Undefined rather than a default store: a panel rendered outside `App` is a wiring bug, and
 * `usePanels` says so in one place instead of silently giving every stray component a private, inert one.
 */
export const PanelContext = createContext<PanelStore>();

/** The store, or a thrown error naming the missing provider. */
export function usePanels(): PanelStore {
  const store = useContext(PanelContext);
  if (!store) {
    throw new Error("面板状态未提供：组件必须渲染在 App 的 PanelContext 内。");
  }
  return store;
}
