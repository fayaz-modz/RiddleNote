import { readVaultFile, writeVaultFile } from "$lib/api/vault";
import { registerFileIcon } from "$lib/explorer/fileIcons";
import {
  loadPluginSettings,
  registerPluginSettings,
  savePluginSettings,
  unregisterPluginSettings,
} from "$lib/settings/pluginSettings";
import type { SettingsDeviceId } from "$lib/settings/layeredSettings";
import { hotkeyRegistry, normalizeHotkey } from "$lib/hotkeys/registry.svelte";
import { createPluginDbApi } from "./dbBridge";
import { CORE_PLUGINS } from "./corePlugins";
import { discoverDiskPlugins } from "./diskLoader";
import { pluginNav } from "./navigation";
import { dismissPluginNotification, pushPluginNotification } from "./notifications.svelte";
import { stopPluginSchedules, syncPluginSchedules } from "./scheduler";
import { createPluginCrdtApi, createPluginSyncApi } from "./syncBridge";
import type { PluginContext, PluginManifest, PluginModule } from "./types";

const ENABLED_FILE = ".riddlenote/plugins/enabled.json";
const DEFAULT_IDLE_UNLOAD_MS = 30_000;

interface LoadedRuntime {
  module: PluginModule;
  ctx: PluginContext;
  disposers: Array<() => void>;
  leases: number;
  idleTimer: ReturnType<typeof setTimeout> | null;
}

class PluginManager {
  manifests = $state<PluginManifest[]>([]);
  enabledMap = $state<Record<string, boolean>>({});
  loadedIds = $state<Record<string, boolean>>({});
  private manifestMap = new Map<string, PluginManifest>();
  private manifestIconDisposers = new Map<string, Array<() => void>>();
  private runtimes = new Map<string, LoadedRuntime>();
  private loadingPromises = new Map<string, Promise<PluginModule | null>>();
  private vaultPath = "";
  private device: SettingsDeviceId = "desktop";

  registerManifest(manifest: PluginManifest): void {
    this.manifestMap.set(manifest.id, manifest);
    this.manifests = [...this.manifestMap.values()];
    if (this.enabledMap[manifest.id] === undefined) {
      this.enabledMap = {
        ...this.enabledMap,
        [manifest.id]: manifest.defaultEnabled ?? true,
      };
    }
    this.syncManifestContributions(manifest);
    syncPluginSchedules();
  }

  private syncManifestContributions(manifest: PluginManifest): void {
    this.clearManifestContributions(manifest.id);
    if (!this.isEnabled(manifest.id)) return;
    const disposers: Array<() => void> = [];
    for (const fh of manifest.fileHandlers ?? []) {
      if (fh.icon) {
        disposers.push(registerFileIcon(fh.extensions, fh.icon));
      }
    }
    if (manifest.settingsPage) {
      registerPluginSettings({
        id: manifest.id,
        ...manifest.settingsPage,
      });
      disposers.push(() => unregisterPluginSettings(manifest.id));
    }
    this.manifestIconDisposers.set(manifest.id, disposers);
  }

  private clearManifestContributions(pluginId: string): void {
    const disposers = this.manifestIconDisposers.get(pluginId);
    if (!disposers) return;
    for (const fn of disposers) {
      try {
        fn();
      } catch {
        // Ignore cleanup failure
      }
    }
    this.manifestIconDisposers.delete(pluginId);
  }

  async initVault(vaultPath: string, device: SettingsDeviceId): Promise<void> {
    if (this.vaultPath && this.vaultPath !== vaultPath) {
      await this.unloadAll();
    }
    this.vaultPath = vaultPath;
    this.device = device;
    try {
      const raw = await readVaultFile(vaultPath, ENABLED_FILE);
      const parsed = JSON.parse(raw) as Record<string, boolean>;
      if (parsed && typeof parsed === "object") {
        const next: Record<string, boolean> = { ...this.enabledMap };
        for (const [id, enabled] of Object.entries(parsed)) {
          next[id] = Boolean(enabled);
        }
        this.enabledMap = next;
      }
    } catch {
      // Missing file: keep defaults
    }
    for (const manifest of this.manifestMap.values()) {
      this.syncManifestContributions(manifest);
    }
    for (const m of CORE_PLUGINS) {
      if (!this.manifestMap.has(m.id)) {
        this.manifestMap.set(m.id, m);
      }
    }
    const diskManifests = await discoverDiskPlugins(vaultPath);
    for (const m of diskManifests) {
      if (!this.manifestMap.has(m.id)) {
        this.manifestMap.set(m.id, m);
      }
    }
    this.manifests = [...this.manifestMap.values()];
    for (const manifest of this.manifestMap.values()) {
      this.syncManifestContributions(manifest);
    }
    syncPluginSchedules();
    for (const manifest of this.manifestMap.values()) {
      if (this.isEnabled(manifest.id) && manifest.activatesOn.includes("startup")) {
        void this.acquire(manifest.id);
      }
    }
  }

