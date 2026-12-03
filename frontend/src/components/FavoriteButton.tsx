import { createSignal, type JSX } from "solid-js";

import { heartState, useFavorites } from "../stores/favorites";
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
 *
 * There is one shape, the icon-only square, because that is the only place it is ever rendered (the
 * overlay header and the audio bar). A `icon?: boolean` prop used to select a labelled variant no caller
 * asked for; an unreachable branch is a branch no test can cover.
 *
 * ### The third state: not yet known
 *
 * The store starts empty, and a preview opened on a fresh page load — a bookmarked `?preview=`, a refresh,
 * a new tab — has no favourites list until something fetches it. Rendering ♡ there would assert "not
 * saved" on no evidence, and the first click would re-add a row the server already holds, leaving the
 * visitor unable to unfavourite. So while `loaded` is false the button shows `…`, is disabled, and says
 * 收藏状态读取中; the overlay asks the store to load the list as it opens a file, so the wait is one request.
 */
export function FavoriteButton(props: FavoriteButtonProps): JSX.Element {
  const favorites = useFavorites();
  const [busy, setBusy] = createSignal(false);
  const saved = () => favorites.has(props.snapshot.itemId);
  /** `unknown` until the list has been read, so the glyph never claims a negative it cannot support. */
  const heart = () => heartState(favorites.state.loaded, saved());
  const label = () => {
    if (props.snapshot.itemId === "") {
      return "这个文件还不能收藏";
    }
    const state = heart();
    if (state === "unknown") {
      return "收藏状态读取中";
    }
    return state === "saved" ? "取消收藏" : "收藏";
  };

  async function toggle(): Promise<void> {
    if (busy() || props.snapshot.itemId === "" || heart() === "unknown") {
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
      class={styles.icon}
      // `aria-pressed` rather than a label swap alone: the glyph says the same thing visually, and a
      // screen reader announcing "收藏, 已按下" is clearer than one announcing a word change. While the
      // answer is unknown the attribute is dropped rather than set false — a `false` there would be the
      // same false negative the glyph would be. A file with no id is unknown until the list arrives and
      // unsaved after it, which is honest: the server has no row for something it cannot key.
      aria-pressed={heart() === "unknown" ? undefined : heart() === "saved"}
      title={label()}
      aria-label={label()}
      disabled={props.snapshot.itemId === "" || busy() || heart() === "unknown"}
      onClick={() => void toggle()}
    >
      {/* One glyph, three states: ♥ filled by --danger, ♡ an outline the theme already colours, and `…`
       * while the list is still on its way. A file with no id is not "still loading" — it can never be
       * saved — so it keeps the empty heart and the disabled control rather than a promise of an answer. */}
      <span aria-hidden="true">
        {props.snapshot.itemId === "" ? "♡" : heart() === "saved" ? "♥" : heart() === "unsaved" ? "♡" : "…"}
      </span>
    </button>
  );
}
