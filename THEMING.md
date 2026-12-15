# RiddleNote Theming & Design System Guide

RiddleNote separates structure, theme styling, and user CSS overrides using CSS Cascade Layers and a stable DOM/attribute contract.

## Vault Storage

All vault-local appearance assets live inside `<vault>/.riddlenote/`:

- `.riddlenote/themes/*.css` — Single-file themes (selectable in Settings → Appearance → Themes).
- `.riddlenote/snippets/*.css` — Custom CSS snippets, toggleable individually (Settings → Appearance → Custom CSS).
- `.riddlenote/fonts/*` — Font files (`.ttf`, `.otf`, `.woff`, `.woff2`) and `@font-face` CSS sheets.
- `.riddlenote/settings.json` — Persists `activeTheme`, `enabledSnippets`, `colorScheme`, `fontSize`, `uiFontSize`, `fontFamily`, `accentColor`, and inline `customCss`.

## Cascade Priority

Declared at the top of `src/lib/styles/riddlenote.css`:

```css
@layer ui-sdk, rn-base, rn-components, rn-plugin, rn-theme, rn-settings, rn-user;
```

Priority order (lowest → highest):
1. `ui-sdk` — Base primitive library styles.
2. `rn-base` — Design tokens (`:root`, `[data-color-scheme="light" | "dark"]`) and resets.
3. `rn-components` — Default RiddleNote component styles (zero `!important`).
4. `rn-plugin` — Plugin styles (`<style id="rn-plugin-css">`).
5. `rn-theme` — Active theme from `.riddlenote/themes/*.css` (`<style id="rn-theme-css">`).
6. `rn-settings` — Explicit user Settings overrides (font sizes, optional custom font/accent) (`<style id="rn-settings-vars">`).
7. `rn-user` — Enabled `.riddlenote/snippets/*.css` (`<style id="rn-user-snippets">`) followed by inline CSS (`<style id="rn-user-css">`).

All theme files and user snippets are automatically wrapped into their respective `@layer`, so themes and snippets never need `!important` to override defaults, and user CSS snippets always override themes and plugins.

## Theme Plugin Format

A theme is a single `.css` file with a YAML metadata comment block at the very top:

```css
/*
name: Minimal Slate
id: minimal-slate
author: Your Name
version: 1.0.0
description: Clean neutral slate theme.
mode: both
*/

:root {
  --rn-accent: light-dark(#2563eb, #60a5fa);
  --rn-link-color: var(--rn-blue);
}

[data-color-scheme="dark"] {
  --ui-background: #0d1117;
  --rn-surface-elevated: #161b22;
  --rn-surface-sunken: #090c10;
  --ui-muted: #1f242c;
  --ui-border: #2a303a;
}
```

Required metadata field:
- `name` — Display name in Settings.

Optional metadata fields:
- `id` — Stable theme identifier (exposed as `data-rn-theme="<id>"` on `<html>`; defaults to slugified `name`).
- `author` — Author name.
- `version` — Version string.
- `description` — Short summary.
- `mode` — `light`, `dark`, or `both` (default `both`).

## Design Tokens

### Neutral Surfaces & Text
- `--ui-background`, `--ui-foreground`
- `--rn-surface-elevated`, `--rn-surface-sunken`, `--rn-surface-hover`
- `--ui-muted`, `--ui-muted-foreground`
- `--ui-border`, `--ui-input`, `--rn-hairline`
- `--rn-active-bg`, `--rn-active-border`

### Named Semantic Colors
- `--rn-white`, `--rn-black`, `--rn-gray`
- `--rn-red`, `--rn-green`, `--rn-blue`, `--rn-yellow`, `--rn-orange`, `--rn-teal`, `--rn-cyan`, `--rn-purple`, `--rn-pink`
- `--rn-danger` (`--ui-destructive`), `--rn-success`, `--rn-warning`, `--rn-info`

### Rare Primary Accent
- `--rn-accent`, `--rn-accent-foreground`, `--rn-accent-soft`
- `--ui-ring`, `--ui-ring-border`