  isEnabled(pluginId: string): boolean {
    const manifest = this.manifestMap.get(pluginId);
    if (!manifest) return false;
    return this.enabledMap[pluginId] ?? manifest.defaultEnabled ?? true;
  }

  isLoaded(pluginId: string): boolean {
    return Boolean(this.loadedIds[pluginId]);
  }

  getEnabledManifests(): PluginManifest[] {
    return this.manifests.filter((m) => this.isEnabled(m.id));
  }

  getAllManifests(): PluginManifest[] {
    return this.manifests;
  }

  getManifest(pluginId: string): PluginManifest | undefined {
    return this.manifestMap.get(pluginId);
  }

  async unregisterPlugin(pluginId: string): Promise<void> {
    this.clearManifestContributions(pluginId);
    await this.forceUnload(pluginId);
    this.manifestMap.delete(pluginId);
    this.manifests = [...this.manifestMap.values()];
    syncPluginSchedules();
  }

  async setEnabled(pluginId: string, enabled: boolean): Promise<void> {
    const manifest = this.manifestMap.get(pluginId);
    if (!manifest) return;
    this.enabledMap = { ...this.enabledMap, [pluginId]: enabled };
    if (this.vaultPath) {
      try {
        await writeVaultFile(
          this.vaultPath,
          ENABLED_FILE,
          JSON.stringify(this.enabledMap, null, 2)
        );
      } catch {
        // Best effort persistence
      }
    }
    if (enabled) {
      this.syncManifestContributions(manifest);
      if (manifest.activatesOn.includes("startup")) {
        void this.acquire(pluginId);
      }
    } else {
      this.clearManifestContributions(pluginId);
      await this.forceUnload(pluginId);
    }
    syncPluginSchedules();
  }

  private buildContext(pluginId: string, disposers: Array<() => void>): PluginContext {
    const vp = this.vaultPath;
    const dev = this.device;
    return {
      id: pluginId,
      vaultPath: vp,
      settings: {
        load: () => loadPluginSettings(vp, pluginId, dev),
        save: (partial) => savePluginSettings(vp, pluginId, dev, partial),
      },
      registerDisposer: (fn) => {
        disposers.push(fn);
      },
      sync: createPluginSyncApi(pluginId),
      crdt: createPluginCrdtApi(),
      db: createPluginDbApi(vp, pluginId),
      notify: {
        info: (message, opts) => pushPluginNotification(pluginId, message, { ...opts, kind: "info" }),
        success: (message, opts) => pushPluginNotification(pluginId, message, { ...opts, kind: "success" }),
        warning: (message, opts) => pushPluginNotification(pluginId, message, { ...opts, kind: "warning" }),
        error: (message, opts) => pushPluginNotification(pluginId, message, { ...opts, kind: "error" }),
        dismiss: (id) => dismissPluginNotification(id),
      },
      nav: pluginNav,
      hotkeys: {
        register: (def) => {
          const id = `plugin:${pluginId}:${def.id}`;
          const manifest = this.manifestMap.get(pluginId);
          const resolvedScope =
            def.scope === "self" ? (`plugin:${pluginId}` as const) : (def.scope ?? "global");
          const unreg = hotkeyRegistry.registerPlugin({
            id,
            label: def.label,
            category: def.category ?? `Plugin: ${manifest?.name ?? pluginId}`,
            source: "plugin",
            scope: resolvedScope,
            defaultHotkey: normalizeHotkey(def.defaultHotkey) || undefined,
            pluginId,
            pluginName: manifest?.name ?? pluginId,
            keywords: def.keywords,
            allowInInputs: def.allowInInputs,
            run: def.run,
          });
          disposers.push(unreg);
          return unreg;
        },
        list: () =>
          hotkeyRegistry.resolved
            .filter((entry) => entry.pluginId === pluginId)
            .map((entry) => ({
              id: entry.id.slice(`plugin:${pluginId}:`.length),
              label: entry.label,
              scope: entry.scope,
              hotkey: entry.hotkey,
              defaultHotkey: entry.defaultHotkey,
              conflict: entry.conflicts.length > 0,
              overrides: entry.overrides.map((o) => o.label),
            })),
      },
    };
  }

