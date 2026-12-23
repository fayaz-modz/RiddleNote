import type { Component } from "svelte";
import type { EditorView } from "@codemirror/view";
import type { EditorMenuContext, EditorMenuItem } from "$lib/editor/contextMenu";
import type { FileIconSpec } from "$lib/explorer/fileIcons";
import type { PluginSettingsRegistration, PluginSettingsStorage } from "$lib/settings/pluginSettings";
import type { PeerStatus, ShareEntry, VaultEntry } from "$lib/types";
import type { Awareness } from "y-protocols/awareness";
import type * as Y from "yjs";

export type PluginActivationTrigger =
  | `file:${string}`
  | `embed:${string}`
  | `codeblock:${string}`
  | `command:${string}`
  | `view:${string}`
  | `search:${string}`
  | `slash:${string}`
  | "menu:explorer"
  | "menu:editor"
  | "menu:sidebar"
  | `event:${string}`
  | `schedule:${string}`
  | "settings"
  | "startup";

export type PluginEventName =
  | "file:created"
  | "file:deleted"
  | "file:renamed"
  | "file:modified"
  | "property:changed"
  | "note:opened"
  | "sync:conflict";

export interface PluginEditorMenuManifest {
  id: string;
  label: string;
  when?: "selection" | "no-selection" | "always";
  section?: string;
}

export interface PluginSidebarMenuManifest {
  id: string;
  label: string;
  placement: "left-sidebar" | "right-sidebar" | "both";
}

export interface PluginScheduleManifest {
  id: string;
  intervalMs?: number;
  cron?: string;
  runOnWake?: boolean;
}

export interface PluginSearchProviderManifest {
  id: string;
  label: string;
  prefix?: string;
  placeholder?: string;
  exclusive?: boolean;
  minChars?: number;
}

export interface PluginSearchResult {
  id: string;
  title: string;
  subtitle?: string;
  group?: string;
  shortcut?: string;
  keywords?: string;
  data?: unknown;
  onSelect?: () => void | Promise<void>;
}

export interface PluginNotifyApi {
  info: (message: string, opts?: { title?: string; durationMs?: number; actionLabel?: string; onAction?: () => void }) => string;
  success: (message: string, opts?: { title?: string; durationMs?: number; actionLabel?: string; onAction?: () => void }) => string;
  warning: (message: string, opts?: { title?: string; durationMs?: number; actionLabel?: string; onAction?: () => void }) => string;
  error: (message: string, opts?: { title?: string; durationMs?: number; actionLabel?: string; onAction?: () => void }) => string;
  dismiss: (id: string) => void;
}

export interface PluginNavApi {
  openNote: (relPath: string) => void;
  openPluginView: (pluginId: string, viewId: string) => void;
  openSettings: (sectionId?: string) => void;
  openPluginSettings: (pluginId: string) => void;
}

export type PluginCrdtMode = "text" | "json" | "custom" | "none";

export interface PluginExplorerMenuContribution {
  id: string;
  label: string;
  target: "file" | "folder" | "empty" | "both";
  extensions?: string[];
  section?: "new" | "actions";
  onSelect: (ctx: {
    vaultPath: string;
    entry?: VaultEntry;
    targetDir: string;
    openFile: (relPath: string) => void;
    refreshTree: () => Promise<void>;
  }) => void | Promise<void>;
}

export interface PluginExplorerMenuManifest {
  id: string;
  label: string;
  target: "file" | "folder" | "empty" | "both";
  extensions?: string[];
  section?: "new" | "actions";
}

export type PluginHotkeyScope = "global" | "editor" | "self" | `plugin:${string}`;

export interface PluginCommandManifest {
  id: string;
  label: string;
  shortcut?: string;
  category?: string;
  scope?: PluginHotkeyScope;
  keywords?: string;
}

export interface PluginHotkeyRegistration {
  id: string;
  label: string;
  defaultHotkey?: string;
  category?: string;
  scope?: PluginHotkeyScope;
  keywords?: string;
  allowInInputs?: boolean;
  run: () => void | boolean | Promise<void>;
}

