import { createEffect, Show, type JSX } from "solid-js";

import { StatePanel, type StateRow } from "./StatePanel";
import { createRecentStore } from "../stores/recent";
import type { Recent } from "../types";

/** The rows the panel draws: a recent visit plus the timestamp the list wants to show. */
function toRow(recent: Recent): StateRow {
  return {
    itemId: recent.itemId,
    name: recent.name,
    path: recent.path,
    kind: recent.kind,
    at: recent.openedAt,
  };
}

export interface RecentPanelProps {
  /** Whether this panel is the open one; the list is fetched only while it is. */
  open: boolean;
  onClose: () => void;
  /** Opens a saved item in the browser — the view owns navigation and the preview. */
  onOpen: (row: StateRow) => void;
}

/**
 * 最近访问面板 (spec §6.8) — the navbar's 最近访问 entry opened as a floating list.
 *
 * The same shell as `FavoritesPanel`, with two differences that are not cosmetic: there is no per-row
 * remove (the server trims to the 200 newest and offers no delete — a history you can tick items off is a
 * different feature), and the list is *written* by the preview overlay rather than by this component, so
 * opening a preview is what changes it.
 *
 * `App.tsx` decides whether the panel is on screen; the panel never writes the panel state, so the two
 * panels cannot disagree about who is open.
 *
 * The list is refetched on every open, unlike a cached read: the point of the panel is "what did I just
 * look at", and an answer from five minutes ago is not that question.
 */
export function RecentPanel(props: RecentPanelProps): JSX.Element {
  const store = createRecentStore();

  createEffect(() => {
    if (props.open) {
      void store.refresh();
    }
  });

  return (
    <Show when={props.open}>
      <StatePanel
        kind="recent"
        rows={store.state.items.map(toRow)}
        loading={store.state.loading}
        loaded={store.state.loaded}
        error={store.state.error}
        emptyText="还没有打开过任何文件。"
        onClose={props.onClose}
        onOpen={props.onOpen}
      />
    </Show>
  );
}
