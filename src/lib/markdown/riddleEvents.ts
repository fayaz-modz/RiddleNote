/**
 * Indexed, zero-leak reactive event bus powering `riddle.on*` listeners across:
 *   - `js:` blocks (Live Preview, Reading Preview, inline)
 *   - HTML note iframes & custom plugin previews
 *   - Native plugins / Svelte components
 *
 * Performance & RAM design:
 *   - O(1) topic hash-buckets (`Map<topicKey, Set<Sub>>`) — emitting only wakes
 *     matching subscribers, and short-circuits immediately when `totalSubs === 0`.
 *   - Diffs `VaultIndex` `FileMeta` in-memory (zero extra disk reads or re-parses).
 *   - 3-layer automatic disposal for iframes: explicit `pagehide`/`beforeunload`,
 *     host detach cleanup on unmount/tab-close, and dead-window (`win.closed`)
 *     self-healing on dispatch.
 */
import { expandTagHierarchy, normalizeTag, type FileMeta } from "./links";

export type RiddleEventKind = "note" | "property" | "tag" | "db" | "table" | "column";

export interface RiddleNoteEvent {
  kind: "note";
  action: "created" | "updated" | "deleted";
  path: string;
  folder: string;
}

export interface RiddlePropertyEvent {
  kind: "property";
  action: "added" | "updated" | "removed";
  path: string;
  folder: string;
  key: string;
  value: string | null;
  prevValue: string | null;
}

export interface RiddleTagEvent {
  kind: "tag";
  action: "added" | "removed" | "note-updated";
  tag: string;
  path: string;
  folder: string;
}

export interface RiddleDbEvent {
  kind: "db" | "table" | "column";
  action: "insert" | "update" | "delete" | "restore" | "schema" | "exec" | "sync" | "change";
  path: string;
  table?: string;
  columns?: string[];
}

export type RiddleEventPayload =
  | RiddleNoteEvent
  | RiddlePropertyEvent
  | RiddleTagEvent
  | RiddleDbEvent;

export interface RiddleSubSpec {
  kind: RiddleEventKind;
  /** Exact note path (for note/property). */
  path?: string;
  /** Folder prefix (for note/property). */
  folder?: string;
  /** Property key (case-insensitive, for property). */
  property?: string;
  /** Tag name (with or without leading #, for tag). */
  tag?: string;
  /** Whether tag listeners also fire on edits to notes linked to that tag (default true). */
  includeNoteUpdates?: boolean;
  /** Normalized absolute `.rdb` path (for db/table/column). */
  dbPath?: string;
  /** Table name (case-insensitive, for table/column). */
  table?: string;
  /** Column name (case-insensitive, for column). */
  column?: string;
}

interface InternalSub {
  topic: string;
  spec: RiddleSubSpec;
  cb: (payload: RiddleEventPayload) => void;
}

function normPath(p: string): string {
  return p.replace(/\\/g, "/").replace(/^\/+/, "").replace(/\/+$/, "");
}

function normDbPath(p: string): string {
  return p.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
}

function folderOf(relPath: string): string {
  const i = relPath.lastIndexOf("/");
  return i >= 0 ? relPath.slice(0, i) : "";
}

function ancestorFolders(folder: string): string[] {
  if (!folder) return [""];
  const parts = folder.split("/").filter(Boolean);
  const out = [""];
  let acc = "";
  for (const part of parts) {
    acc = acc ? `${acc}/${part}` : part;
    out.push(acc);
  }
  return out;
}

