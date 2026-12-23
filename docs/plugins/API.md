# RiddleNote Plugin API Reference (v1)

Runtime host global: `window.__RIDDLENOTE_PLUGIN_API__`

```ts
interface RiddleNotePluginApiHost {
  version: number; // 1
  registerPlugin: (manifest: PluginManifest) => void;
  isEnabled: (pluginId: string) => boolean;
  getManifests: () => PluginManifest[];
}
```

## Lifecycle & Zero-Startup-Lag Model

1. **Discovery**: RiddleNote reads `.riddlenote/plugins/<id>/manifest.json` and registers metadata only. Zero plugin JS runs at startup.
2. **Contributions**: Commands, views, search providers, explorer menus, editor menus, sidebar menus, file icons, events, and schedules are read declaratively from the manifest.
3. **Activation (`acquire`)**: When a trigger fires, RiddleNote dynamically imports `main.js`, builds `PluginContext`, and calls `activate(ctx)`.
4. **Refcounted leases**: Multiple open tabs/views share one loaded instance.
5. **Unload (`release`)**: Closing a view/file releases immediately; transient hooks (commands, events, schedules, searches) release right after execution and unload after `idleUnloadMs` (default `30000`). Disposers and `deactivate()` run on unload.

## `PluginManifest`

| Field | Type | Description |
| --- | --- | --- |
| `id` | `string` | Unique plugin ID (folder name under `.riddlenote/plugins/`). |
| `name` | `string` | Display name in Settings and Command Palette. |
| `version` | `string` | Semver version string. |
| `description?` | `string` | Short description shown in Community plugins. |
| `author?` | `string` | Author name or URL. |
| `defaultEnabled?` | `boolean` | Default toggle state (defaults to `true`). |
| `activatesOn` | `PluginActivationTrigger[]` | Triggers (`file:<ext>`, `embed:<ext>`, `codeblock:<lang>`, `command:<id>`, `view:<id>`, `search:<id>`, `slash:<label>`, `menu:explorer`, `menu:editor`, `menu:sidebar`, `event:<name>`, `schedule:<id>`, `settings`, `startup`). |
| `idleUnloadMs?` | `number` | Grace period before unloading after last lease drops. |
| `commands?` | `PluginCommandManifest[]` | Static Command Palette actions. |
| `views?` | `PluginViewManifest[]` | Virtual pages / custom UI tabs (no file on disk). |
| `searchProviders?` | `PluginSearchProviderManifest[]` | Raycast-style dynamic `Ctrl+P` search providers. |
| `slashCommands?` | `PluginSlashManifest[]` | Editor `/` autocomplete entries. |
| `explorerMenus?` | `PluginExplorerMenuManifest[]` | Left sidebar file explorer context menu (`New >` or actions). |
| `editorMenus?` | `PluginEditorMenuManifest[]` | CodeMirror right-click menu (`when: "selection" \| "no-selection" \| "always"`). |
| `sidebarMenus?` | `PluginSidebarMenuManifest[]` | Right/left sidebar tab context menu items. |
| `fileHandlers?` | `PluginFileHandlerManifest[]` | Custom file extensions, icons, and CRDT modes (`text \| json \| custom \| none`). |
| `codeBlocks?` | `string[]` | Custom fenced code block languages (e.g. `["mychart"]`). |
| `events?` | `PluginEventName[]` | Declarative lifecycle event subscriptions. |
| `schedules?` | `PluginScheduleManifest[]` | Lazy interval/cron background jobs. |
| `hasSettings?` | `boolean` | Shows a **Settings** button inside Core/Community plugins and lazily mounts `mountSettings`. |
| `tier?` | `"core" \| "community"` | Maintained built-in (`core`, not uninstallable) vs third-party (`community`, default). |
| `main?` | `string` | ESM entry filename (defaults to `"main.js"`). |
| `styles?` | `string` | Optional CSS filename (defaults to `"styles.css"`), auto-injected on load and removed on unload. |

## `PluginContext`

Passed to `activate`, `mountView`, `mountSettings`, and all `on*` hooks:

