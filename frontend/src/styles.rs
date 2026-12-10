//! The global theme: design tokens, base rules, and the shell's own classes.
//!
//! A `stylist::global_style!` port of the old `frontend/src/styles/theme.scss`
//! (the single theme entry point, spec §7.4) plus the shared listing geometry
//! from `styles/_listing.scss`, turned into CSS custom properties
//! (`--listing-row-*`) because there is no Sass `@use` left to share them: the
//! list header (Task 5+) and the rows read the same variables instead of two
//! copies of one shape drifting apart.
//!
//! Both token blocks define the identical set — the dark `:root` default and
//! the `[data-theme="light"]` override — so switching themes never leaves a
//! dark value behind. The inline script in `index.html` applies a remembered
//! light theme before this stylesheet exists, which is what stops the flash.
//!
//! The shell classes (`.shell`, `.topbar`, …) are ported from the old
//! `App.module.scss` as plain global classes for now; component-scoped
//! `stylist::css!` classes will take over as each view lands.

use stylist::GlobalStyle;
use stylist::global_style;
use yew::prelude::*;

/// The whole global stylesheet: both token sets, the listing geometry, the
/// `body` base rule, and the shell layout classes.
///
/// Creating the returned [`GlobalStyle`] registers it with stylist's manager,
/// which injects one `<style>` element into `<head>`; it stays there as long
/// as the value lives.
pub fn global_stylesheet() -> GlobalStyle {
    global_style! { r##"
        :root {
            color-scheme: dark;

            --bg: #2b2e35;
            --surface: #2b2e35;
            --surface-raised: #2b2e35;
            --surface-hover: #2b2e35;
            --overlay: rgba(10, 11, 14, 0.72);

            --text: #eceef1;
            --muted: #aab1ba;
            --text-faint: #8f97a1;

            --accent: #e8a33d;
            --accent-hover: #f2bc63;
            --accent-soft: rgba(232, 163, 61, 0.16);
            --accent-contrast: #2b2e35;

            --danger: #ff8a75;
            --danger-soft: rgba(255, 138, 117, 0.14);
            --success: #63c78a;
            --warning: #e5b83c;

            /* No borders in the neumorphic system: kept transparent so any
               not-yet-migrated `1px solid var(--border)` paints nothing. */
            --border: transparent;
            --hairline: transparent;

            --track: #2b2e35;

            /* One top-left light source: highlight up-left, shadow down-right. */
            --neu-shadow: #1b1d22;
            --neu-highlight: #3c414b;
            --neu-raised: 8px 8px 16px #1b1d22, -8px -8px 16px #3c414b;
            --neu-raised-sm: 4px 4px 8px #1b1d22, -4px -4px 8px #3c414b;
            --neu-raised-xs: 2px 2px 5px #1b1d22, -2px -2px 5px #3c414b;
            --neu-recessed: inset 8px 8px 16px #1b1d22, inset -8px -8px 16px #3c414b;
            --neu-recessed-sm: inset 4px 4px 8px #1b1d22, inset -4px -4px 8px #3c414b;
            --neu-recessed-focus: inset 8px 8px 16px rgba(232, 163, 61, 0.35), inset -8px -8px 16px #3c414b;

            --radius: 16px;
            --radius-sm: 12px;
            --radius-lg: 24px;
            --radius-pill: 999px;

            --topbar-h: 3.5rem;

            --shadow: 8px 8px 16px #1b1d22, -8px -8px 16px #3c414b;
            --shadow-lg: 12px 12px 32px #1b1d22, -12px -12px 32px #3c414b;

            --space-1: 4px;
            --space-2: 8px;
            --space-3: 12px;
            --space-4: 16px;
            --space-5: 24px;
            --space-6: 32px;

            --font-sans: Inter, system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
            --font-mono: ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace;

            --listing-row-columns: 1.5rem minmax(0, 1fr) 4rem 6rem 10rem 2.5rem;
            --listing-row-gap: var(--space-3);
            --listing-row-padding: var(--space-2) var(--space-3);
        }

        [data-theme="light"] {
            color-scheme: light;

            --bg: #ededed;
            --surface: #ededed;
            --surface-raised: #ededed;
            --surface-hover: #ededed;
            --overlay: rgba(31, 41, 55, 0.45);

            --text: #1f2937;
            --muted: #525866;
            --text-faint: #5d6672;

            --accent: #9a4a08;
            --accent-hover: #92400e;
            --accent-soft: rgba(154, 74, 8, 0.12);
            --accent-contrast: #ffffff;

            --danger: #b91c1c;
            --danger-soft: rgba(185, 28, 28, 0.1);
            --success: #146c34;
            --warning: #8a5a07;

            --border: transparent;
            --hairline: transparent;

            --track: #ededed;

            --neu-shadow: #c4c4c4;
            --neu-highlight: #ffffff;
            --neu-raised: 8px 8px 16px #c4c4c4, -8px -8px 16px #ffffff;
            --neu-raised-sm: 4px 4px 8px #c4c4c4, -4px -4px 8px #ffffff;
            --neu-raised-xs: 2px 2px 5px #c4c4c4, -2px -2px 5px #ffffff;
            --neu-recessed: inset 8px 8px 16px #c4c4c4, inset -8px -8px 16px #ffffff;
            --neu-recessed-sm: inset 4px 4px 8px #c4c4c4, inset -4px -4px 8px #ffffff;
            --neu-recessed-focus: inset 8px 8px 16px rgba(154, 74, 8, 0.28), inset -8px -8px 16px #ffffff;

            --radius: 16px;
            --radius-sm: 12px;
            --radius-lg: 24px;
            --radius-pill: 999px;

            --topbar-h: 3.5rem;

            --shadow: 8px 8px 16px #c4c4c4, -8px -8px 16px #ffffff;
            --shadow-lg: 12px 12px 32px #c4c4c4, -12px -12px 32px #ffffff;

            --space-1: 4px;
            --space-2: 8px;
            --space-3: 12px;
            --space-4: 16px;
            --space-5: 24px;
            --space-6: 32px;

            --font-sans: Inter, system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
            --font-mono: ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace;

            --listing-row-columns: 1.5rem minmax(0, 1fr) 4rem 6rem 10rem 2.5rem;
            --listing-row-gap: var(--space-3);
            --listing-row-padding: var(--space-2) var(--space-3);
        }

        html {
            -webkit-tap-highlight-color: transparent;
        }

        @media (pointer: fine) {
            html {
                overscroll-behavior: none;
            }
        }

        body {
            margin: 0;
            background: var(--bg);
            color: var(--text);
            font-family: var(--font-sans);
        }

        button, a, input, select, textarea, label {
            touch-action: manipulation;
        }

        @media (prefers-reduced-motion: reduce) {
            *, *::before, *::after {
                transition: none !important;
                animation: none !important;
                scroll-behavior: auto !important;
            }
        }

        .shell {
            display: flex;
            min-height: 100vh;
            flex-direction: column;
            background: var(--bg);
            color: var(--text);
            font-family: var(--font-sans);
        }

        .topbar {
            /* Named query container for the bar's own children: the search
               pill's reflow below is a function of the bar's width, not the
               viewport's, so the same bar keeps working in a narrow pane,
               a split screen, or at 200% zoom. Descendant rules query it by
               name (`@container topbar …`); a container never styles itself. */
            container-type: inline-size;
            container-name: topbar;
            display: flex;
            flex-wrap: wrap;
            align-items: center;
            justify-content: space-between;
            box-sizing: border-box;
            min-height: var(--topbar-h);
            gap: var(--space-3);
            padding: var(--space-3) var(--space-4);
            padding-left: max(var(--space-4), env(safe-area-inset-left));
            padding-right: max(var(--space-4), env(safe-area-inset-right));
            background: var(--bg);
            position: sticky;
            top: 0;
            z-index: 16;
        }

        .brand {
            display: inline-flex;
            flex: none;
            align-items: center;
            gap: var(--space-2);
            min-width: 0;
            overflow: hidden;
            white-space: nowrap;
            text-overflow: ellipsis;
            font-weight: 500;
        }

        /* The logo is free text from settings — an emoji or a word nobody should see spelled out in full. */
        .logo {
            max-width: 8rem;
            overflow: hidden;
            text-overflow: ellipsis;
            padding: var(--space-1);
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
        }

        /*
         * The same setting when it holds an image address instead of an emoji: a small square, capped so a
         * 4000×4000 upload cannot stretch the bar. `flex: none` keeps it from being squeezed by a long title.
         */
        .logoImg {
            display: block;
            width: 1.5rem;
            height: 1.5rem;
            flex: none;
            object-fit: contain;
            padding: var(--space-1);
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            box-sizing: content-box;
        }

        .brandTitle {
            /* The site title is the document's one `<h1>` (the shell's
               brand); reset the heading defaults the UA sheet would add. */
            margin: 0;
            font-size: inherit;
            font-weight: inherit;
            line-height: inherit;
            min-width: 0;
            overflow: hidden;
            text-overflow: ellipsis;
        }

        /* Anchor exits (the skip link's `#main-content`) must land below
           the sticky top bar, not under it. `scroll-margin-top` on the
           landmark is what keeps the focused content visible. */
        main {
            scroll-margin-top: calc(var(--topbar-h) + var(--space-3));
        }

        /* Skip link: off-screen until keyboard focus, then pinned above
           the top bar (z-index over its 16). No transition — reduced-motion
           visitors get the jump, and a focus reveal must never lag. */
        .skipLink {
            position: fixed;
            left: var(--space-3);
            top: var(--space-2);
            z-index: 30;
            padding: var(--space-2) var(--space-3);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--neu-raised);
            color: var(--text);
            font-family: var(--font-sans);
            font-size: 0.9rem;
            font-weight: 500;
            text-decoration: none;
            transform: translateY(calc(-100% - var(--space-4)));
        }

        .skipLink:focus-visible {
            transform: none;
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        /* Visually hidden but present for assistive tech (the search
           label and its implicit-submit button). */
        .srOnly {
            position: absolute;
            width: 1px;
            height: 1px;
            overflow: hidden;
            clip: rect(0, 0, 0, 0);
            white-space: nowrap;
        }

        /* The whole-drive search pill in the top bar (all pages): pressed
           into the bar, the container's :focus-within shadow is the
           focus indicator for the borderless input inside it. */
        .topSearch {
            display: inline-flex;
            flex: 1 1 auto;
            align-items: center;
            gap: var(--space-2);
            min-width: 10rem;
            max-width: 26rem;
            margin: 0 auto;
            padding: var(--space-2) var(--space-3);
            border-radius: var(--radius-pill);
            background: var(--bg);
            box-shadow: var(--neu-recessed);
            transition: box-shadow 200ms ease-out;
        }

        .topSearch:focus-within {
            box-shadow: var(--neu-recessed-focus);
        }

        .topSearchIcon {
            flex: none;
            color: var(--muted);
            font-size: 1rem;
            line-height: 1;
        }

        .topSearchInput {
            flex: 1;
            min-width: 0;
            padding: 0;
            border: 0;
            background: transparent;
            color: var(--text);
            font-family: inherit;
            font-size: 0.9rem;
        }

        .topSearchInput:focus {
            outline: none;
        }

        .topSearchInput::placeholder {
            color: var(--text-faint);
        }

        .topSearchKbd {
            flex: none;
            padding: 2px var(--space-2);
            border-radius: var(--radius-sm);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--muted);
            font-family: inherit;
            font-size: 0.7rem;
            line-height: 1;
        }

        @container topbar (max-width: 767px) {
            .topSearch {
                order: 5;
                flex-basis: 100%;
                max-width: none;
                margin: 0;
            }

            .topSearchKbd {
                display: none;
            }
        }

        .nav {
            flex: none;
            padding: var(--space-1) var(--space-3);
            border: 0;
            border-radius: var(--radius-pill);
            background: var(--bg);
            box-shadow: var(--neu-raised-sm);
            color: var(--muted);
            font-family: inherit;
            font-size: 0.85rem;
            font-weight: 500;
            white-space: nowrap;
            text-decoration: none;
            cursor: pointer;
            transition: box-shadow 200ms ease-out, color 200ms ease-out;
        }

        .nav:hover {
            box-shadow: var(--neu-raised-xs);
            color: var(--text);
        }

        .nav:active {
            box-shadow: var(--neu-recessed-sm);
        }

        .nav:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 2px;
        }

        .notice {
            margin: var(--space-4);
            padding: var(--space-5);
            border-radius: var(--radius-lg);
            background: var(--bg);
            box-shadow: var(--neu-raised);
            color: var(--muted);
            text-align: center;
        }
    "## }
    .expect("the built-in global stylesheet must parse")
}

