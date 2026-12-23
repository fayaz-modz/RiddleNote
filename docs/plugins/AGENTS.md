# Agent Guidelines for RiddleNote Plugins

Read this before creating or modifying a RiddleNote plugin repository.

## Required Structure

- `manifest.json` — valid against `manifest.schema.json`.
- `main.js` — single ESM bundle with `export default { ... }`.
- Optional `styles.css` — scoped CSS using RiddleNote design tokens only.
- Do **not** import RiddleNote source files or internals; interact only through `ctx` and `window.__RIDDLENOTE_PLUGIN_API__`.

## Hard Rules

1. **Zero startup cost**: Always declare narrow `activatesOn` triggers. Avoid `"startup"` unless strictly required.
2. **Return disposers**: Every `mountView`, `mountSettings`, and `registerDisposer` callback must clean up DOM nodes, event listeners, timers, and subscriptions on unmount.
3. **Framework isolation**: Mount React, Vue, Svelte, or Solid directly into the provided `container` element inside `mountView` / `mountSettings`. Unmount cleanly in the returned disposer.
4. **Storage split**:
   - Use `ctx.db.local(name)` for caches, indexes, and device-only state (never synced).
   - Use `ctx.db.shared(relPath)` for user-facing `.rdb` data that syncs across devices.
   - Use `ctx.settings.load()` / `ctx.settings.save(partial)` for plugin settings.
5. **Respect theme tokens**: Use `var(--ui-background)`, `var(--ui-foreground)`, `var(--ui-border)`, and `var(--rn-accent)`. Never hardcode `#fff` / `#000` backgrounds or text colors.
6. **Cancel async search work**: In `search(query, providerId, ctx, signal)`, check `signal?.aborted` before returning or mutating state.
7. **Guard Custom Element `rnContext` setters**: Only re-render your React/Vue/Solid root when `vaultPath`, `relPath`, or `theme` changes — never on `content` echoes from your own `onChange`.
8. **Batch CRDT & defer disk writes**: Wrap multi-element Yjs mutations in `ydoc.transact()`, avoid storing full growing arrays (e.g. pen strokes) in `Y.Map` on every frame (flush on `pointerup`), skip stale cursor replay backlogs, and defer `ctx.onChange` until gesture end.
9. **Keep files modular**: Avoid giant monolithic files; bundle to `main.js` (and optional `styles.css`) as a build step.

## Verification Checklist

- [ ] `manifest.json` includes `id`, `name`, `version`, and accurate `activatesOn`.
- [ ] Build produces a clean ESM `main.js` with no unresolved host imports.
- [ ] `mountView` / `mountSettings` unmount cleanly when the tab or settings panel closes.
- [ ] `onSearchSelect`, `onCommand`, `onEvent`, and `onSchedule` handle errors gracefully and use `ctx.notify` for user-facing feedback.
- [ ] No hardcoded light/dark colors.