### Element-Specific Tokens
- Links: `--rn-link-color`, `--rn-link-hover`, `--rn-link-external-color`
- Highlights & Selection: `--rn-highlight-bg`, `--rn-selection-bg`, `--rn-caret-color`
- Checkboxes & Badges: `--rn-checkbox-checked`, `--rn-badge-bg`, `--rn-badge-fg`
- Tags: `--rn-tag-bg`, `--rn-tag-fg`, `--rn-tag-border`
- Callouts: `--rn-callout-note`, `--rn-callout-abstract`, `--rn-callout-info`, `--rn-callout-tip`, `--rn-callout-success`, `--rn-callout-question`, `--rn-callout-warning`, `--rn-callout-failure`, `--rn-callout-danger`, `--rn-callout-bug`, `--rn-callout-example`, `--rn-callout-quote`
- Graphs: `--rn-graph-center`, `--rn-graph-note`, `--rn-graph-tag`, `--rn-graph-attachment`, `--rn-graph-link`
- Syntax Highlighting: `--rn-hl-keyword`, `--rn-hl-string`, `--rn-hl-number`, `--rn-hl-comment`, `--rn-hl-function`, `--rn-hl-type`, `--rn-hl-property`, `--rn-hl-operator`, `--rn-hl-regexp`, `--rn-hl-meta`
- Surfaces & Geometry: `--rn-radius-xs`, `--rn-radius-sm`, `--rn-radius-md`, `--rn-radius-lg`, `--rn-radius-xl`, `--rn-shadow-elevated`, `--rn-image-outline`
- Layout & Typography: `--rn-font-sans`, `--rn-font-serif`, `--rn-font-mono`, `--rn-font-feature-settings` (default `"liga" 1, "calt" 1` — ligatures; set to `normal` to disable), `--rn-editor-font-size`, `--rn-doc-max-width`, `--rn-doc-pad-x`, `--rn-doc-line-height`, `--rn-list-indent`

## Stable DOM Contract

### Root (`<html>`) Attributes
- `data-color-scheme="light" | "dark"` — Always set to the resolved active scheme.
- `data-rn-color-mode="system" | "light" | "dark"` — User's configured scheme preference.
- `data-rn-theme="<id>"` — Active theme `id` or `"default"`.
- `data-rn-mobile="true" | "false"` — Mobile breakpoint state.

### Shell IDs & Regions
- `#rn-app`, `#rn-workspace`, `#rn-onboarding`
- `#rn-ribbon[data-rn-region="ribbon"]`
- `#rn-sidebar-left`
- `#rn-main-pane`
- `#rn-statusbar[data-rn-region="statusbar"]`
- `#rn-editor-surface[data-rn-view="edit" | "preview" | "split"]`

### Dock, Tabs & Modals
- `.rn-dock`, `.rn-pane[data-rn-pane-id][data-rn-focused]`
- `.rn-tab[data-rn-kind="note" | "view"][data-rn-active="true" | "false"]`
- `[data-rn-modal="settings" | "share" | "preset" | "rename"]`

### Button Variants
- `[data-rn-variant="primary"]` / `.rn-button-accent` — Rare primary CTAs
- `[data-rn-variant="neutral"]` / `.rn-btn-neutral` / `.rn-btn-done` — Neutral gray actions (`Done`, `Save`, `Apply`)
- `[data-rn-variant="cancel"]` / `.rn-btn-cancel` — Red text cancel/reject actions
- `[data-rn-variant="destructive"]` / `.rn-btn-danger` — Destructive confirmation actions

### Markdown & Editor Elements
- Links (Live Preview & Reading Preview): `.cm-rn-wikilink`, `.rn-wikilink`, `.rn-prose a` with `data-rn-link="wikilink" | "vault" | "external"` (`data-rn-wikilink`, `data-rn-vault-href`, `data-rn-external-href`)
- Callouts: `.rn-callout[data-rn-callout="<canonical>"][data-rn-callout-raw="<raw>"]`, `.cm-rn-callout-editing[data-rn-callout]`, `.cm-rn-table-widget.is-in-callout[data-rn-callout]`
- Tasks: `[data-rn-status="<marker>"]`, `li.rn-task-item[data-rn-task]`, `li.rn-task-star`
- Footnotes: `.rn-footnote-ref[data-rn-fn-id]`, `.rn-footnotes`, `.rn-footnote-backref`, `.rn-footnote-popover`
- Properties: `.rn-properties-panel[data-rn-properties]`, `.rn-prop-row[data-rn-prop]`
