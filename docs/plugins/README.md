# RiddleNote Plugin SDK

Build lazy-loaded, framework-agnostic plugins for RiddleNote using React, Vue, Svelte, Solid, Web Components, or vanilla TypeScript — with **zero startup cost** and **no Rust changes required**.

## Plugin Folder Layout

Place your built plugin inside any vault at:

```text
.riddlenote/plugins/<plugin-id>/
  manifest.json        # Declarative metadata & triggers (read at startup; no JS executed)
  main.js              # Bundled ESM entry (loaded lazily only when triggered)
  settings.json        # Auto-managed shared settings (synced)
  mobile.settings.json # Optional mobile overrides
  tab.settings.json    # Optional tablet overrides
  local/               # Unsynced raw SQLite DBs (*.local.db) — excluded from sync
  cache/               # Unsynced render cache — excluded from sync
```

## 5-Minute Quickstart

1. Create `manifest.json`:

```json
{
  "id": "hello-dashboard",
  "name": "Hello Dashboard",
  "version": "0.1.0",
  "description": "Adds a virtual dashboard tab and a Raycast-style quick search command.",
  "activatesOn": ["view:dashboard", "search:hello"],
  "hasSettings": true,
  "views": [
    { "id": "dashboard", "title": "Dashboard", "placement": "main-tab", "singleton": true }
  ],
  "searchProviders": [
    { "id": "hello", "label": "Hello Search", "prefix": "hello:", "exclusive": true, "minChars": 0 }
  ]
}
```

2. Create `main.js` (ESM default export):

```js
export default {
  mountView(container, ctx) {
    const el = document.createElement("div");
    el.style.padding = "1rem";
    el.style.color = "var(--ui-foreground)";
    el.textContent = `Hello from ${ctx.vaultPath} (${ctx.theme})`;
    container.appendChild(el);

    const stopTheme = ctx.onThemeChange((theme) => {
      el.textContent = `Hello from ${ctx.vaultPath} (${theme})`;
    });
    return () => {
      stopTheme();
      el.remove();
    };
  },

  search(query) {
    return [
      { id: "open", title: `Open Dashboard${query ? `: ${query}` : ""}`, subtitle: "Virtual view" },
    ];
  },

  onSearchSelect(_item, _providerId, ctx) {
    ctx.nav.openPluginView("hello-dashboard", "dashboard");
    ctx.notify.success("Opened Dashboard");
  },
};
```

3. Open **Settings → Community plugins** and toggle **Hello Dashboard** on.
4. Press `Ctrl+P`, select **Dashboard**, or type `hello:` in the quick search palette.

## Documentation Index

- [API.md](./API.md) — Full manifest, module hooks, `PluginContext`, CRDT/sync, DB, and CSS design tokens.
- [AGENTS.md](./AGENTS.md) — Rules and verification checklist for coding agents building plugins.
- [llms.txt](./llms.txt) — Compact LLM reference index.
- [manifest.schema.json](./manifest.schema.json) — JSON Schema for `manifest.json` validation.
