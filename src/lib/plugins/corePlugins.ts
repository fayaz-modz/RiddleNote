import { pluginManager } from "./manager.svelte";
import type { PluginManifest } from "./types";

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
    load: async () => ({}),
  },
];

export function registerCorePlugins(): void {
  for (const manifest of CORE_PLUGINS) {
    if (!pluginManager.getManifest(manifest.id)) {
      pluginManager.registerManifest(manifest);
    }
  }
}
