import { readVaultFile } from "$lib/api/vault";
import type { VaultEntry } from "$lib/types";
import { riddleEventBus } from "./riddleEvents";
import {
  displayLinkTarget,
  noteLabel,
  parseFile,
  resolveLink,
  type FileMeta,
  type LinkRef,
} from "./links";

export interface TagTreeNode {
  name: string;
  fullPath: string;
  directNotes: string[];
  totalCount: number;
  children: TagTreeNode[];
}

export interface TagGroup {
  tag: string;
  notes: string[];
}

export interface PropertyGroup {
  key: string;
  values: Array<{ value: string; notes: string[] }>;
}

const TEXT_EXTS = new Set(["md", "markdown", "txt"]);

/** Live-buffer change notifications (debounced by callers), so preview
 *  surfaces (embeds, NotePreview) can re-render when a note is edited in
 *  another pane without being reopened. */
const contentChangeListeners = new Set<(relPath: string) => void>();

export function subscribeVaultContentChanges(
  fn: (relPath: string) => void
): () => void {
  contentChangeListeners.add(fn);
  return () => {
    contentChangeListeners.delete(fn);
  };
}

/** The currently mounted workspace's index (single active vault at a time),
 *  for non-Svelte consumers (embed hydration) to read live buffer overrides. */
let activeIndex: VaultIndex | null = null;

export function setActiveVaultIndex(index: VaultIndex | null) {
  activeIndex = index;
}

export function getActiveVaultIndex(): VaultIndex | null {
  return activeIndex;
}

export class VaultIndex {
  files = $state<Record<string, FileMeta>>({});
  loading = $state(false);
  error = $state("");

  private vaultPath = "";
  private generation = 0;
  private overrides = new Map<string, string>();
  private signature = "";

  async load(vaultPath: string, entries: VaultEntry[], force = false) {
    const notes = entries
      .filter((entry) => !entry.isDir && TEXT_EXTS.has(entry.ext))
      .map((entry) => entry.relPath)
      .sort();
    const signature = `${vaultPath}::${notes.join("\n")}`;
    if (!force && signature === this.signature) return;
    this.signature = signature;
    this.vaultPath = vaultPath;
    const generation = ++this.generation;
    this.loading = true;
    this.error = "";

    const parseForPath = (relPath: string, content: string): FileMeta => {
      const meta = parseFile(content);
      if (!relPath.toLowerCase().endsWith(".md")) {
        meta.tags = [];
      }
      return meta;
    };

    const next: Record<string, FileMeta> = {};
    const existing = this.files;
    await Promise.all(
      notes.map(async (relPath) => {
        const override = this.overrides.get(relPath);
        if (override !== undefined) {
          next[relPath] = parseForPath(relPath, override);
          return;
        }
        if (!force && existing[relPath]) {
          next[relPath] = existing[relPath];
          return;
        }
        try {
          const content = await readVaultFile(vaultPath, relPath);
          next[relPath] = parseForPath(relPath, content);
        } catch (err) {
          this.error = String(err);
        }
      })
    );
    if (generation !== this.generation) return;
    this.files = next;
    this.loading = false;
  }

  setContent(relPath: string, content: string) {
    const prev = this.files[relPath];
    this.overrides.set(relPath, content);
    const meta = parseFile(content);
    if (!relPath.toLowerCase().endsWith(".md")) {
      meta.tags = [];
    }
    this.files = { ...this.files, [relPath]: meta };
    for (const fn of [...contentChangeListeners]) fn(relPath);
    riddleEventBus.emitVaultDiff(relPath, prev, meta, prev ? "updated" : "created");
  }

  /** Re-read a synced/externally modified text note from disk and notify listeners
   *  (including sql:/js: blocks and embeds) even when the note isn't open in a tab. */
  async refreshFromDisk(relPath: string) {
    if (!this.vaultPath || !relPath) return;
    const ext = relPath.split(".").pop()?.toLowerCase() ?? "";
    if (!TEXT_EXTS.has(ext)) return;
    try {
      const prev = this.files[relPath];
      const content = await readVaultFile(this.vaultPath, relPath);
      if (this.overrides.has(relPath)) {
        this.overrides.set(relPath, content);
      }
      const meta = parseFile(content);
      if (!relPath.toLowerCase().endsWith(".md")) {
        meta.tags = [];
      }
      this.files = { ...this.files, [relPath]: meta };
      for (const fn of [...contentChangeListeners]) fn(relPath);
      riddleEventBus.emitVaultDiff(relPath, prev, meta, prev ? "updated" : "created");
    } catch {
      // File may have been deleted or renamed; ignore here.
    }
  }

  /** Live open-buffer content for a note, if it is currently open/edited. */
  getContent(relPath: string): string | undefined {
    return this.overrides.get(relPath);
  }

  forget(relPath: string) {
    const prev = this.files[relPath];
    this.overrides.delete(relPath);
    if (this.files[relPath]) {
      const next = { ...this.files };
      delete next[relPath];
      this.files = next;
    }
    this.signature = "";
    for (const fn of [...contentChangeListeners]) fn(relPath);
    if (prev) riddleEventBus.emitVaultDiff(relPath, prev, undefined, "deleted");
  }

  paths(): string[] {
    return Object.keys(this.files).sort();
  }

  labels(): Map<string, string> {
    const map = new Map<string, string>();
    for (const path of this.paths()) map.set(path, noteLabel(path));
    return map;
  }