function topicForSpec(spec: RiddleSubSpec): string {
  switch (spec.kind) {
    case "note": {
      if (spec.path) return `note:file:${normPath(spec.path)}`;
      if (spec.folder) return `note:folder:${normPath(spec.folder)}`;
      return "note:all";
    }
    case "property": {
      if (spec.property) return `prop:key:${spec.property.trim().toLowerCase()}`;
      if (spec.path) return `prop:file:${normPath(spec.path)}`;
      if (spec.folder) return `prop:folder:${normPath(spec.folder)}`;
      return "prop:all";
    }
    case "tag": {
      const clean = spec.tag ? normalizeTag(spec.tag) : "";
      return clean ? `tag:name:${clean}` : "tag:all";
    }
    case "db": {
      return spec.dbPath ? `db:path:${normDbPath(spec.dbPath)}` : "db:all";
    }
    case "table": {
      const db = spec.dbPath ? normDbPath(spec.dbPath) : "*";
      const tbl = (spec.table ?? "").trim().toLowerCase();
      return tbl ? `db:table:${db}::${tbl}` : `db:path:${db}`;
    }
    case "column": {
      const db = spec.dbPath ? normDbPath(spec.dbPath) : "*";
      const tbl = (spec.table ?? "").trim().toLowerCase();
      const col = (spec.column ?? "").trim().toLowerCase();
      return tbl && col ? `db:col:${db}::${tbl}::${col}` : tbl ? `db:table:${db}::${tbl}` : `db:path:${db}`;
    }
  }
}

function matchesSecondaryFilter(spec: RiddleSubSpec, payload: RiddleEventPayload): boolean {
  if (payload.kind === "property") {
    if (spec.path && normPath(spec.path) !== payload.path) return false;
    if (spec.folder) {
      const f = normPath(spec.folder);
      if (payload.folder !== f && !payload.folder.startsWith(`${f}/`)) return false;
    }
    if (spec.property && spec.property.trim().toLowerCase() !== payload.key.toLowerCase()) {
      return false;
    }
  } else if (payload.kind === "tag") {
    if (payload.action === "note-updated" && spec.includeNoteUpdates === false) {
      return false;
    }
  }
  return true;
}

class RiddleEventBus {
  private topics = new Map<string, Set<InternalSub>>();
  /** Secondary index for db path -> all table/column topic keys under that db (for wildcard sync broadcasts). */
  private dbTopicsByPath = new Map<string, Set<string>>();
  private windowSubs = new Map<Window, Map<string, () => void>>();
  private vaultSubCount = 0;
  private dbSubCount = 0;

  hasVaultListeners(): boolean {
    return this.vaultSubCount > 0;
  }

  hasDbListeners(): boolean {
    return this.dbSubCount > 0;
  }

  subscribe(spec: RiddleSubSpec, cb: (payload: RiddleEventPayload) => void): () => void {
    const topic = topicForSpec(spec);
    const sub: InternalSub = { topic, spec, cb };
    let bucket = this.topics.get(topic);
    if (!bucket) {
      bucket = new Set();
      this.topics.set(topic, bucket);
    }
    bucket.add(sub);

    const isDb = spec.kind === "db" || spec.kind === "table" || spec.kind === "column";
    if (isDb) {
      this.dbSubCount += 1;
      if (spec.dbPath) {
        const dbKey = normDbPath(spec.dbPath);
        let tset = this.dbTopicsByPath.get(dbKey);
        if (!tset) {
          tset = new Set();
          this.dbTopicsByPath.set(dbKey, tset);
        }
        tset.add(topic);
      }
    } else {
      this.vaultSubCount += 1;
    }

    let disposed = false;
    return () => {
      if (disposed) return;
      disposed = true;
      const b = this.topics.get(topic);
      if (b) {
        b.delete(sub);
        if (b.size === 0) {
          this.topics.delete(topic);
          if (isDb && spec.dbPath) {
            const dbKey = normDbPath(spec.dbPath);
            const tset = this.dbTopicsByPath.get(dbKey);
            if (tset) {
              tset.delete(topic);
              if (tset.size === 0) this.dbTopicsByPath.delete(dbKey);
            }
          }
        }
      }
      if (isDb) this.dbSubCount = Math.max(0, this.dbSubCount - 1);
      else this.vaultSubCount = Math.max(0, this.vaultSubCount - 1);
    };
  }

  private dispatchTopic(topic: string, payload: RiddleEventPayload) {
    const bucket = this.topics.get(topic);
    if (!bucket || bucket.size === 0) return;
    for (const sub of [...bucket]) {
      if (!matchesSecondaryFilter(sub.spec, payload)) continue;
      try {
        sub.cb(payload);
      } catch {
        // Isolate subscriber errors so one broken listener never blocks others.
      }
    }
  }

