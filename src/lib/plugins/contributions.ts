import type { EditorMenuContext } from "$lib/editor/contextMenu";
import { pluginManager } from "./manager.svelte";
import type {
  PluginCommandManifest,
  PluginEditorMenuManifest,
  PluginExplorerMenuManifest,
  PluginFileHandlerManifest,
  PluginManifest,
  PluginSearchProviderManifest,
  PluginSearchResult,
  PluginSidebarMenuManifest,
  PluginSlashManifest,
  PluginViewManifest,
} from "./types";

function normExt(ext: string): string {
  return ext.trim().replace(/^\./, "").toLowerCase();
}

export interface PluginCommandEntry extends PluginCommandManifest {
  pluginId: string;
  pluginName: string;
}

export interface PluginViewEntry extends PluginViewManifest {
  pluginId: string;
  pluginName: string;
}

export interface PluginSlashEntry extends PluginSlashManifest {
  pluginId: string;
}

export interface PluginExplorerMenuEntry extends PluginExplorerMenuManifest {
  pluginId: string;
}

export interface PluginEditorMenuEntry extends PluginEditorMenuManifest {
  pluginId: string;
}

export interface PluginSidebarMenuEntry extends PluginSidebarMenuManifest {
  pluginId: string;
}

export interface PluginSearchProviderEntry extends PluginSearchProviderManifest {
  pluginId: string;
  pluginName: string;
}

export interface PluginSearchResultEntry extends PluginSearchResult {
  pluginId: string;
  pluginName: string;
  providerId: string;
}

export function getPluginCommands(): PluginCommandEntry[] {
  const out: PluginCommandEntry[] = [];
  for (const m of pluginManager.getEnabledManifests()) {
    for (const cmd of m.commands ?? []) {
      out.push({ ...cmd, pluginId: m.id, pluginName: m.name });
    }
  }
  return out;
}

export function getPluginViews(): PluginViewEntry[] {
  const out: PluginViewEntry[] = [];
  for (const m of pluginManager.getEnabledManifests()) {
    for (const v of m.views ?? []) {
      out.push({ ...v, pluginId: m.id, pluginName: m.name });
    }
  }
  return out;
}

export function findPluginView(
  pluginId: string,
  viewId: string
): PluginViewEntry | null {
  for (const m of pluginManager.getEnabledManifests()) {
    if (m.id !== pluginId) continue;
    const found = (m.views ?? []).find((v) => v.id === viewId);
    if (found) return { ...found, pluginId: m.id, pluginName: m.name };
  }
  return null;
}

export function getPluginSlashCommands(): PluginSlashEntry[] {
  const out: PluginSlashEntry[] = [];
  for (const m of pluginManager.getEnabledManifests()) {
    for (const s of m.slashCommands ?? []) {
      out.push({ ...s, pluginId: m.id });
    }
  }
  return out;
}

export function getPluginExplorerMenus(
  target: "file" | "folder" | "empty",
  ext = ""
): PluginExplorerMenuEntry[] {
  const cleanExt = normExt(ext);
  const out: PluginExplorerMenuEntry[] = [];
  for (const m of pluginManager.getEnabledManifests()) {
    for (const item of m.explorerMenus ?? []) {
      if (item.target !== "both" && item.target !== target) continue;
      if (item.extensions && item.extensions.length > 0 && target === "file") {
        const matches = item.extensions.map(normExt).includes(cleanExt);
        if (!matches) continue;
      }
      out.push({ ...item, pluginId: m.id });
    }
  }
  return out;
}

export function findPluginForExtension(
  ext: string
): { manifest: PluginManifest; handler: PluginFileHandlerManifest } | null {
  const cleanExt = normExt(ext);
  if (!cleanExt) return null;
  for (const m of pluginManager.getEnabledManifests()) {
    for (const fh of m.fileHandlers ?? []) {
      if (fh.extensions.map(normExt).includes(cleanExt)) {
        return { manifest: m, handler: fh };
      }
    }
  }
  return null;
}

export function findAnyPluginForExtension(
  ext: string
): { manifest: PluginManifest; handler: PluginFileHandlerManifest; enabled: boolean } | null {
  const cleanExt = normExt(ext);
  if (!cleanExt) return null;
  const enabled = findPluginForExtension(cleanExt);
  if (enabled) return { ...enabled, enabled: true };
  for (const m of pluginManager.getAllManifests()) {
    for (const fh of m.fileHandlers ?? []) {
      if (fh.extensions.map(normExt).includes(cleanExt)) {
        return { manifest: m, handler: fh, enabled: false };
      }
    }
  }
  return null;
}

export const BUILTIN_TEXT_EXTENSIONS = new Set([
  "md",
  "markdown",
  "txt",
  "html",
  "htm",
  "svg",
  "css",
  "js",
  "ts",
  "json",
  "csv",
  "yaml",
  "yml",
  "toml",
  "xml",
  "sql",
]);

export const BUILTIN_MEDIA_EXTENSIONS = new Set([
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "avif",
  "bmp",
  "ico",
  "mp4",
  "webm",
  "mov",
  "m4v",
  "ogv",
  "mp3",
  "wav",
  "ogg",
  "m4a",
  "flac",
  "aac",
]);

export type FileSupportInfo =
  | { kind: "database" }
  | { kind: "pdf" }
  | { kind: "media" }
  | { kind: "text" }
  | { kind: "plugin"; manifest: PluginManifest; handler: PluginFileHandlerManifest }
  | { kind: "plugin-disabled"; manifest: PluginManifest; handler: PluginFileHandlerManifest }
  | { kind: "unsupported"; ext: string };

