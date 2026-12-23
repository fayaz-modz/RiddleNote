export interface PluginSettingsStorage {
  load: () => Promise<Record<string, unknown>>;
  save: (partial: Record<string, unknown>) => Promise<void>;
}

export interface PluginNotifyApi {
  info: (msg: string) => string;
  success: (msg: string) => string;
  warning: (msg: string) => string;
  error: (msg: string) => string;
  dismiss: (id: string) => void;
}

export interface PluginNavApi {
  openNote: (relPath: string) => void;
  openPluginView: (pluginId: string, viewId: string) => void;
  openSettings: (sectionId?: string) => void;
  openPluginSettings: (pluginId: string) => void;
}

export interface PluginContext {
  id: string;
  vaultPath: string;
  settings: PluginSettingsStorage;
  registerDisposer: (fn: () => void) => void;
  sync: {
    getShareForPath: (relPath: string) => { id: string } | null;
    getPeers: (shareId: string) => Array<{ nodeId: string; name?: string }>;
    broadcast: (shareId: string, channel: string, payload: unknown) => Promise<void>;
    onMessage: (channel: string, handler: (payload: unknown, senderId: string) => void) => () => void;
  };
  crdt: {
    openSession: (opts: {
      vaultPath: string;
      relPath: string;
      seedContent?: string;
      mode: "text" | "json" | "custom" | "none";
      localNodeId: string;
      deviceName: string;
    }) => Promise<{
      shareId: string;
      shareRel: string;
      ydoc: {
        getMap: (name: string) => {
          get: (k: string) => unknown;
          set: (k: string, v: unknown) => void;
          values: () => IterableIterator<unknown>;
          observe: (fn: () => void) => void;
          unobserve: (fn: () => void) => void;
        };
        on: (ev: string, fn: (update: Uint8Array, origin: unknown) => void) => void;
        off: (ev: string, fn: (update: Uint8Array, origin: unknown) => void) => void;
      };
      awareness: {
        setLocalStateField: (field: string, value: unknown) => void;
        getStates: () => Map<number, Record<string, unknown>>;
        on: (ev: string, fn: () => void) => void;
        off: (ev: string, fn: () => void) => void;
      };
      sendUpdate: (update: Uint8Array) => void;
      sendAwareness: (update: Uint8Array) => void;
      sendPreview?: (patch: unknown | null) => void;
      onPreview?: (handler: (clientId: number, patch: unknown | null) => void) => () => void;
      ackDiskSaved?: (content: string) => void;
      onError?: (handler: (err: unknown) => void) => () => void;
      onReconnect?: (handler: () => void) => () => void;
      stop: () => void;
    } | null>;
  };
  notify: PluginNotifyApi;
  nav: PluginNavApi;
}

export interface EditorHostContext {
  vaultPath: string;
  relPath: string;
  content: string;
  theme: "light" | "dark";
  plugin: PluginContext;
  onChange: (next: string) => void;
  onSave: () => void;
}

export interface ViewHostContext {
  viewId: string;
  vaultPath: string;
  theme: "light" | "dark";
  plugin: PluginContext;
  openFile: (relPath: string) => void;
  onThemeChange: (cb: (theme: "light" | "dark") => void) => () => void;
}

export interface ExcalidrawSettings {
  gridModeEnabled: boolean;
  zenModeEnabled: boolean;
  autoSaveDelayMs: number;
}

export const DEFAULT_SETTINGS: ExcalidrawSettings = {
  gridModeEnabled: false,
  zenModeEnabled: false,
  autoSaveDelayMs: 600,
};

export function readSettings(raw: Record<string, unknown>): ExcalidrawSettings {
  return {
    gridModeEnabled: Boolean(raw.gridModeEnabled),
    zenModeEnabled: Boolean(raw.zenModeEnabled),
    autoSaveDelayMs:
      typeof raw.autoSaveDelayMs === "number" && raw.autoSaveDelayMs >= 100
        ? raw.autoSaveDelayMs
        : DEFAULT_SETTINGS.autoSaveDelayMs,
  };
}
