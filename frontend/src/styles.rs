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

use stylist::global_style;
use stylist::GlobalStyle;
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

            --bg: #0d1117;
            --surface: #161b22;
            --surface-raised: #1c2129;
            --surface-hover: #22282f;
            --overlay: rgba(6, 8, 12, 0.72);

            --text: #e6edf3;
            --muted: #8b949e;
            --text-faint: #6e7681;

            --accent: #4c8dff;
            --accent-hover: #6ea3ff;
            --accent-soft: rgba(76, 141, 255, 0.16);
            --accent-contrast: #08101d;

            --danger: #f85149;
            --danger-soft: rgba(248, 81, 73, 0.16);
            --success: #3fb950;
            --warning: #d29922;

            --border: #30363d;
            --hairline: #21262d;

            --track: #262c33;

            --radius: 10px;
            --radius-sm: 6px;
            --radius-lg: 16px;
            --radius-pill: 999px;

            --topbar-h: 3.5rem;

            --shadow: 0 8px 24px rgba(1, 4, 9, 0.55);
            --shadow-lg: 0 20px 48px rgba(1, 4, 9, 0.7);

            --space-1: 4px;
            --space-2: 8px;
            --space-3: 12px;
            --space-4: 16px;
            --space-5: 24px;
            --space-6: 32px;

            --font-sans: system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
            --font-mono: ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace;

            --listing-row-columns: 1.5rem minmax(0, 1fr) 4rem 6rem 10rem;
            --listing-row-gap: var(--space-3);
            --listing-row-padding: var(--space-2) var(--space-3);
        }

        [data-theme="light"] {
            color-scheme: light;

            --bg: #f6f8fa;
            --surface: #ffffff;
            --surface-raised: #ffffff;
            --surface-hover: #eef1f4;
            --overlay: rgba(27, 31, 36, 0.45);

            --text: #1f2328;
            --muted: #59636e;
            --text-faint: #818b96;

            --accent: #1f6feb;
            --accent-hover: #1a5fd0;
            --accent-soft: rgba(31, 111, 235, 0.12);
            --accent-contrast: #ffffff;

            --danger: #cf222e;
            --danger-soft: rgba(207, 34, 46, 0.1);
            --success: #1a7f37;
            --warning: #9a6700;

            --border: #d1d9e0;
            --hairline: #e1e6eb;

            --track: #e7ebef;

            --radius: 10px;
            --radius-sm: 6px;
            --radius-lg: 16px;
            --radius-pill: 999px;

            --topbar-h: 3.5rem;

            --shadow: 0 8px 24px rgba(15, 23, 42, 0.12);
            --shadow-lg: 0 20px 48px rgba(15, 23, 42, 0.18);

            --space-1: 4px;
            --space-2: 8px;
            --space-3: 12px;
            --space-4: 16px;
            --space-5: 24px;
            --space-6: 32px;

            --font-sans: system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
            --font-mono: ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace;

            --listing-row-columns: 1.5rem minmax(0, 1fr) 4rem 6rem 10rem;
            --listing-row-gap: var(--space-3);
            --listing-row-padding: var(--space-2) var(--space-3);
        }

        body {
            margin: 0;
            background: var(--bg);
            color: var(--text);
            font-family: var(--font-sans);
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
            display: flex;
            align-items: center;
            justify-content: space-between;
            box-sizing: border-box;
            min-height: var(--topbar-h);
            gap: var(--space-3);
            padding: var(--space-3) var(--space-4);
            border-bottom: 1px solid var(--hairline);
            background: var(--surface);
            font-weight: 600;
            position: relative;
            z-index: 16;
        }

        .brand {
            display: inline-flex;
            align-items: center;
            gap: var(--space-2);
            min-width: 0;
            overflow: hidden;
            white-space: nowrap;
            text-overflow: ellipsis;
        }

        /* The logo is free text from settings — an emoji or a word nobody should see spelled out in full. */
        .logo {
            max-width: 8rem;
            overflow: hidden;
            text-overflow: ellipsis;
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
            border-radius: var(--radius-sm);
        }

        .navGroup {
            display: inline-flex;
            flex: 1;
            align-items: center;
            justify-content: center;
            gap: var(--space-2);
            min-width: 0;
        }

        .nav,
        .navActive {
            flex: none;
            padding: var(--space-1) var(--space-3);
            border: 1px solid transparent;
            border-radius: var(--radius-pill);
            background: transparent;
            color: var(--muted);
            font-family: inherit;
            font-size: 0.85rem;
            white-space: nowrap;
            text-decoration: none;
            cursor: pointer;
        }

        .nav:hover,
        .navActive:hover {
            background: var(--surface-hover);
            color: var(--text);
        }

        .nav:focus-visible,
        .navActive:focus-visible {
            outline: 2px solid var(--accent);
            outline-offset: 1px;
        }

        /* The open panel's own entry, marked the way the browser view marks its active layout control. */
        .navActive,
        .nav[aria-expanded="true"] {
            border-color: var(--border);
            background: var(--accent-soft);
            color: var(--accent);
            font-weight: 600;
        }

        .notice {
            margin: 0;
            padding: var(--space-5);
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
            let start = css.find(selector).unwrap_or_else(|| panic!("{selector} missing:\n{css}"));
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
            "--listing-row-columns",
            "--listing-row-gap",
            "--listing-row-padding",
        ] {
            assert!(dark.iter().any(|t| t == token), "{token} missing from :root");
        }
        assert!(css.contains("font-family: var(--font-sans)"), "body base rule:\n{css}");
    }

    #[test]
    fn shell_rules_include_logo_and_active_nav() {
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
        assert!(logo_img.contains("object-fit: contain"), ".logoImg block:\n{logo_img}");
        assert!(logo_img.contains("width: 1.5rem"), ".logoImg block:\n{logo_img}");
        // Centered nav group between brand and the trailing entries.
        let group = block_of(".navGroup {");
        assert!(group.contains("flex: 1"), ".navGroup block:\n{group}");
        assert!(group.contains("justify-content: center"), ".navGroup block:\n{group}");
        assert!(group.contains("display: inline-flex"), ".navGroup block:\n{group}");
        // The open panel's entry, marked by class or aria-expanded: one rule
        // listing both selectors (`.navActive, .nav[aria-expanded="true"]`),
        // pinned through the aria selector, which only that rule carries.
        let active = block_of(".nav[aria-expanded=\"true\"] {");
        assert!(active.contains("background: var(--accent-soft)"), ".navActive block:\n{active}");
        assert!(active.contains("color: var(--accent)"), ".navActive block:\n{active}");
        assert!(active.contains("font-weight: 600"), ".navActive block:\n{active}");
        assert!(active.contains("border-color: var(--border)"), ".navActive block:\n{active}");
        assert!(
            css.contains(".nav[aria-expanded=\"true\"]"),
            "aria-expanded active hook missing:\n{css}"
        );
    }
}
