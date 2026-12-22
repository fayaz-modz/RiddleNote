import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import type { PluginManifest, PluginModule } from "./types";

export interface DiscoveredPluginManifest {
  folderId: string;
  manifestJson: string;
  entryAbsPath: string;
}

interface DiskPluginManifestJson extends Omit<PluginManifest, "load"> {
  main?: string;
}

export function buildManifestFromDiscovered(
  item: DiscoveredPluginManifest
): PluginManifest | null {
  try {
    const parsed = JSON.parse(item.manifestJson) as DiskPluginManifestJson;
    if (!parsed?.id || !parsed?.name || !parsed?.version) return null;
    return {
      ...parsed,
      tier: parsed.tier ?? "community",
      activatesOn: Array.isArray(parsed.activatesOn) ? parsed.activatesOn : [],
      load: async () => {
        const url = convertFileSrc(item.entryAbsPath);
        const mod = (await import(/* @vite-ignore */ url)) as {
          default?: PluginModule;
        } & PluginModule;
        return mod.default ?? mod;
      },
    };
  } catch {
    return null;
  }
}

/**
 * Discovers plugins under `.riddlenote/plugins/<id>/manifest.json` via Rust
 * without executing any plugin JS. `main.js` is only imported lazily when
 * one of the plugin's `activatesOn` triggers fires.
 */
export async function discoverDiskPlugins(
  vaultPath: string
): Promise<PluginManifest[]> {
  if (!vaultPath) return [];
  try {
    const discovered = await invoke<DiscoveredPluginManifest[]>(
      "list_plugin_manifests",
      { vaultPath }
    );
    const out: PluginManifest[] = [];
    for (const item of discovered) {
      const m = buildManifestFromDiscovered(item);
      if (m) out.push(m);
    }
    return out;
  } catch {
    return [];
  }
}

export async function importPluginFolder(
  vaultPath: string,
  sourceDir: string
): Promise<PluginManifest> {
  const item = await invoke<DiscoveredPluginManifest>("import_plugin_folder", {
    vaultPath,
    sourceDir,
  });
  const m = buildManifestFromDiscovered(item);
  if (!m) throw new Error("Imported plugin manifest is invalid.");
  return m;
}

export async function removePluginFolder(
  vaultPath: string,
  pluginId: string
): Promise<void> {
  await invoke("remove_plugin_folder", { vaultPath, pluginId });
}
