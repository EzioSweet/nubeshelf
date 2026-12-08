import { createEffect, Show, type JSX } from "solid-js";

import { StatePanel, type StateRow } from "./StatePanel";
import { useFavorites } from "../stores/favorites";
import type { Favorite } from "../types";

/** The rows the panel draws: a favourite plus the timestamp the list wants to show. */
function toRow(favorite: Favorite): StateRow {
  return {
    itemId: favorite.itemId,
    name: favorite.name,
    path: favorite.path,
    kind: favorite.kind,
    at: favorite.addedAt,
  };
}

export interface FavoritesPanelProps {
  /** Whether this panel is the open one; the list is fetched only while it is. */
  open: boolean;
  onClose: () => void;
  /** Opens a saved item in the browser — the view owns navigation and the preview. */
  onOpen: (row: StateRow) => void;
}

/**
 * 收藏面板 (spec §6.8) — the navbar's 收藏 entry opened as a floating list.
 *
 * Three points of difference over `StatePanel`: which store to read, what to say when nothing is saved,
 * and the per-row remove button. Everything about how it looks and behaves is the shared shell's, and
 * `App.tsx` decides *whether* it is on screen — the panel itself never writes the panel state, so the two
 * panels cannot disagree about who is open.
 *
 * The list is fetched when the panel opens rather than on every page load: 收藏 is a handful of rows nobody
 * reads on the way to a folder, and a request for it on every navigation would be a request almost always
 * thrown away. The one other reader — the heart in a preview — asks through `ensureLoaded`, which fetches
 * at most once and shares a single request with this one, so a preview opened on a fresh page load still
 * knows whether the file is saved. A heart ticked while the panel is open updates it through the store —
 * `toggle` refetches when its write lands — so the two never need to be refreshed in the same order.
 */
export function FavoritesPanel(props: FavoritesPanelProps): JSX.Element {
  const favorites = useFavorites();

  createEffect(() => {
    if (props.open) {
      void favorites.refresh();
    }
  });

  function remove(row: StateRow): void {
    // The snapshot is rebuilt from the row itself, so removing a favourite does not need the file to still
    // exist or the listing to be loaded — the server only ever needs the id.
    void favorites.toggle({ itemId: row.itemId, name: row.name, path: row.path, kind: row.kind });
  }

  return (
    <Show when={props.open}>
      <StatePanel
        kind="favorites"
        rows={favorites.state.items.map(toRow)}
        loading={favorites.state.loading}
        loaded={favorites.state.loaded}
        error={favorites.state.error}
        emptyText="还没有收藏任何文件。打开一个文件，点心形即可收藏。"
        onClose={props.onClose}
        onOpen={props.onOpen}
        onRemove={remove}
      />
    </Show>
  );
}
