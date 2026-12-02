import { createSignal, type JSX } from "solid-js";

import { useFavorites } from "../stores/favorites";
import type { ItemSnapshot } from "../types";
import styles from "./FavoriteButton.module.scss";

export interface FavoriteButtonProps {
  /**
   * The item to toggle: id, name, path and kind — exactly what the endpoint takes.
   *
   * A snapshot rather than an `Item` because the caller may be describing a file the listing cannot name
   * (a deep link), and because the four fields are all this button has ever needed.
   */
  snapshot: ItemSnapshot;
  /** Renders as an icon-only square instead of a labelled button. */
  icon?: boolean;
}

/**
 * 收藏心形按钮 (spec §6.8) — the control that writes 收藏 from inside a preview.
 *
 * It lives in the preview overlay's header rather than on the cards: a card is a `<button>`, and a nested
 * button is invalid HTML and unreachable by keyboard. Inside the overlay the visitor has also confirmed
 * which file they mean, which matters for a write that outlives the visit.
 *
 * The button holds no state of its own beyond a busy flag. Filled or empty is read from the shared
 * favourites store, so the heart and the 收藏 panel are the same fact twice rather than two copies that
 * can disagree — unfavouriting from the panel empties this heart on the same tick.
 *
 * An empty `itemId` disables the button rather than hiding it: the file is real, but it cannot be keyed on
 * the server, and a control that silently refuses is worse than one that visibly cannot be used.
 */
export function FavoriteButton(props: FavoriteButtonProps): JSX.Element {
  const favorites = useFavorites();
  const [busy, setBusy] = createSignal(false);
  const saved = () => favorites.has(props.snapshot.itemId);
  const label = () => (saved() ? "取消收藏" : "收藏");

  async function toggle(): Promise<void> {
    if (busy() || props.snapshot.itemId === "") {
      return;
    }
    setBusy(true);
    try {
      await favorites.toggle(props.snapshot);
    } finally {
      // The store has already rolled the list back on a failure, so the button only becomes clickable
      // again; the reason is the store's `error`, which the panel shows.
      setBusy(false);
    }
  }

  return (
    <button
      type="button"
      class={props.icon === false ? styles.button : styles.icon}
      // `aria-pressed` rather than a label swap alone: the glyph says the same thing visually, and a
      // screen reader announcing "收藏, 已按下" is clearer than one announcing a word change.
      aria-pressed={saved()}
      title={label()}
      aria-label={label()}
      disabled={props.snapshot.itemId === "" || busy()}
      onClick={() => void toggle()}
    >
      {/* One glyph, two states: ♥ filled by --danger, ♡ an outline the theme already colours. */}
      <span aria-hidden="true">{saved() ? "♥" : "♡"}</span>
    </button>
  );
}