  /**
   * Diff `prevMeta` vs `nextMeta` for a single changed markdown/text file and emit
   * note, property, and tag events. O(1) no-op when no vault listeners are active.
   */
  emitVaultDiff(
    relPath: string,
    prevMeta: FileMeta | undefined,
    nextMeta: FileMeta | undefined,
    action: "created" | "updated" | "deleted"
  ) {
    if (this.vaultSubCount === 0) return;
    const cleanPath = normPath(relPath);
    const folder = folderOf(cleanPath);
    const folders = ancestorFolders(folder);

    // 1. Note change event
    const noteEv: RiddleNoteEvent = { kind: "note", action, path: cleanPath, folder };
    this.dispatchTopic("note:all", noteEv);
    this.dispatchTopic(`note:file:${cleanPath}`, noteEv);
    for (const f of folders) {
      if (f) this.dispatchTopic(`note:folder:${f}`, noteEv);
    }

    // 2. Property diff events
    const prevProps = new Map<string, string>();
    for (const p of prevMeta?.properties ?? []) prevProps.set(p.key.toLowerCase(), p.value);
    const nextProps = new Map<string, string>();
    const rawKeyCase = new Map<string, string>();
    for (const p of nextMeta?.properties ?? []) {
      const k = p.key.toLowerCase();
      nextProps.set(k, p.value);
      rawKeyCase.set(k, p.key);
    }
    for (const p of prevMeta?.properties ?? []) {
      const k = p.key.toLowerCase();
      if (!rawKeyCase.has(k)) rawKeyCase.set(k, p.key);
    }

    const allKeys = new Set<string>([...prevProps.keys(), ...nextProps.keys()]);
    for (const lk of allKeys) {
      const pv = prevProps.get(lk) ?? null;
      const nv = nextProps.get(lk) ?? null;
      if (pv === nv) continue;
      const propEv: RiddlePropertyEvent = {
        kind: "property",
        action: pv === null ? "added" : nv === null ? "removed" : "updated",
        path: cleanPath,
        folder,
        key: rawKeyCase.get(lk) ?? lk,
        value: nv,
        prevValue: pv,
      };
      this.dispatchTopic("prop:all", propEv);
      this.dispatchTopic(`prop:key:${lk}`, propEv);
      this.dispatchTopic(`prop:file:${cleanPath}`, propEv);
      for (const f of folders) {
        if (f) this.dispatchTopic(`prop:folder:${f}`, propEv);
      }
    }

    // 3. Tag diff + tag-linked note update events
    const prevTags = new Set<string>();
    for (const t of prevMeta?.tags ?? []) {
      for (const h of expandTagHierarchy(t)) prevTags.add(h);
    }
    const nextTags = new Set<string>();
    for (const t of nextMeta?.tags ?? []) {
      for (const h of expandTagHierarchy(t)) nextTags.add(h);
    }

    for (const t of nextTags) {
      if (!prevTags.has(t)) {
        const ev: RiddleTagEvent = { kind: "tag", action: "added", tag: t, path: cleanPath, folder };
        this.dispatchTopic("tag:all", ev);
        this.dispatchTopic(`tag:name:${t}`, ev);
      } else if (action === "updated") {
        // Tag-linked note content changed (e.g. checkbox toggled or body edited).
        const ev: RiddleTagEvent = { kind: "tag", action: "note-updated", tag: t, path: cleanPath, folder };
        this.dispatchTopic("tag:all", ev);
        this.dispatchTopic(`tag:name:${t}`, ev);
      }
    }
    for (const t of prevTags) {
      if (!nextTags.has(t)) {
        const ev: RiddleTagEvent = { kind: "tag", action: "removed", tag: t, path: cleanPath, folder };
        this.dispatchTopic("tag:all", ev);
        this.dispatchTopic(`tag:name:${t}`, ev);
      }
    }
  }