export interface PluginHotkeysApi {
  register: (def: PluginHotkeyRegistration) => () => void;
  list: () => Array<{
    id: string;
    label: string;
    scope: string;
    hotkey: string;
    defaultHotkey?: string;
    conflict: boolean;
    overrides: string[];
  }>;
}

export type PluginViewPlacement = "main-tab" | "right-sidebar" | "left-ribbon" | "command";

export interface PluginViewManifest {
  id: string;
  title: string;
  icon?: FileIconSpec;
  placement?: PluginViewPlacement;
  shortcut?: string;
  keywords?: string;
  singleton?: boolean;
}

export interface PluginViewContext {
  viewId: string;
  vaultPath: string;
  theme: "light" | "dark";
  plugin: PluginContext;
  openFile: (relPath: string) => void;
  setTitle?: (title: string) => void;
  onThemeChange: (cb: (theme: "light" | "dark") => void) => () => void;
}

export interface PluginSlashManifest {
  label: string;
  detail?: string;
  inline?: boolean;
  template?: string;
}

export interface PluginFileHandlerManifest {
  extensions: string[];
  label: string;
  icon?: FileIconSpec;
  crdtMode?: PluginCrdtMode;
  createExtension?: string;
  createDefaultName?: string;
  hideMarkdownToggle?: boolean;
  showCollabStack?: boolean;
}

export interface CachedRenderOutput {
  kind: "html" | "svg" | "image";
  content: string;
  mime?: string;
  allowJs?: boolean;
}

export interface EmbedRenderContext {
  vaultPath: string;
  relPath: string;
  rawText?: string;
  contentHash: string;
  theme: "light" | "dark";
  settings: Record<string, unknown>;
}

export interface CodeBlockContext {
  name: string;
  rawBody: string;
  relPath: string;
  vaultPath: string;
  contentHash: string;
  theme: "light" | "dark";
  allowInlineJs: boolean;
  settings: Record<string, unknown>;
  updateBody?: (nextBody: string) => void;
  signal?: AbortSignal;
}

export interface PluginCrdtSession {
  shareId: string;
  shareRel: string;
  ydoc: Y.Doc;
  awareness: Awareness;
  mode: PluginCrdtMode;
  sendUpdate: (update: Uint8Array) => void;
  sendAwareness: (update: Uint8Array) => void;
  sendPreview?: (patch: unknown | null) => void;
  onPreview?: (handler: (clientId: number, patch: unknown | null) => void) => () => void;
  ackDiskSaved?: (content: string) => void;
  onError?: (handler: (err: unknown) => void) => () => void;
  onReconnect?: (handler: () => void) => () => void;
  stop: () => void;
}

export interface PluginSyncApi {
  getShareForPath: (relPath: string) => ShareEntry | null;
  getPeers: (shareId: string) => PeerStatus[];
  broadcast: (shareId: string, channel: string, payload: unknown) => Promise<void>;
  onMessage: (channel: string, handler: (payload: unknown, senderId: string) => void) => () => void;
}

export interface PluginCrdtApi {
  openSession: (opts: {
    vaultPath: string;
    relPath: string;
    seedContent?: string;
    mode: PluginCrdtMode;
    localNodeId: string;
    deviceName: string;
  }) => Promise<PluginCrdtSession | null>;
}

export interface PluginDbQueryResult {
  columns: string[];
  rows: unknown[][];
  truncated: boolean;
}

export interface PluginDbExecResult {
  changes: number;
  lastInsertRowid: number;
}

export interface PluginDbApi {
  shared: (relPath: string) => {
    query: (sql: string, params?: unknown[]) => Promise<PluginDbQueryResult>;
    exec: (sql: string, params?: unknown[]) => Promise<PluginDbExecResult>;
  };
  local: (name?: string) => {
    query: (sql: string, params?: unknown[]) => Promise<PluginDbQueryResult>;
    exec: (sql: string, params?: unknown[]) => Promise<PluginDbExecResult>;
    batch: (sql: string) => Promise<void>;
  };
}

