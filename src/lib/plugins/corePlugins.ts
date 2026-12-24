import { pluginManager } from "./manager.svelte";
import type { PluginManifest, PluginModule } from "./types";

const coreStyleEls = new Map<string, HTMLStyleElement>();

async function ensureStaticPluginStyle(pluginId: string, url: string): Promise<void> {
  if (typeof document === "undefined" || coreStyleEls.has(pluginId)) return;
  try {
    const res = await fetch(url);
    if (!res.ok) return;
    const css = await res.text();
    const el = document.createElement("style");
    el.dataset.rnPluginStyle = pluginId;
    el.textContent = css;
    document.head.appendChild(el);
    coreStyleEls.set(pluginId, el);
  } catch {
    // Missing optional stylesheet
  }
}

function removeStaticPluginStyle(pluginId: string): void {
  const el = coreStyleEls.get(pluginId);
  if (el) {
    el.remove();
    coreStyleEls.delete(pluginId);
  }
}

/**
 * Built-in plugins maintained by RiddleNote ("core" tier).
 * Metadata-only registration — zero startup code execution.
 */
export const CORE_PLUGINS: PluginManifest[] = [
  {
    id: "typst",
    name: "Typst",
    version: "1.0.0",
    author: "RiddleNote",
    tier: "core",
    description: "Typst document editing, live split preview, formatting, and PDF/SVG export.",
    defaultEnabled: true,
    activatesOn: ["file:typ", "command:typst-init"],
    fileHandlers: [
      {
        extensions: ["typ"],
        label: "Typst document",
        crdtMode: "text",
        createExtension: "typ",
        createDefaultName: "Untitled",
      },
    ],
    load: async () => {
      const [, editorMod] = await Promise.all([
        import("$lib/api/typst"),
        import("./TypstEditorHost.svelte"),
      ]);
      return {
        editorComponent: editorMod.default,
        deactivate() {
          // Listeners and preview component are torn down reactively when disabled
        },
      };
    },
  },
  {
    id: "excalidraw",
    name: "Excalidraw",
    version: "0.1.0",
    author: "RiddleNote",
    tier: "core",
    description: "Excalidraw @next whiteboarding with live collab, offline element-level CRDT merging, and cached SVG embeds.",
    defaultEnabled: true,
    hasSettings: true,
    activatesOn: [
      "file:excalidraw",
      "embed:excalidraw",
      "codeblock:excalidraw",
      "command:new-drawing",
      "view:gallery",
      "settings",
    ],
    fileHandlers: [
      {
        extensions: ["excalidraw"],
        label: "Excalidraw drawing",
        crdtMode: "json",
        createExtension: "excalidraw",
        createDefaultName: "Untitled",
        hideMarkdownToggle: true,
        showCollabStack: true,
      },
    ],
    explorerMenus: [
      {
        id: "new-drawing",
        label: "Drawing",
        target: "both",
        section: "new",
      },
    ],
    commands: [
      {
        id: "new-drawing",
        label: "Excalidraw: New drawing",
      },
    ],
    views: [
      {
        id: "gallery",
        title: "Drawings",
        placement: "main-tab",
        singleton: true,
      },
    ],
    codeBlocks: ["excalidraw"],
    load: async () => {
      const bust = import.meta.env.DEV ? `?t=${Date.now()}` : "";
      await ensureStaticPluginStyle("excalidraw", `/plugins/excalidraw/styles.css${bust}`);
      const res = await fetch(`/plugins/excalidraw/main.js${bust}`, {
        cache: import.meta.env.DEV ? "no-store" : "default",
      });
      if (!res.ok) throw new Error(`Failed to fetch Excalidraw bundle (${res.status})`);
      const code = await res.text();
      const blob = new Blob([code], { type: "application/javascript" });
      const blobUrl = URL.createObjectURL(blob);
      try {
        const mod = (await import(/* @vite-ignore */ blobUrl)) as {
          default?: PluginModule;
        } & PluginModule;
        const resolved = mod.default ?? mod;
        const origDeactivate = resolved.deactivate;
        return {
          ...resolved,
          deactivate: async () => {
            removeStaticPluginStyle("excalidraw");
            await origDeactivate?.();
          },
        };
      } finally {
        URL.revokeObjectURL(blobUrl);
      }
    },
  },
  {
    id: "daily-notes",
    name: "Daily notes",
    version: "1.0.0",
    author: "RiddleNote",
    tier: "core",
    description: "Daily notes with customizable date-based path syntax, templates, and a right-sidebar calendar.",
    defaultEnabled: true,
    hasSettings: true,
    activatesOn: ["command:open-today", "view:calendar", "settings"],
    events: ["file:created", "file:deleted", "file:renamed"],
    commands: [
      {
        id: "open-today",
        label: "Daily notes: Open today's daily note",
      },
    ],
    views: [
      {
        id: "calendar",
        title: "Calendar",
        placement: "right-sidebar",
        singleton: true,
      },
    ],
    load: async () => {
      const bust = import.meta.env.DEV ? `?t=${Date.now()}` : "";
      await ensureStaticPluginStyle("daily-notes", `/plugins/daily-notes/styles.css${bust}`);
      const res = await fetch(`/plugins/daily-notes/main.js${bust}`, {
        cache: import.meta.env.DEV ? "no-store" : "default",
      });
      if (!res.ok) throw new Error(`Failed to fetch Daily notes bundle (${res.status})`);
      const code = await res.text();
      const blob = new Blob([code], { type: "application/javascript" });
      const blobUrl = URL.createObjectURL(blob);
      try {
        const mod = (await import(/* @vite-ignore */ blobUrl)) as {
          default?: PluginModule;
        } & PluginModule;
        const resolved = mod.default ?? mod;
        const origDeactivate = resolved.deactivate;
        return {
          ...resolved,
          deactivate: async () => {
            removeStaticPluginStyle("daily-notes");
            await origDeactivate?.();
          },
        };
      } finally {
        URL.revokeObjectURL(blobUrl);
      }
    },
  },
];

export function registerCorePlugins(): void {
  for (const manifest of CORE_PLUGINS) {
    if (!pluginManager.getManifest(manifest.id)) {
      pluginManager.registerManifest(manifest);
    }
  }
}