/// Mounts the global stylesheet for the component's lifetime.
///
/// Kept as a component rather than a `static` because a [`GlobalStyle`]
/// unregisters (removes its `<style>` element) when dropped: holding it in
/// `use_state` at the app root keeps the theme alive exactly as long as the
/// app does.
#[function_component(GlobalTheme)]
pub fn global_theme() -> Html {
    let _stylesheet = use_state(global_stylesheet);
    Html::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_css_defines_both_themes_symmetrically() {
        // On the host there is no DOM, but stylist still builds the sheet
        // string, so the token sets of the two blocks can be compared here;
        // the WASM theme test then proves the same stylesheet actually paints.
        let css = global_stylesheet().get_style_str().to_string();
        let tokens_of = |selector: &str| -> Vec<String> {
            let start = css
                .find(selector)
                .unwrap_or_else(|| panic!("{selector} missing:\n{css}"));
            let block = &css[start..];
            let open = block.find('{').unwrap();
            let close = block[open..].find('}').unwrap() + open;
            let body = &block[open + 1..close];
            let mut names: Vec<String> = body
                .split(';')
                .filter_map(|decl| decl.split(':').next())
                .map(|name| name.trim().to_string())
                .filter(|name| name.starts_with("--"))
                .collect();
            names.sort();
            names
        };
        let dark = tokens_of(":root");
        let light = tokens_of("[data-theme=\"light\"]");
        assert!(!dark.is_empty());
        assert_eq!(dark, light, "theme token sets must be identical");
        for token in [
            "--bg",
            "--surface",
            "--text",
            "--muted",
            "--accent",
            "--radius",
            "--font-sans",
            "--font-mono",
            "--topbar-h",
            "--neu-shadow",
            "--neu-highlight",
            "--neu-raised",
            "--neu-raised-sm",
            "--neu-raised-xs",
            "--neu-recessed",
            "--neu-recessed-sm",
            "--neu-recessed-focus",
            "--listing-row-columns",
            "--listing-row-gap",
            "--listing-row-padding",
        ] {
            assert!(
                dark.iter().any(|t| t == token),
                "{token} missing from :root"
            );
        }
        assert!(
            css.contains("font-family: var(--font-sans)"),
            "body base rule:\n{css}"
        );
    }

    #[test]
    fn shell_rules_include_logo_and_top_search() {
        let css = global_stylesheet().get_style_str().to_string();
        let block_of = |selector: &str| -> String {
            // Last occurrence: a combined selector list (`.nav, .navActive`)
            // precedes the standalone `.navActive` rule that carries the
            // active colours, and it is the standalone block being pinned.
            let start = css
                .rfind(selector)
                .unwrap_or_else(|| panic!("{selector} missing:\n{css}"));
            let block = &css[start..];
            let open = block.find('{').unwrap();
            let close = block[open..].find('}').unwrap() + open;
            block[open + 1..close].to_string()
        };
        // BrandLogo (old App.module.scss `.logo` / `.logoImg`).
        let logo = block_of(".logo {");
        assert!(logo.contains("max-width: 8rem"), ".logo block:\n{logo}");
        let logo_img = block_of(".logoImg {");
        assert!(
            logo_img.contains("object-fit: contain"),
            ".logoImg block:\n{logo_img}"
        );
        assert!(
            logo_img.contains("width: 1.5rem"),
            ".logoImg block:\n{logo_img}"
        );
        // The topbar's whole-drive search box: a recessed pill between
        // the brand and the trailing entries (the favorites/recent group
        // it replaced is gone with those features).
        // First occurrence: the `@container` narrow-bar `.topSearch` rule
        // legitimately reuses the selector later in the sheet.
        let search_start = css
            .find(".topSearch {")
            .unwrap_or_else(|| panic!(".topSearch missing:\n{css}"));
        let search_block = &css[search_start..];
        let search_open = search_block.find('{').unwrap();
        let search_close = search_block[search_open..].find('}').unwrap() + search_open;
        let search = &search_block[search_open + 1..search_close];
        assert!(
            search.contains("box-shadow: var(--neu-recessed)"),
            ".topSearch block:\n{search}"
        );
        let search_input = block_of(".topSearchInput {");
        assert!(
            search_input.contains("min-width: 0"),
            ".topSearchInput block:\n{search_input}"
        );
        assert!(
            !css.contains(".navGroup"),
            "navGroup must be gone with favorites/recent:\n{css}"
        );
        assert!(
            css.contains("prefers-reduced-motion"),
            "reduced-motion guard missing:\n{css}"
        );
        // The top search reflows by the top bar's own width (a named
        // container), never by the viewport: the same rule must survive
        // stylist's stylesheet pass verbatim, media query gone.
        assert!(
            css.contains("container-name: topbar") && css.contains("@container topbar"),
            "topbar container query missing:\n{css}"
        );
        assert!(
            !css.contains("@media (max-width: 767px)"),
            "viewport breakpoint for .topSearch must be gone:\n{css}"
        );
    }
}