- `id: string` — plugin ID.
- `vaultPath: string` — absolute path of the active vault.
- `settings: { load(): Promise<Record<string, unknown>>; save(partial: Record<string, unknown>): Promise<void> }` — layered settings in `.riddlenote/plugins/<id>/`.
- `registerDisposer(fn: () => void)` — cleanup run automatically on unload.
- `db.shared(relPath)` — synced virtual `.rdb` SQLite database (`query`, `exec`).
- `db.local(name?)` — unsynced raw SQLite database in `.riddlenote/plugins/<id>/local/<name>.local.db` (`query`, `exec`, `batch`).
- `sync` — `getShareForPath`, `getPeers`, `broadcast(shareId, channel, payload)`, `onMessage(channel, handler)`.
- `crdt` — `openSession({ vaultPath, relPath, seedContent?, mode, localNodeId, deviceName })`.
  - **Two-layer sync model**:
    - **Live stream deltas (ephemeral, droppable, latest-wins via `awareness` QUIC datagrams)**: use `session.awareness.setLocalStateField(...)` or `session.sendPreview(patch)` / `session.onPreview((clientId, patch) => ...)` for cursors, selections, drag/resize/arrow previews, and in-progress strokes. RiddleNote gates awareness IPC with a 1-slot latest-wins queue so frames never back up.
    - **Transactions (durable, reliable via `ydoc`)**: wrap final committed edits (on `pointerup`, delete, undo/redo, shape conversion) in `ydoc.transact(() => { ... })` so peers apply them atomically.
  - **No feedback loops**: call `session.ackDiskSaved(content)` after saving serialized content to disk so the sync engine records the exact saved hash and never bounces incoming remote updates back as `"1 up"`.
  - **Separate display and disk state**: keep remote ephemeral previews out of `Y.Doc` and disk serialization, and track a monotonic revision so edits arriving mid-save trigger a follow-up flush without being reset.
  - **Reconnect & error hooks**: subscribe with `session.onReconnect(() => ...)` (fires on presence, `online`, and tab foreground) and `session.onError((err) => ...)`.
  - Note: RiddleNote automatically uses the real `localNodeId` for awareness identity even if a plugin omits it.
- `notify` — `info`, `success`, `warning`, `error`, `dismiss` (supports `{ title, durationMs, actionLabel, onAction }`).
- `nav` — `openNote(relPath)`, `openPluginView(pluginId, viewId)`, `openSettings(sectionId?)`, `openPluginSettings(pluginId)`.

## Custom UIs (Any Framework)

### Virtual pages / dashboards (`mountView`)

```ts
mountView(container: HTMLElement, ctx: PluginViewContext): (() => void) | void | Promise<(() => void) | void>
```

`ctx` contains `{ viewId, vaultPath, theme, plugin, openFile, setTitle?, onThemeChange }`.

- **React**: `const root = createRoot(container); root.render(<App {...ctx} />); return () => root.unmount();`
- **Vue**: `const app = createApp(App, ctx); app.mount(container); return () => app.unmount();`
- **Svelte 5**: `const inst = mount(App, { target: container, props: ctx }); return () => unmount(inst);`
- **Web Components**: export `viewWebComponent: "my-dashboard-el"` (receives `el.rnContext = ctx`).

## Custom File Editors & Web Components

- Export `editorComponent` (Svelte 5) or `editorWebComponent` (Custom Element receiving `el.rnContext` and emitting `rn-change` / `rn-save` `CustomEvent`s with `{ detail: { content } }`).
- `PluginFileHost` mounts your Custom Element once per file (`untrack`s `content` updates) and updates `el.rnContext` only when `vaultPath`, `relPath`, or `theme` changes. Inside your element, guard `set rnContext` so echoes of your own `onChange` never re-render your framework root.
- Defer `ctx.onChange(serialized)` until gesture end / idle (`1.5–2s` after `pointerup`) — RiddleNote's `updateContent()` automatically handles debounced disk persistence (`2500ms` for non-Markdown files) and skips Markdown wikilink indexing for non-`.md` files.

## Loading, Styles & Dev Workflow

- Community plugins in `.riddlenote/plugins/<id>/` are read via Rust (`read_plugin_file`) and imported lazily as ESM `blob:` URLs (cross-platform across Linux WebKitGTK, macOS WKWebView, Windows WebView2, and Android).
- Optional `styles.css` (or `manifest.styles`) is injected into `<head>` as `<style data-rn-plugin-style="<id>">` when loaded and removed on unload/disable.
- During desktop dev, toggling a plugin off/on in Settings uses dev cache-busting (`?t=<timestamp>`) to reload rebuilt bundles. On Android, bundled `static/plugins/` assets update on rebuild/reinstall.