  /** Lazy-loads a plugin and increments its lease count. Returns release() function. */
  async acquire(pluginId: string): Promise<{ module: PluginModule; ctx: PluginContext; release: () => void } | null> {
    if (!this.isEnabled(pluginId)) return null;
    const existing = this.runtimes.get(pluginId);
    if (existing) {
      if (existing.idleTimer) {
        clearTimeout(existing.idleTimer);
        existing.idleTimer = null;
      }
      existing.leases += 1;
      return {
        module: existing.module,
        ctx: existing.ctx,
        release: () => this.release(pluginId),
      };
    }

    const manifest = this.manifestMap.get(pluginId);
    if (!manifest) return null;

    let pending = this.loadingPromises.get(pluginId);
    if (!pending) {
      pending = (async () => {
        try {
          const mod = await manifest.load();
          if (!this.isEnabled(pluginId)) return null;
          const disposers: Array<() => void> = [];
          const ctx = this.buildContext(pluginId, disposers);
          await mod.activate?.(ctx);
          const rt: LoadedRuntime = {
            module: mod,
            ctx,
            disposers,
            leases: 0,
            idleTimer: null,
          };
          this.runtimes.set(pluginId, rt);
          this.loadedIds = { ...this.loadedIds, [pluginId]: true };
          return mod;
        } catch (err) {
          console.warn(`[rn] failed to load plugin "${pluginId}"`, err);
          return null;
        } finally {
          this.loadingPromises.delete(pluginId);
        }
      })();
      this.loadingPromises.set(pluginId, pending);
    }

    const mod = await pending;
    if (!mod) return null;
    const rt = this.runtimes.get(pluginId);
    if (!rt) return null;
    if (rt.idleTimer) {
      clearTimeout(rt.idleTimer);
      rt.idleTimer = null;
    }
    rt.leases += 1;
    return {
      module: rt.module,
      ctx: rt.ctx,
      release: () => this.release(pluginId),
    };
  }

  /** Decrements a plugin's lease count; unloads after optional idle grace period when it hits 0. */
  release(pluginId: string, immediate = false): void {
    const rt = this.runtimes.get(pluginId);
    if (!rt) return;
    rt.leases = Math.max(0, rt.leases - 1);
    if (rt.leases > 0) return;

    const manifest = this.manifestMap.get(pluginId);
    const delay = immediate ? 0 : (manifest?.idleUnloadMs ?? DEFAULT_IDLE_UNLOAD_MS);
    if (delay <= 0) {
      void this.forceUnload(pluginId);
      return;
    }
    if (rt.idleTimer) clearTimeout(rt.idleTimer);
    rt.idleTimer = setTimeout(() => {
      const current = this.runtimes.get(pluginId);
      if (current && current.leases === 0) {
        void this.forceUnload(pluginId);
      }
    }, delay);
  }

  async forceUnload(pluginId: string): Promise<void> {
    const rt = this.runtimes.get(pluginId);
    if (!rt) return;
    if (rt.idleTimer) {
      clearTimeout(rt.idleTimer);
      rt.idleTimer = null;
    }
    this.runtimes.delete(pluginId);
    hotkeyRegistry.clearPluginRuntime(pluginId);
    const nextLoaded = { ...this.loadedIds };
    delete nextLoaded[pluginId];
    this.loadedIds = nextLoaded;

    for (const fn of rt.disposers.splice(0)) {
      try {
        fn();
      } catch {
        // Isolate broken disposer
      }
    }
    try {
      await rt.module.deactivate?.();
    } catch (err) {
      console.warn(`[rn] error deactivating plugin "${pluginId}"`, err);
    }
  }

  async unloadAll(): Promise<void> {
    stopPluginSchedules();
    const ids = [...this.runtimes.keys()];
    await Promise.all(ids.map((id) => this.forceUnload(id)));
  }
}

export const pluginManager = new PluginManager();
