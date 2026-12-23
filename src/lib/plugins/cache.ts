import { readVaultFile, writeVaultFile } from "$lib/api/vault";
import type { CachedRenderOutput } from "./types";

interface CacheEntry {
  output: CachedRenderOutput;
  touchedAt: number;
}

const MAX_MEMORY_ENTRIES = 128;
const memoryCache = new Map<string, CacheEntry>();

function safeSegment(raw: string): string {
  return raw.replace(/[^a-zA-Z0-9._-]/g, "_").slice(0, 80);
}

export function hashContent(input: string): string {
  let h1 = 0x811c9dc5;
  for (let i = 0; i < input.length; i += 1) {
    h1 ^= input.charCodeAt(i);
    h1 = Math.imul(h1, 0x01000193);
  }
  return (h1 >>> 0).toString(16).padStart(8, "0");
}

const CACHE_VERSION = "v2";

function makeKey(
  pluginId: string,
  kind: "embed" | "block",
  target: string,
  contentHash: string,
  theme: "light" | "dark"
): string {
  return `${CACHE_VERSION}|${pluginId}|${kind}|${target}|${contentHash}|${theme}`;
}

function diskPathFor(
  pluginId: string,
  kind: "embed" | "block",
  contentHash: string,
  theme: "light" | "dark"
): string {
  return `.riddlenote/plugins/${safeSegment(pluginId)}/cache/${CACHE_VERSION}-${kind}-${safeSegment(contentHash)}-${theme}.json`;
}

function pruneMemory() {
  if (memoryCache.size <= MAX_MEMORY_ENTRIES) return;
  const oldest = [...memoryCache.entries()].sort((a, b) => a[1].touchedAt - b[1].touchedAt);
  const removeCount = memoryCache.size - MAX_MEMORY_ENTRIES;
  for (let i = 0; i < removeCount; i += 1) {
    memoryCache.delete(oldest[i][0]);
  }
}

export async function getCachedRender(opts: {
  vaultPath?: string;
  pluginId: string;
  kind: "embed" | "block";
  target: string;
  contentHash: string;
  theme: "light" | "dark";
}): Promise<CachedRenderOutput | null> {
  const key = makeKey(opts.pluginId, opts.kind, opts.target, opts.contentHash, opts.theme);
  const mem = memoryCache.get(key);
  if (mem) {
    mem.touchedAt = Date.now();
    return mem.output;
  }
  if (!opts.vaultPath) return null;
  try {
    const raw = await readVaultFile(
      opts.vaultPath,
      diskPathFor(opts.pluginId, opts.kind, opts.contentHash, opts.theme)
    );
    const parsed = JSON.parse(raw) as CachedRenderOutput;
    if (parsed && typeof parsed.content === "string" && parsed.kind) {
      memoryCache.set(key, { output: parsed, touchedAt: Date.now() });
      pruneMemory();
      return parsed;
    }
  } catch {
    // Cache miss
  }
  return null;
}

export async function setCachedRender(opts: {
  vaultPath?: string;
  pluginId: string;
  kind: "embed" | "block";
  target: string;
  contentHash: string;
  theme: "light" | "dark";
  output: CachedRenderOutput;
}): Promise<void> {
  const key = makeKey(opts.pluginId, opts.kind, opts.target, opts.contentHash, opts.theme);
  memoryCache.set(key, { output: opts.output, touchedAt: Date.now() });
  pruneMemory();
  if (!opts.vaultPath) return;
  try {
    await writeVaultFile(
      opts.vaultPath,
      diskPathFor(opts.pluginId, opts.kind, opts.contentHash, opts.theme),
      JSON.stringify(opts.output)
    );
  } catch {
    // Disk cache write is best-effort
  }
}

export function invalidatePluginCache(pluginId: string, target?: string): void {
  const prefix = `${CACHE_VERSION}|${pluginId}|`;
  for (const key of memoryCache.keys()) {
    if (!key.startsWith(prefix)) continue;
    if (!target || key.includes(`|${target}|`)) {
      memoryCache.delete(key);
    }
  }
}