### Settings inside Community plugins

Set `"hasSettings": true` in `manifest.json` and export:

```ts
mountSettings(container: HTMLElement, ctx: PluginContext): (() => void) | void | Promise<(() => void) | void>
```

## Raycast-Style Quick Search (`searchProviders`)

```ts
search(query: string, providerId: string, ctx: PluginContext, signal?: AbortSignal): Promise<PluginSearchResult[]> | PluginSearchResult[]
onSearchSelect(result: PluginSearchResult, providerId: string, ctx: PluginContext): void | Promise<void>
```

- Set `prefix` (e.g. `"="`, `"task:"`) to trigger only when the user types that prefix.
- Set `exclusive: true` to hide built-in Notes/Actions/Presets when the prefix matches.
- Always respect `signal?.aborted` for async work; queries are debounced (90ms).

## Context Menus

- **Left sidebar (explorer)**: `explorerMenus` → `onExplorerMenu(menuId, { vaultPath, entry?, targetDir, openFile, refreshTree }, ctx)`
- **Right sidebar (tab menu)**: `sidebarMenus` → `onSidebarMenu(menuId, { placement, target? }, ctx)`
- **Editor**: `editorMenus` with `when: "selection" | "no-selection" | "always"` → `onEditorMenu(menuId, menuCtx, ctx)`

## Lazy Events & Cron Jobs

### Events

Supported names: `"file:created"`, `"file:deleted"`, `"file:renamed"`, `"file:modified"`, `"property:changed"`, `"note:opened"`, `"sync:conflict"`.

```ts
onEvent(event, payload, ctx) { /* called only if declared in manifest.events */ }
```

### Hotkeys

Plugins get hotkey support automatically with zero boilerplate:

1. **Declarative (preferred, zero startup JS)**: any item in `manifest.commands` or `manifest.views` automatically appears in **Settings → Hotkeys** and can be rebound by the user.
   - `commands`: `{ id, label, shortcut?, category?, scope?: "global" | "editor" | "self" | "plugin:<id>", keywords? }`
   - `views`: `{ id, title, shortcut?, keywords? }`
   - Use `scope: "self"` so your plugin's hotkeys only fire while focus is inside your plugin's file/view — letting you safely override global shortcuts without creating duplicate conflicts.
   - A plugin's default `shortcut` is only auto-bound when that key combo is **unused** in its context; otherwise it stays unbound with a hint showing which command owns the default key.
2. **Runtime (`ctx.hotkeys`)**: for dynamic commands registered inside `activate(ctx)`:
   ```ts
   const dispose = ctx.hotkeys.register({
     id: "run-report",
     label: "Run report",
     defaultHotkey: "mod+alt+r",
     scope: "self", // "global" | "editor" | "self" | "plugin:<id>"
     run: () => { /* ... */ },
   });
   const mine = ctx.hotkeys.list(); // [{ id, label, scope, hotkey, defaultHotkey, conflict, overrides }]
   ```
   Registrations are automatically disposed when the plugin unloads.

### Schedules

Declare in `manifest.schedules`:

- `{ id: "digest", intervalMs: 300000 }` (minimum `1000` ms)
- `{ id: "hourly", cron: "0 * * * *", runOnWake: true }` (supports `*/N * * * *`, `0 */N * * *`, `0 * * * *`)

```ts
onSchedule(jobId, ctx) { /* plugin is acquired for this call and released after */ }
```

## Conflict Resolution (`onConflict`)

When two devices diverge on a plugin-owned file, RiddleNote emits `plugin-sync-conflict` and lazily calls:

```ts
onConflict(localBytes: Uint8Array, remoteBytes: Uint8Array, ctx: { relPath: string })
  : Promise<{ action: "merged"; bytes: Uint8Array } | { action: "copy-conflict" }>
```

## Design Tokens (Light/Dark & Accent Safe)

Use RiddleNote CSS variables so your UI automatically matches light/dark mode and user accent overrides:

- Surfaces: `--ui-background`, `--rn-surface-sunken`, `--ui-popover`
- Text: `--ui-foreground`, `--ui-muted-foreground`
- Borders: `--ui-border`
- Accent: `--rn-accent`
- Do **not** hardcode `#fff`, `#000`, or fixed hex link colors.