  /**
   * Emit a structured database change event (`db`, `table`, and `column` levels).
   * When `table` is omitted (e.g. remote P2P `db-synced` or raw `exec`), broadcasts
   * to all table/column listeners registered on that `.rdb` path.
   */
  emitDbEvent(
    absPath: string,
    meta?: {
      table?: string;
      columns?: string[];
      action?: RiddleDbEvent["action"];
    }
  ) {
    if (this.dbSubCount === 0) return;
    const dbKey = normDbPath(absPath);
    const cleanPath = absPath.replace(/\\/g, "/");
    const action = meta?.action ?? "change";
    const table = meta?.table?.trim() || undefined;
    const columns = meta?.columns?.filter(Boolean);

    const dbEv: RiddleDbEvent = { kind: "db", action, path: cleanPath, table, columns };
    this.dispatchTopic("db:all", dbEv);
    this.dispatchTopic(`db:path:${dbKey}`, dbEv);

    if (table) {
      const tblLower = table.toLowerCase();
      const tblEv: RiddleDbEvent = { kind: "table", action, path: cleanPath, table, columns };
      this.dispatchTopic(`db:table:${dbKey}::${tblLower}`, tblEv);
      this.dispatchTopic(`db:table:*::${tblLower}`, tblEv);

      if (columns && columns.length > 0) {
        for (const col of columns) {
          const colLower = col.toLowerCase();
          const colEv: RiddleDbEvent = {
            kind: "column",
            action,
            path: cleanPath,
            table,
            columns: [col],
          };
          this.dispatchTopic(`db:col:${dbKey}::${tblLower}::${colLower}`, colEv);
          this.dispatchTopic(`db:col:*::${tblLower}::${colLower}`, colEv);
        }
      } else {
        // Table-wide mutation (deleteRow / schema) wakes all column listeners on that table.
        const prefix = `db:col:${dbKey}::${tblLower}::`;
        const tset = this.dbTopicsByPath.get(dbKey);
        if (tset) {
          for (const topic of [...tset]) {
            if (topic.startsWith(prefix)) {
              const colEv: RiddleDbEvent = { kind: "column", action, path: cleanPath, table };
              this.dispatchTopic(topic, colEv);
            }
          }
        }
      }
    } else {
      // Remote sync or raw SQL exec without table metadata: wake all table/column listeners on this db.
      const tset = this.dbTopicsByPath.get(dbKey);
      if (tset) {
        for (const topic of [...tset]) {
          if (topic.startsWith("db:table:")) {
            this.dispatchTopic(topic, { kind: "table", action, path: cleanPath });
          } else if (topic.startsWith("db:col:")) {
            this.dispatchTopic(topic, { kind: "column", action, path: cleanPath });
          }
        }
      }
    }
  }

  /** Register a subscription owned by an iframe `Window`, with automatic dead-window cleanup. */
  subscribeForWindow(win: Window, subId: string, spec: RiddleSubSpec): void {
    let byId = this.windowSubs.get(win);
    if (!byId) {
      byId = new Map();
      this.windowSubs.set(win, byId);
    }
    byId.get(subId)?.();

    const unsub = this.subscribe(spec, (payload) => {
      try {
        if (win.closed) {
          this.disposeWindow(win);
          return;
        }
        win.postMessage({ type: "rn-riddle-event", subId, payload }, "*");
      } catch {
        this.disposeWindow(win);
      }
    });
    byId.set(subId, unsub);
  }

  unsubscribeForWindow(win: Window, subId: string): void {
    const byId = this.windowSubs.get(win);
    if (!byId) return;
    const unsub = byId.get(subId);
    if (unsub) {
      byId.delete(subId);
      unsub();
    }
    if (byId.size === 0) this.windowSubs.delete(win);
  }

  /** Immediately dispose every listener owned by `win` (called on unmount / tab close / unload). */
  disposeWindow(win: Window | null | undefined): void {
    if (!win) return;
    const byId = this.windowSubs.get(win);
    if (!byId) return;
    this.windowSubs.delete(win);
    for (const unsub of byId.values()) unsub();
  }
}

export const riddleEventBus = new RiddleEventBus();
