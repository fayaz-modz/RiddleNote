import { listen } from "@tauri-apps/api/event";
import { readVaultFile, writeVaultFile } from "$lib/api/vault";
import { findPluginForExtension } from "./contributions";
import { emitPluginEvent } from "./events";
import { pluginManager } from "./manager.svelte";
import type { PluginManifest } from "./types";

declare global {
  interface Window {
    __RIDDLENOTE_PLUGIN_API__?: {
      version: number;
      registerPlugin: (manifest: PluginManifest) => void;
      isEnabled: (pluginId: string) => boolean;
      getManifests: () => PluginManifest[];
    };
  }
}

let hostInstalled = false;
let unlistenConflict: (() => void) | null = null;

/**
 * Exposes `window.__RIDDLENOTE_PLUGIN_API__` so external plugin repos (loaded
 * at runtime from `.riddlenote/plugins/<id>/`) can register manifests without
 * importing RiddleNote internals, and listens for `plugin-sync-conflict`
 * events to invoke lazy `onConflict` hooks on enabled plugins.
 */
export function installPluginRuntimeHost(): () => void {
  if (typeof window !== "undefined" && !window.__RIDDLENOTE_PLUGIN_API__) {
    window.__RIDDLENOTE_PLUGIN_API__ = {
      version: 1,
      registerPlugin: (manifest) => pluginManager.registerManifest(manifest),
      isEnabled: (pluginId) => pluginManager.isEnabled(pluginId),
      getManifests: () => pluginManager.manifests,
    };
  }

  if (!hostInstalled) {
    hostInstalled = true;
    void listen<{
      vaultPath: string;
      shareId: string;
      relPath: string;
      conflictRel: string;
    }>("plugin-sync-conflict", async (ev) => {
      const { vaultPath, relPath, conflictRel } = ev.payload;
      void emitPluginEvent("sync:conflict", ev.payload);
      const ext = relPath.split(".").pop()?.toLowerCase() ?? "";
      const match = findPluginForExtension(ext);
      if (!match) return;

      const lease = await pluginManager.acquire(match.manifest.id);
      if (!lease) return;
      try {
        if (!lease.module.onConflict) return;
        const [localText, remoteText] = await Promise.all([
          readVaultFile(vaultPath, relPath),
          readVaultFile(vaultPath, conflictRel),
        ]);
        const enc = new TextEncoder();
        const dec = new TextDecoder();
        const result = await lease.module.onConflict(
          enc.encode(localText),
          enc.encode(remoteText),
          { relPath }
        );
        if (result.action === "merged") {
          await writeVaultFile(vaultPath, relPath, dec.decode(result.bytes));
        }
      } catch {
        // Leave conflict-1.<name> copy untouched if plugin merge fails
      } finally {
        lease.release();
      }
    }).then((unlisten) => {
      unlistenConflict = unlisten;
    });
  }

  return () => {
    unlistenConflict?.();
    unlistenConflict = null;
    hostInstalled = false;
  };
}