export function classifyFileSupport(relPath: string): FileSupportInfo {
  const clean = relPath.split("#")[0].split("/").pop() ?? relPath;
  const dotIdx = clean.lastIndexOf(".");
  const ext = dotIdx > 0 ? clean.slice(dotIdx + 1).toLowerCase() : "";
  if (ext === "rdb") return { kind: "database" };
  if (ext === "pdf") return { kind: "pdf" };
  if (BUILTIN_MEDIA_EXTENSIONS.has(ext)) return { kind: "media" };
  const pluginMatch = ext ? findAnyPluginForExtension(ext) : null;
  if (pluginMatch) {
    if (pluginMatch.enabled) {
      return { kind: "plugin", manifest: pluginMatch.manifest, handler: pluginMatch.handler };
    }
    return {
      kind: "plugin-disabled",
      manifest: pluginMatch.manifest,
      handler: pluginMatch.handler,
    };
  }
  if (!ext || BUILTIN_TEXT_EXTENSIONS.has(ext)) return { kind: "text" };
  return { kind: "unsupported", ext };
}

export function findPluginForCodeBlock(lang: string): PluginManifest | null {
  const clean = lang.trim().toLowerCase();
  if (!clean) return null;
  for (const m of pluginManager.getEnabledManifests()) {
    if ((m.codeBlocks ?? []).some((b) => b.trim().toLowerCase() === clean)) {
      return m;
    }
  }
  return null;
}

export async function runPluginCommand(pluginId: string, commandId: string): Promise<void> {
  const lease = await pluginManager.acquire(pluginId);
  if (!lease) return;
  try {
    await lease.module.onCommand?.(commandId, lease.ctx);
  } finally {
    lease.release();
  }
}

export function getPluginEditorMenus(hasSelection: boolean): PluginEditorMenuEntry[] {
  const out: PluginEditorMenuEntry[] = [];
  for (const m of pluginManager.getEnabledManifests()) {
    for (const item of m.editorMenus ?? []) {
      const when = item.when ?? "always";
      if (when === "selection" && !hasSelection) continue;
      if (when === "no-selection" && hasSelection) continue;
      out.push({ ...item, pluginId: m.id });
    }
  }
  return out;
}

export function getPluginSidebarMenus(
  placement: "left-sidebar" | "right-sidebar"
): PluginSidebarMenuEntry[] {
  const out: PluginSidebarMenuEntry[] = [];
  for (const m of pluginManager.getEnabledManifests()) {
    for (const item of m.sidebarMenus ?? []) {
      if (item.placement === "both" || item.placement === placement) {
        out.push({ ...item, pluginId: m.id });
      }
    }
  }
  return out;
}

export async function runPluginEditorMenu(
  pluginId: string,
  menuId: string,
  menuCtx: EditorMenuContext
): Promise<void> {
  const lease = await pluginManager.acquire(pluginId);
  if (!lease) return;
  try {
    await lease.module.onEditorMenu?.(menuId, menuCtx, lease.ctx);
  } finally {
    lease.release();
  }
}

export async function runPluginSidebarMenu(
  pluginId: string,
  menuId: string,
  payload: { placement: "left-sidebar" | "right-sidebar"; target?: string }
): Promise<void> {
  const lease = await pluginManager.acquire(pluginId);
  if (!lease) return;
  try {
    await lease.module.onSidebarMenu?.(menuId, payload, lease.ctx);
  } finally {
    lease.release();
  }
}

export function getPluginSearchProviders(): PluginSearchProviderEntry[] {
  const out: PluginSearchProviderEntry[] = [];
  for (const m of pluginManager.getEnabledManifests()) {
    for (const p of m.searchProviders ?? []) {
      out.push({ ...p, pluginId: m.id, pluginName: m.name });
    }
  }
  return out;
}

export function matchPluginSearchProviders(rawQuery: string): {
  exclusive: boolean;
  matches: Array<{ entry: PluginSearchProviderEntry; query: string }>;
} {
  const q = rawQuery.trimStart();
  const providers = getPluginSearchProviders();
  const prefixed: Array<{ entry: PluginSearchProviderEntry; query: string }> = [];
  const globalMatches: Array<{ entry: PluginSearchProviderEntry; query: string }> = [];

  for (const entry of providers) {
    if (entry.prefix) {
      if (q.startsWith(entry.prefix)) {
        const rest = q.slice(entry.prefix.length).trimStart();
        const minChars = entry.minChars ?? 0;
        if (rest.length >= minChars) {
          prefixed.push({ entry, query: rest });
        }
      }
    } else if (q.length >= (entry.minChars ?? 1)) {
      globalMatches.push({ entry, query: q });
    }
  }

  if (prefixed.length > 0) {
    return {
      exclusive: prefixed.some((m) => m.entry.exclusive),
      matches: prefixed,
    };
  }
  return { exclusive: false, matches: globalMatches };
}

export async function runPluginSearchSelect(
  entry: PluginSearchResultEntry
): Promise<void> {
  if (entry.onSelect) {
    await entry.onSelect();
    return;
  }
  const lease = await pluginManager.acquire(entry.pluginId);
  if (!lease) return;
  try {
    await lease.module.onSearchSelect?.(entry, entry.providerId, lease.ctx);
  } finally {
    lease.release();
  }
}
