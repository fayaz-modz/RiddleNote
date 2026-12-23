import { invoke } from "@tauri-apps/api/core";
import type { PluginManifest, PluginModule } from "./types";

export interface DiscoveredPluginManifest {
  folderId: string;
  manifestJson: string;
  entryAbsPath: string;
}

interface DiskPluginManifestJson extends Omit<PluginManifest, "load"> {
  main?: string;
  styles?: string;
}

const injectedStyles = new Map<string, HTMLStyleElement>();

async function ensurePluginStyle(
  vaultPath: string,
  pluginId: string,
  styleFile: string
): Promise<void> {
  if (typeof document === "undefined") return;
  if (injectedStyles.has(pluginId)) return;
  try {
    const css = await invoke<string>("read_plugin_file", {
      vaultPath,
      pluginId,
      relFile: styleFile,
    });
    const el = document.createElement("style");
    el.dataset.rnPluginStyle = pluginId;
    el.textContent = css;
    document.head.appendChild(el);
    injectedStyles.set(pluginId, el);
  } catch {
    // Missing optional stylesheet is fine
  }
}

export function removePluginStyle(pluginId: string): void {
  const el = injectedStyles.get(pluginId);
  if (el) {
    el.remove();
    injectedStyles.delete(pluginId);
  }
}

export function buildManifestFromDiscovered(
  item: DiscoveredPluginManifest,
  vaultPath = ""
): PluginManifest | null {
  try {
    const parsed = JSON.parse(item.manifestJson) as DiskPluginManifestJson;
    if (!parsed?.id || !parsed?.name || !parsed?.version) return null;
    const entryFile = (parsed.main || "main.js").replace(/^[/\\]+/, "");
    const styleFile = (parsed.styles || "styles.css").replace(/^[/\\]+/, "");
    return {
      ...parsed,
      tier: parsed.tier ?? "community",
      activatesOn: Array.isArray(parsed.activatesOn) ? parsed.activatesOn : [],
      load: async () => {
        await ensurePluginStyle(vaultPath, item.folderId, styleFile);
        const code = await invoke<string>("read_plugin_file", {
          vaultPath,
          pluginId: item.folderId,
          relFile: entryFile,
        });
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
              removePluginStyle(item.folderId);
              await origDeactivate?.();
            },
          };
        } finally {
          URL.revokeObjectURL(blobUrl);
        }
      },
    };
  } catch {
    return null;
  }
}

/**
 * Discovers plugins under `.riddlenote/plugins/<id>/manifest.json` via Rust
 * without executing any plugin JS. `main.js` is read and imported lazily as
 * an ESM Blob URL only when one of the plugin's `activatesOn` triggers fires.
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
      const m = buildManifestFromDiscovered(item, vaultPath);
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
  const m = buildManifestFromDiscovered(item, vaultPath);
  if (!m) throw new Error("Imported plugin manifest is invalid.");
  return m;
}

export async function removePluginFolder(
  vaultPath: string,
  pluginId: string
): Promise<void> {
  removePluginStyle(pluginId);
  await invoke("remove_plugin_folder", { vaultPath, pluginId });
}
