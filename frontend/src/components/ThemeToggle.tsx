import { createSignal, Show, type JSX } from "solid-js";

import { loadTheme, nextTheme, saveTheme, themeAttribute, type Theme } from "../lib/theme";
import styles from "./ThemeToggle.module.scss";

/**
 * The dark/light switch (spec §7.4).
 *
 * The first paint is not this component's job: `frontend/src/index.html` carries a two-line inline
 * script that sets `data-theme` from localStorage before the bundle runs, which is what stops a
 * remembered light theme from flashing dark on every navigation. By the time this renders the
 * attribute is already right — so the signal is seeded from the same storage the script read, and the
 * only time this component writes the attribute is when the visitor clicks.
 *
 * Dark means *no attribute*: the stylesheet's `:root` block is the dark theme (see `themeAttribute`).
 */
export function ThemeToggle(): JSX.Element {
  const [theme, setTheme] = createSignal<Theme>(loadTheme());

  function toggle(): void {
    const next = nextTheme(theme());
    setTheme(next);
    const value = themeAttribute(next);
    if (value === null) {
      delete document.documentElement.dataset.theme;
    } else {
      document.documentElement.dataset.theme = value;
    }
    saveTheme(next);
  }

  const label = () => (theme() === "dark" ? "切换到亮色主题" : "切换到深色主题");

  return (
    <button class={styles.toggle} type="button" onClick={toggle} title={label()} aria-label={label()}>
      {/* Inline SVG: lucide-solid is not installed, and no dependency is added for one glyph. */}
      <Show when={theme() === "dark"} fallback={<Sun />}>
        <Moon />
      </Show>
    </button>
  );
}

function Moon(): JSX.Element {
  return (
    <svg class={styles.icon} viewBox="0 0 24 24" aria-hidden="true">
      <path fill="currentColor" d="M21 12.8A8.5 8.5 0 1 1 11.2 3a6.6 6.6 0 0 0 9.8 9.8Z" />
    </svg>
  );
}

function Sun(): JSX.Element {
  return (
    <svg class={styles.icon} viewBox="0 0 24 24" aria-hidden="true">
      <path
        fill="currentColor"
        d="M12 17a5 5 0 1 1 0-10 5 5 0 0 1 0 10Zm0 4a1 1 0 0 1-1-1v-1.5a1 1 0 1 1 2 0V20a1 1 0 0 1-1 1Zm0-14.5A1 1 0 0 1 11 5.5V4a1 1 0 1 1 2 0v1.5a1 1 0 0 1-1 1ZM4 13a1 1 0 1 1 0-2H2.5a1 1 0 1 0 0 2H4Zm17.5 0a1 1 0 1 0 0-2H20a1 1 0 1 0 0 2h1.5Z"
      />
    </svg>
  );
}