  outgoing(relPath: string | null): LinkRef[] {
    if (!relPath) return [];
    const meta = this.files[relPath];
    if (!meta) return [];
    const files = this.paths();
    const seen = new Set<string>();
    const refs: LinkRef[] = [];
    for (const target of meta.links) {
      const resolved = resolveLink(target, files);
      const key = `${target}::${resolved ?? ""}`;
      if (seen.has(key)) continue;
      seen.add(key);
      refs.push({ target: displayLinkTarget(target), resolved });
    }
    return refs.sort((a, b) => a.target.localeCompare(b.target));
  }

  incoming(relPath: string | null): string[] {
    if (!relPath) return [];
    const files = this.paths();
    const result: string[] = [];
    for (const [path, meta] of Object.entries(this.files)) {
      if (path === relPath) continue;
      if (meta.links.some((target) => resolveLink(target, files) === relPath)) {
        result.push(path);
      }
    }
    return result.sort();
  }

  neighbors(relPath: string | null): string[] {
    const set = new Set<string>();
    for (const ref of this.outgoing(relPath)) {
      if (ref.resolved) set.add(ref.resolved);
    }
    for (const path of this.incoming(relPath)) set.add(path);
    set.delete(relPath ?? "");
    return [...set].sort();
  }

  tags(relPath: string | null): string[] {
    if (!relPath) return [];
    return [...(this.files[relPath]?.tags ?? [])].sort();
  }

  tagGroups(): TagGroup[] {
    const map = new Map<string, Set<string>>();
    for (const [path, meta] of Object.entries(this.files)) {
      for (const tag of meta.tags) {
        if (!map.has(tag)) map.set(tag, new Set());
        map.get(tag)?.add(path);
      }
    }
    return [...map.entries()]
      .map(([tag, notes]) => ({ tag, notes: [...notes].sort() }))
      .sort((a, b) => b.notes.length - a.notes.length || a.tag.localeCompare(b.tag));
  }

  /** Build nested tag folders (tags containing `/` or having children), sorted by total mentions descending. */
  tagTree(): TagTreeNode[] {
    interface MutableNode {
      name: string;
      fullPath: string;
      direct: Set<string>;
      all: Set<string>;
      children: Map<string, MutableNode>;
    }
    const roots = new Map<string, MutableNode>();

    for (const [path, meta] of Object.entries(this.files)) {
      for (const rawTag of meta.tags) {
        const parts = rawTag.split("/").filter(Boolean);
        if (parts.length === 0) continue;
        let currentMap = roots;
        let acc = "";
        for (let i = 0; i < parts.length; i++) {
          const part = parts[i];
          acc = acc ? `${acc}/${part}` : part;
          let node = currentMap.get(part);
          if (!node) {
            node = {
              name: part,
              fullPath: acc,
              direct: new Set(),
              all: new Set(),
              children: new Map(),
            };
            currentMap.set(part, node);
          }
          node.all.add(path);
          if (i === parts.length - 1) {
            node.direct.add(path);
          }
          currentMap = node.children;
        }
      }
    }

    const finalize = (m: MutableNode): TagTreeNode => ({
      name: m.name,
      fullPath: m.fullPath,
      directNotes: [...m.direct].sort(),
      totalCount: m.all.size,
      children: [...m.children.values()]
        .map(finalize)
        .sort((a, b) => b.totalCount - a.totalCount || a.name.localeCompare(b.name)),
    });

    return [...roots.values()]
      .filter((n) => n.children.size > 0)
      .map(finalize)
      .sort((a, b) => b.totalCount - a.totalCount || a.name.localeCompare(b.name));
  }

  /** Top-level tags with no nesting (no `/` and no child tags), sorted by mention count descending. */
  orphanTags(): TagGroup[] {
    const groups = this.tagGroups();
    const parentsWithChildren = new Set<string>();
    for (const g of groups) {
      const idx = g.tag.indexOf("/");
      if (idx > 0) parentsWithChildren.add(g.tag.slice(0, idx));
    }
    return groups.filter(
      (g) => !g.tag.includes("/") && !parentsWithChildren.has(g.tag)
    );
  }

  propertyGroups(): PropertyGroup[] {
    const map = new Map<string, Map<string, Set<string>>>();
    for (const [path, meta] of Object.entries(this.files)) {
      for (const { key, value } of meta.properties) {
        if (!map.has(key)) map.set(key, new Map());
        const values = map.get(key)!;
        for (const part of splitValue(value)) {
          if (!values.has(part)) values.set(part, new Set());
          values.get(part)?.add(path);
        }
      }
    }
    return [...map.entries()]
      .map(([key, values]) => ({
        key,
        values: [...values.entries()]
          .map(([value, notes]) => ({ value, notes: [...notes].sort() }))
          .sort((a, b) => a.value.localeCompare(b.value)),
      }))
      .sort((a, b) => a.key.localeCompare(b.key));
  }
}

export function splitValue(value: string): string[] {
  const trimmed = value.trim();
  if (!trimmed) return [""];
  if (/^\[[^\]]*\]$/.test(trimmed)) {
    return trimmed
      .replace(/^\[|\]$/g, "")
      .split(",")
      .map((part) => part.trim())
      .filter(Boolean);
  }
  if (trimmed.includes(",")) {
    return trimmed
      .split(",")
      .map((part) => part.trim())
      .filter(Boolean);
  }
  return [trimmed];
}