export interface PluginContext {
  id: string;
  vaultPath: string;
  settings: PluginSettingsStorage;
  registerDisposer: (fn: () => void) => void;
  sync: PluginSyncApi;
  crdt: PluginCrdtApi;
  db: PluginDbApi;
  notify: PluginNotifyApi;
  nav: PluginNavApi;
  hotkeys: PluginHotkeysApi;
}

export interface PluginManifest {
  id: string;
  name: string;
  version: string;
  description?: string;
  author?: string;
  tier?: "core" | "community";
  defaultEnabled?: boolean;
  activatesOn: PluginActivationTrigger[];
  idleUnloadMs?: number;
  commands?: PluginCommandManifest[];
  views?: PluginViewManifest[];
  slashCommands?: PluginSlashManifest[];
  explorerMenus?: PluginExplorerMenuManifest[];
  editorMenus?: PluginEditorMenuManifest[];
  sidebarMenus?: PluginSidebarMenuManifest[];
  events?: PluginEventName[];
  schedules?: PluginScheduleManifest[];
  searchProviders?: PluginSearchProviderManifest[];
  hasSettings?: boolean;
  styles?: string;
  fileHandlers?: PluginFileHandlerManifest[];
  codeBlocks?: string[];
  settingsPage?: Omit<PluginSettingsRegistration, "id" | "component">;
  load: () => Promise<PluginModule>;
}

export interface PluginModule {
  activate?: (ctx: PluginContext) => void | Promise<void>;
  deactivate?: () => void | Promise<void>;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  editorComponent?: Component<any>;
  editorWebComponent?: string;
  viewWebComponent?: string;
  mountView?: (
    container: HTMLElement,
    ctx: PluginViewContext
  ) => (() => void) | void | Promise<(() => void) | void>;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  settingsComponent?: Component<any>;
  mountSettings?: (
    container: HTMLElement,
    ctx: PluginContext
  ) => (() => void) | void | Promise<(() => void) | void>;
  createEmptyContent?: (ext: string) => string;
  renderEmbed?: (ctx: EmbedRenderContext) => Promise<CachedRenderOutput>;
  renderCodeBlock?: (ctx: CodeBlockContext) => Promise<CachedRenderOutput>;
  mountCodeBlock?: (el: HTMLElement, ctx: CodeBlockContext) => () => void;
  onCommand?: (commandId: string, ctx: PluginContext) => void | Promise<void>;
  onSlash?: (label: string, view: EditorView, from: number, to: number, ctx: PluginContext) => void | Promise<void>;
  onExplorerMenu?: (
    menuId: string,
    payload: {
      vaultPath: string;
      entry?: VaultEntry;
      targetDir: string;
      openFile: (relPath: string) => void;
      refreshTree: () => Promise<void>;
    },
    ctx: PluginContext
  ) => void | Promise<void>;
  onEditorMenu?: (menuId: string, menuCtx: EditorMenuContext, ctx: PluginContext) => void | Promise<void>;
  onSidebarMenu?: (
    menuId: string,
    payload: { placement: "left-sidebar" | "right-sidebar"; target?: string },
    ctx: PluginContext
  ) => void | Promise<void>;
  onEvent?: (event: PluginEventName, payload: unknown, ctx: PluginContext) => void | Promise<void>;
  onSchedule?: (jobId: string, ctx: PluginContext) => void | Promise<void>;
  search?: (
    query: string,
    providerId: string,
    ctx: PluginContext,
    signal?: AbortSignal
  ) => Promise<PluginSearchResult[]> | PluginSearchResult[];
  onSearchSelect?: (
    result: PluginSearchResult,
    providerId: string,
    ctx: PluginContext
  ) => void | Promise<void>;
  editorMenuItems?: (ctx: {
    view: EditorView;
    vaultPath: string;
    relPath: string;
    hasSelection: boolean;
  }) => EditorMenuItem[];
  onConflict?: (
    localBytes: Uint8Array,
    remoteBytes: Uint8Array,
    ctx: { relPath: string; ydoc?: Y.Doc }
  ) => Promise<{ action: "merged"; bytes: Uint8Array } | { action: "copy-conflict" }>;
}
