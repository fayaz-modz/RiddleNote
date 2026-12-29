/**
 * The single `riddle.*` interface behind `js:` / `sql:` blocks.
 *
 * Host side of the sandboxed-iframe bridge (see MarkdownPreview):
 *   riddle.pages('#bankai')                 riddle.tasks({folder:'Work', checked:false})
 *   riddle.page('Note title')               riddle.headings({tag:'x', level:2})
 *   riddle.vault.query(sql)                 riddle.tags() / riddle.folders()
 *   riddle.db('tasks.rdb').query(sql)       riddle.db('tasks').rows('tasks')
 *   riddle.current()                        riddle.view.* (iframe-side, in the shim)
 *
 * Everything here reads the reactive VaultIndex (live buffers included),
 * so results always reflect open editors, not just disk.
 */
import type { VaultIndex } from "./vaultIndex.svelte";
import { getActiveVaultIndex, subscribeVaultContentChanges } from "./vaultIndex.svelte";
import {
  dbAbsolutePath,
  dbAddColumn,
  dbAddTable,
  dbCreate,
  dbDeleteRow,
  dbDropTable,
  dbExec,
  dbInsertRow,
  dbListRows,
  dbOpenSchema,
  dbQuery,
  dbRenameTable,
  dbUpdateCells,
  formatDbValue,
  plainDbCellValue,
  ensureDbEventBridge,
  subscribeDbChanges,
  vaultQuery,
  type DbQueryResult,
  type VaultTempTable,
} from "$lib/api/database";
import {
  typstComplete,
  typstDefinition,
  typstExportPdf,
  typstExportSvg,
  typstFormat,
  typstHover,
  typstInitTemplate,
  typstRenderSvg,
} from "$lib/api/typst";
import { setRiddleBridgeHandler, type IframeContext } from "./htmlUtils";
import { riddleEventBus, type RiddleSubSpec } from "./riddleEvents";
import { renderMarkdownToHtml } from "./renderer";
import type { VaultEntry } from "$lib/types";

// ---------------------------------------------------------------------------
// page objects
// ---------------------------------------------------------------------------

export interface RiddlePageFilter {
  tag?: string;
  folder?: string;
  ext?: string;
}

export interface RiddlePage {
  path: string;
  title: string;
  name: string;
  folder: string;
  ext: string;
  tags: string[];
  frontmatter: Record<string, string>;
  properties: Array<{ key: string; value: string }>;
  headings: Array<{ level: number; text: string; line: number }>;
  tasks: Array<{
    text: string;
    marker: string;
    status: string;
    done: boolean;
    checked: boolean;
    line: number;
    heading: string;
  }>;
  links: string[];
  file: { path: string; name: string; title: string; folder: string; ext: string };
}

function splitPath(path: string): { name: string; title: string; folder: string; ext: string } {
  const name = path.split("/").pop() ?? path;
  const folder = path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "";
  const ext = name.includes(".") ? (name.split(".").pop() ?? "").toLowerCase() : "";
  const title = name.replace(/\.[^.]+$/, "");
  return { name, title, folder, ext };
}

export function pageObject(index: VaultIndex, path: string): RiddlePage | null {
  const meta = index.files[path];
  if (!meta) return null;
  const { name, title, folder, ext } = splitPath(path);
  const frontmatter: Record<string, string> = {};
  for (const p of meta.properties) frontmatter[p.key] = p.value;
  return {
    path,
    title,
    name,
    folder,
    ext,
    tags: [...meta.tags],
    frontmatter,
    properties: meta.properties.map((p) => ({ ...p })),
    headings: meta.headings.map((h) => ({ level: h.level, text: h.text, line: h.line })),
    tasks: meta.tasks.map((t) => ({ ...t })),
    links: [...meta.links],
    file: { path, name, title, folder, ext },
  };
}

function normalizeTag(tag: string): string {
  return tag.replace(/^#+/, "").trim().toLowerCase();
}

function matchesFilter(page: RiddlePage, filter: RiddlePageFilter): boolean {
  if (filter.tag && !page.tags.some((t) => t.toLowerCase() === normalizeTag(filter.tag!))) {
    return false;
  }
  if (filter.folder) {
    const f = filter.folder.replace(/\/$/, "");
    if (page.folder !== f && !page.folder.startsWith(`${f}/`)) return false;
  }
  if (filter.ext && page.ext !== filter.ext.replace(/^\./, "").toLowerCase()) return false;
  return true;
}

export function normalizeFilter(arg: unknown): RiddlePageFilter {
  if (typeof arg === "string") {
    const s = arg.trim();
    if (s.startsWith("#")) return { tag: s };
    if (s) return { folder: s };
    return {};
  }
  if (arg && typeof arg === "object") {
    const o = arg as Record<string, unknown>;
    return {
      tag: typeof o.tag === "string" ? o.tag : undefined,
      folder: typeof o.folder === "string" ? o.folder : undefined,
      ext: typeof o.ext === "string" ? o.ext : undefined,
    };
  }
  return {};
}

export function queryPages(index: VaultIndex, arg: unknown): RiddlePage[] {
  const filter = normalizeFilter(arg);
  const out: RiddlePage[] = [];
  for (const path of index.paths()) {
    const page = pageObject(index, path);
    if (page && matchesFilter(page, filter)) out.push(page);
  }
  return out;
}

export function resolvePage(index: VaultIndex, ref: string): RiddlePage | null {
  const paths = index.paths();
  const lower = ref.toLowerCase();
  const exact =
    paths.find((p) => p === ref) ??
    paths.find((p) => p.toLowerCase() === lower) ??
    paths.find((p) => p.toLowerCase() === `${lower}.md`) ??
    paths.find((p) => splitPath(p).title.toLowerCase() === lower) ??
    paths.find((p) => splitPath(p).name.toLowerCase() === lower);
  return exact ? pageObject(index, exact) : null;
}

export interface RiddleTaskFilter extends RiddlePageFilter {
  path?: string;
  checked?: boolean;
  done?: boolean;
  marker?: string;
  status?: string;
  heading?: string;
}

export function queryTasks(index: VaultIndex, arg: unknown) {
  const o = (arg && typeof arg === "object" ? arg : {}) as Record<string, unknown>;
  const filter: RiddleTaskFilter = {
    ...normalizeFilter(arg),
    path: typeof o.path === "string" ? o.path : undefined,
    checked: typeof o.checked === "boolean" ? o.checked : undefined,
    done: typeof o.done === "boolean" ? o.done : undefined,
    marker: typeof o.marker === "string" ? o.marker : undefined,
    status: typeof o.status === "string" ? o.status : undefined,
    heading: typeof o.heading === "string" ? o.heading : undefined,
  };
  const out = [];
  for (const page of queryPages(index, filter)) {
    if (filter.path && page.path !== filter.path) continue;
    for (const t of page.tasks) {
      if (filter.checked !== undefined && t.checked !== filter.checked) continue;
      if (filter.done !== undefined && t.done !== filter.done) continue;
      if (filter.marker !== undefined && t.marker !== filter.marker) continue;
      if (filter.status !== undefined && t.status.toLowerCase() !== filter.status.toLowerCase()) continue;
      if (filter.heading !== undefined && t.heading.toLowerCase() !== filter.heading.toLowerCase()) continue;
      out.push({ path: page.path, title: page.title, ...t });
    }
  }
  return out;
}

export function queryHeadings(index: VaultIndex, arg: unknown) {
  const o = (arg && typeof arg === "object" ? arg : {}) as Record<string, unknown>;
  const filter = normalizeFilter(arg);
  const level = typeof o.level === "number" ? o.level : undefined;
  const out = [];
  for (const page of queryPages(index, filter)) {
    for (const h of page.headings) {
      if (level !== undefined && h.level !== level) continue;
      out.push({ path: page.path, title: page.title, ...h });
    }
  }
  return out;
}

export function tagsSummary(index: VaultIndex) {
  const map = new Map<string, string[]>();
  for (const path of index.paths()) {
    for (const tag of index.files[path]?.tags ?? []) {
      const arr = map.get(tag) ?? [];
      arr.push(path);
      map.set(tag, arr);
    }
  }
  return [...map.entries()]
    .map(([tag, notes]) => ({ tag, count: notes.length, notes }))
    .sort((a, b) => b.count - a.count || a.tag.localeCompare(b.tag));
}

export function foldersSummary(index: VaultIndex) {
  const map = new Map<string, number>();
  for (const path of index.paths()) {
    const folder = splitPath(path).folder;
    map.set(folder, (map.get(folder) ?? 0) + 1);
  }
  return [...map.entries()]
    .map(([folder, count]) => ({ folder, count }))
    .sort((a, b) => a.folder.localeCompare(b.folder));
}

// ---------------------------------------------------------------------------
// SQL materialization tables (notes/properties/links/headings/tasks)
// ---------------------------------------------------------------------------

export function buildVaultTables(index: VaultIndex | null): VaultTempTable[] {
  const paths = index ? index.paths() : [];
  const notes: VaultTempTable["rows"] = [];
  const properties: VaultTempTable["rows"] = [];
  const links: VaultTempTable["rows"] = [];
  const headings: VaultTempTable["rows"] = [];
  const tasks: VaultTempTable["rows"] = [];
  for (const path of paths) {
    const meta = index?.files[path];
    const { title, folder, ext } = splitPath(path);
    notes.push({ path, title, folder, ext, tags: (meta?.tags ?? []).join(",") });
    for (const p of meta?.properties ?? []) {
      properties.push({ path, key: p.key, value: p.value });
    }
    for (const l of index?.outgoing(path) ?? []) {
      links.push({ from_path: path, to_path: l.resolved ?? l.target, kind: "link" });
    }
    for (const h of meta?.headings ?? []) {
      headings.push({ path, title, level: h.level, heading: h.text, text: h.text, line: h.line });
    }
    for (const t of meta?.tasks ?? []) {
      tasks.push({
        path,
        title,
        text: t.text,
        marker: t.marker,
        status: t.status,
        checked: t.checked ? 1 : 0,
        done: t.done ? 1 : 0,
        line: t.line,
        heading: t.heading,
      });
    }
  }
  return [
    { name: "notes", columns: ["path", "title", "folder", "ext", "tags"], rows: notes },
    { name: "properties", columns: ["path", "key", "value"], rows: properties },
    { name: "links", columns: ["from_path", "to_path", "kind"], rows: links },
    { name: "headings", columns: ["path", "title", "level", "heading", "text", "line"], rows: headings },
    {
      name: "tasks",
      columns: ["path", "title", "text", "marker", "status", "checked", "done", "line", "heading"],
      rows: tasks,
    },
  ];
}


// ---------------------------------------------------------------------------
// iframe shim + view rendering (shared by Reading preview and Live Preview)
// ---------------------------------------------------------------------------

const createdDbPaths = new Map<string, Set<string>>();

function normalizeDbCreateRel(raw: unknown): string {
  const wanted = String(raw ?? "").trim().replace(/^\/+/, "");
  if (!wanted) throw new Error("database path is required");
  const withExt = wanted.toLowerCase().endsWith(".rdb") ? wanted : `${wanted}.rdb`;
  return withExt.includes("/") ? withExt : `.riddlenote/databases/${withExt}`;
}

function normalizeVaultOutRel(raw: unknown): string {
  const wanted = String(raw ?? "").trim().replace(/\\/g, "/");
  if (!wanted) throw new Error("vault path is required");
  if (wanted.startsWith("/") || /^[A-Za-z]:/.test(wanted) || wanted.startsWith("content://")) {
    throw new Error("path must be relative to the vault");
  }
  const parts = wanted.split("/").filter((p) => p && p !== ".");
  if (parts.length === 0 || parts.some((p) => p === "..")) {
    throw new Error("path must stay inside the vault");
  }
  return parts.join("/");
}

function resolveVaultRelInput(raw: unknown, fallback: string): string {
  if (typeof raw !== "string" || !raw.trim()) return fallback;
  return normalizeVaultOutRel(raw);
}

interface NotebookBus {
  frames: Set<Window>;
  exports: Map<string, Window>;
  pendingCalls: Map<string, Window>;
}

const notebookBuses = new Map<string, NotebookBus>();

function getOrCreateNotebookBus(notebookId: string): NotebookBus {
  let bus = notebookBuses.get(notebookId);
  if (!bus) {
    bus = { frames: new Set(), exports: new Map(), pendingCalls: new Map() };
    notebookBuses.set(notebookId, bus);
  }
  return bus;
}

export function disposeNotebookRuntime(notebookId: string): void {
  notebookBuses.delete(notebookId);
}

function handleNotebookMessage(
  notebookId: string,
  data: Record<string, unknown>,
  source: Window | null
): boolean {
  const bus = getOrCreateNotebookBus(notebookId);
  if (data.type === "rn-notebook-register" && source) {
    bus.frames.add(source);
    // Notify the newly registered frame about functions already exported in this notebook.
    for (const name of bus.exports.keys()) {
      try {
        source.postMessage({ type: "rn-notebook-export-notice", notebookId, name }, "*");
      } catch {
        // Frame may be closed.
      }
    }
    return true;
  }
  if (data.type === "rn-notebook-export" && source && typeof data.name === "string") {
    const name = data.name;
    bus.exports.set(name, source);
    for (const frame of bus.frames) {
      if (frame !== source) {
        try {
          frame.postMessage({ type: "rn-notebook-export-notice", notebookId, name }, "*");
        } catch {
          bus.frames.delete(frame);
        }
      }
    }
    return true;
  }
  if (data.type === "rn-notebook-call" && source && typeof data.name === "string") {
    const callId = String(data.callId ?? "");
    const target = bus.exports.get(data.name);
    if (!target) {
      source.postMessage(
        { type: "rn-notebook-call-res", notebookId, callId, error: `function not found in notebook: ${data.name}` },
        "*"
      );
      return true;
    }
    bus.pendingCalls.set(callId, source);
    try {
      target.postMessage(
        { type: "rn-notebook-invoke", notebookId, callId, name: data.name, args: data.args ?? [] },
        "*"
      );
    } catch (e) {
      bus.pendingCalls.delete(callId);
      source.postMessage(
        { type: "rn-notebook-call-res", notebookId, callId, error: String(e) },
        "*"
      );
    }
    return true;
  }
  if (data.type === "rn-notebook-invoke-res") {
    const callId = String(data.callId ?? "");
    const caller = bus.pendingCalls.get(callId);
    bus.pendingCalls.delete(callId);
    if (caller) {
      try {
        caller.postMessage(
          { type: "rn-notebook-call-res", notebookId, callId, result: data.result, error: data.error },
          "*"
        );
      } catch {
        // Caller closed.
      }
    }
    return true;
  }
  return false;
}

/** Build the reusable `window.riddlenote` (and `window.riddle` alias) iframe shim script. */
export function buildRiddlenoteShimScript(
  currentPath: string,
  opts?: { frameId?: string; notebookId?: string }
): string {
  const note = JSON.stringify({ path: currentPath });
  const frameIdJson = JSON.stringify(opts?.frameId ?? "");
  const notebookIdJson = JSON.stringify(opts?.notebookId ?? "");
  return [
    "(() => {",
    "if (window.riddlenote) return;",
    `const __frameId = ${frameIdJson} || window.__rnFrameId || "";`,
    `const __notebookId = ${notebookIdJson} || window.__rnNotebookId || "";`,
    "let __seq = 0; const __pending = new Map(); const __subs = new Map();",
    "const __nbExports = new Map(); const __nbPending = new Map();",
    "function __safe(v, seen) {",
    "  if (!seen) seen = new Set();",
    "  if (v === null) return null;",
    "  const t = typeof v;",
    "  if (t === 'string' || t === 'number' || t === 'boolean') return v;",
    "  if (t === 'bigint') return String(v);",
    "  if (t === 'function' || t === 'symbol' || t === 'undefined') return undefined;",
    "  if (v instanceof Date) return v.toISOString();",
    "  if (seen.has(v)) return null; seen.add(v);",
    "  try {",
    "    if (Array.isArray(v)) { const out = []; for (let i = 0; i < v.length; i++) out.push(__safe(v[i], seen) ?? null); return out; }",
    "    const out = {}; for (const k of Object.keys(v)) { const x = __safe(v[k], seen); if (x !== undefined) out[k] = x; } return out;",
    "  } catch (e) { return String(v); }",
    "}",
    "function __nbCall(name, args) {",
    "  if (!__notebookId) return Promise.reject(new Error('notebook scope unavailable'));",
    "  const callId = __frameId + ':' + (++__seq);",
    "  return new Promise((resolve, reject) => {",
    "    __nbPending.set(callId, { resolve, reject });",
    "    parent.postMessage(__safe({ type: 'rn-notebook-call', notebookId: __notebookId, callId, name, args }), '*');",
    "    setTimeout(() => { if (__nbPending.has(callId)) { __nbPending.delete(callId); reject(new Error('notebook call timed out: ' + name)); } }, 8000);",
    "  });",
    "}",
    "function __nbDefine(name, fn) {",
    "  if (!name || typeof fn !== 'function') return;",
    "  __nbExports.set(name, fn);",
    "  if (__notebookId) parent.postMessage({ type: 'rn-notebook-export', notebookId: __notebookId, name }, '*');",
    "}",
    "window.addEventListener('message', async (e) => { const d = e.data || {};",
    "  if (d.type === 'rn-riddle-response' && __pending.has(d.id)) {",
    "    const p = __pending.get(d.id); __pending.delete(d.id);",
    "    if (d.error) p.reject(new Error(d.error)); else p.resolve(d.result); return; }",
    "  if (d.type === 'rn-riddle-event' && __subs.has(d.subId)) {",
    "    const fn = __subs.get(d.subId); try { fn(d.payload); } catch (_) {} return; }",
    "  if (__notebookId && d.notebookId === __notebookId) {",
    "    if (d.type === 'rn-notebook-export-notice' && typeof d.name === 'string' && !__nbExports.has(d.name) && !(d.name in globalThis)) {",
    "      globalThis[d.name] = (...args) => __nbCall(d.name, args);",
    "    } else if (d.type === 'rn-notebook-call-res' && __nbPending.has(d.callId)) {",
    "      const p = __nbPending.get(d.callId); __nbPending.delete(d.callId);",
    "      if (d.error) p.reject(new Error(d.error)); else p.resolve(d.result);",
    "    } else if (d.type === 'rn-notebook-invoke' && __nbExports.has(d.name)) {",
    "      try { const res = await __nbExports.get(d.name)(...(Array.isArray(d.args) ? d.args : []));",
    "        parent.postMessage(__safe({ type: 'rn-notebook-invoke-res', notebookId: __notebookId, callId: d.callId, result: res }), '*'); }",
    "      catch (err) { parent.postMessage({ type: 'rn-notebook-invoke-res', notebookId: __notebookId, callId: d.callId, error: String(err) }, '*'); }",
    "    }",
    "  }",
    "});",
    "if (__notebookId) parent.postMessage({ type: 'rn-notebook-register', notebookId: __notebookId }, '*');",
    "function __call(method, args, timeoutMs) { const id = ++__seq;",
    "  return new Promise((resolve, reject) => { __pending.set(id, { resolve, reject });",
    "    const msg = Object.assign({ type: 'rn-riddle-call', id, method }, args);",
    "    if (__frameId) msg.frameId = __frameId;",
    "    try { parent.postMessage(__safe(msg), '*'); }",
    "    catch (e) { __pending.delete(id); reject(e); return; }",
    "    setTimeout(() => { if (__pending.has(id)) { __pending.delete(id);",
    "      reject(new Error('riddle query timed out: ' + method)); } }, timeoutMs || (String(method).indexOf('typst.') === 0 ? 30000 : 8000)); }); }",
    "function __wrap(arr) { if (!Array.isArray(arr)) return arr;",
    "  arr.where = (pred) => __wrap(arr.filter(pred));",
    "  const __map = arr.map.bind(arr);",
    "  arr.map = (fn) => __wrap(__map(fn));",
    "  arr.sortBy = (keyFn) => { const copy = [...arr];",
    "    copy.sort((x, y) => { const ka = typeof keyFn === 'function' ? keyFn(x) : x[keyFn];",
    "      const kb = typeof keyFn === 'function' ? keyFn(y) : y[keyFn];",
    "      return ka < kb ? -1 : ka > kb ? 1 : 0; }); return __wrap(copy); };",
    "  return arr; }",
    "const __pages = async (f) => __wrap(await __call('vault.pages', { filter: f }));",
    "const __tasks = async (f) => __wrap(await __call('vault.tasks', { filter: f }));",
    "const __headings = async (f) => __wrap(await __call('vault.headings', { filter: f }));",
    "function __db(name) { return {",
    "  query: (sql, params) => __call('db.query', { db: name, sql, params: params || [] }),",
    "  exec: (sql, params) => __call('db.exec', { db: name, sql, params: params || [] }),",
    "  tables: () => __call('db.tables', { db: name }),",
    "  createTable: (tableName, columns) => __call('db.createTable', { db: name, name: tableName, columns: columns || [] }),",
    "  addTable: (tableName, columns) => __call('db.createTable', { db: name, name: tableName, columns: columns || [] }),",
    "  addColumn: (table, colName, kind, targetTable, targetColumn) => __call('db.addColumn', { db: name, table, name: colName, kind: kind || 'text', targetTable: targetTable || null, targetColumn: targetColumn || null }),",
    "  renameTable: (table, newName) => __call('db.renameTable', { db: name, table, newName }),",
    "  dropTable: (table) => __call('db.dropTable', { db: name, table }),",
    "  insertRow: (table, values) => __call('db.insertRow', { db: name, table, values: values || {} }),",
    "  updateRow: (table, rowId, values) => __call('db.updateRow', { db: name, table, rowId, values: values || {} }),",
    "  deleteRow: (table, rowId) => __call('db.deleteRow', { db: name, table, rowId }),",
    "  rows: async (table, limit) => { const p = await __call('db.rows', { db: name, table, limit: limit || 1000, after: null });",
    "    return __wrap(p.rows); },",
    "  onChange: (cb) => __sub({ kind: 'db', db: name }, cb),",
    "  table: (table) => ({",
    "    rows: async (limit) => {",
    "      const p = await __call('db.rows', { db: name, table, limit: limit || 1000, after: null });",
    "      return __wrap(p.rows); },",
    "    onChange: (cb) => __sub({ kind: 'table', db: name, table }, cb),",
    "    onColumn: (column, cb) => __sub({ kind: 'column', db: name, table, column }, cb),",
    "  }),",
    "}; }",
    "function __sub(spec, cb) {",
    "  if (typeof cb !== 'function') return () => {};",
    "  const subId = (__frameId || 'f') + ':s' + (++__seq);",
    "  __subs.set(subId, cb);",
    "  const msg = Object.assign({ type: 'rn-riddle-sub', subId, spec }, __frameId ? { frameId: __frameId } : {});",
    "  try { parent.postMessage(__safe(msg), '*'); } catch (_) {}",
    "  let done = false;",
    "  return () => { if (done) return; done = true; __subs.delete(subId);",
    "    try { parent.postMessage({ type: 'rn-riddle-unsub', subId, frameId: __frameId || undefined }, '*'); } catch (_) {} };",
    "}",
    "const __unsubAll = () => { if (__subs.size === 0) return; __subs.clear();",
    "  try { parent.postMessage({ type: 'rn-riddle-unsub-all', frameId: __frameId || undefined }, '*'); } catch (_) {} };",
    "window.addEventListener('pagehide', __unsubAll); window.addEventListener('beforeunload', __unsubAll);",
    "function __onNote(filterOrCb, cb) {",
    "  if (typeof filterOrCb === 'function') return __sub({ kind: 'note' }, filterOrCb);",
    "  if (typeof filterOrCb === 'string') {",
    "    const s = filterOrCb.trim();",
    "    const isFile = /\.(md|markdown|txt)$/i.test(s);",
    "    return __sub(isFile ? { kind: 'note', path: s } : { kind: 'note', folder: s }, cb);",
    "  }",
    "  const f = filterOrCb || {};",
    "  return __sub({ kind: 'note', path: f.path, folder: f.folder }, cb);",
    "}",
    "function __onProperty(filterOrCb, cb) {",
    "  if (typeof filterOrCb === 'function') return __sub({ kind: 'property' }, filterOrCb);",
    "  if (typeof filterOrCb === 'string') return __sub({ kind: 'property', property: filterOrCb }, cb);",
    "  const f = filterOrCb || {};",
    "  return __sub({ kind: 'property', path: f.path, folder: f.folder, property: f.property || f.key }, cb);",
    "}",
    "function __onTag(tagOrFilter, cb) {",
    "  if (typeof tagOrFilter === 'function') return __sub({ kind: 'tag' }, tagOrFilter);",
    "  if (typeof tagOrFilter === 'string') return __sub({ kind: 'tag', tag: tagOrFilter }, cb);",
    "  const f = tagOrFilter || {};",
    "  return __sub({ kind: 'tag', tag: f.tag, includeNoteUpdates: f.includeNoteUpdates }, cb);",
    "}",
    "const __onDb = (db, cb) => __sub({ kind: 'db', db }, cb);",
    "const __onTable = (db, table, cb) => __sub({ kind: 'table', db, table }, cb);",
    "const __onColumn = (db, table, column, cb) => __sub({ kind: 'column', db, table, column }, cb);",
    "function __on(kind, filterOrCb, cb) {",
    "  if (kind === 'note') return __onNote(filterOrCb, cb);",
    "  if (kind === 'property') return __onProperty(filterOrCb, cb);",
    "  if (kind === 'tag') return __onTag(filterOrCb, cb);",
    "  if (kind === 'db') return typeof filterOrCb === 'function' ? __sub({ kind: 'db' }, filterOrCb) : __onDb(filterOrCb, cb);",
    "  if (kind === 'table') { const f = filterOrCb || {}; return __onTable(f.db, f.table, cb); }",
    "  if (kind === 'column') { const f = filterOrCb || {}; return __onColumn(f.db, f.table, f.column, cb); }",
    "  return () => {};",
    "}",
    "__db.create = (path) => __call('db.create', { path });",
    "const __typstArgs = (sourceOrOpts, extra) => {",
    "  if (sourceOrOpts && typeof sourceOrOpts === 'object') return Object.assign({}, sourceOrOpts, extra || {});",
    "  return Object.assign({ source: sourceOrOpts == null ? null : String(sourceOrOpts) }, extra || {});",
    "};",
    "const __typst = {",
    "  render: (sourceOrOpts, opts) => __call('typst.render', __typstArgs(sourceOrOpts, opts), 30000),",
    "  exportPdf: (sourceOrOpts, outPath, opts) => {",
    "    const a = __typstArgs(sourceOrOpts, typeof outPath === 'string' ? Object.assign({ outPath }, opts || {}) : outPath);",
    "    return __call('typst.exportPdf', a, 60000);",
    "  },",
    "  exportSvg: (sourceOrOpts, outPath, opts) => {",
    "    const a = __typstArgs(sourceOrOpts, typeof outPath === 'string' ? Object.assign({ outPath }, opts || {}) : outPath);",
    "    return __call('typst.exportSvg', a, 60000);",
    "  },",
    "  format: (source) => __call('typst.format', { source: String(source ?? '') }),",
    "  complete: (sourceOrOpts, cursor, explicit) => __call('typst.complete', __typstArgs(sourceOrOpts, { cursor: Number(cursor || 0), explicit: Boolean(explicit) })),",
    "  hover: (sourceOrOpts, cursor) => __call('typst.hover', __typstArgs(sourceOrOpts, { cursor: Number(cursor || 0) })),",
    "  definition: (sourceOrOpts, cursor) => __call('typst.definition', __typstArgs(sourceOrOpts, { cursor: Number(cursor || 0) })),",
    "  initTemplate: (spec, targetDir) => __call('typst.initTemplate', { spec: String(spec || ''), targetDir: targetDir || null }, 60000),",
    "};",
    "const __api = {",
    "  vault: {",
    "    query: (sql, params) => __call('vault.query', { sql, params: params || [] }),",
    "    pages: __pages,",
    "    page: (path) => __call('vault.page', { path }),",
    "    tasks: __tasks,",
    "    headings: __headings,",
    "    tags: async () => __wrap(await __call('vault.tags', {})),",
    "    folders: async () => __wrap(await __call('vault.folders', {})),",
    "  },",
    "  pages: __pages,",
    "  page: (path) => __call('vault.page', { path }),",
    "  tasks: __tasks,",
    "  headings: __headings,",
    "  tags: async () => __wrap(await __call('vault.tags', {})),",
    "  folders: async () => __wrap(await __call('vault.folders', {})),",
    "  db: __db,",
    "  typst: __typst,",
    "  current: () => __call('note.current', {}),",
    `  currentNote: () => (${note}),`,
    "  on: __on,",
    "  onNote: __onNote,",
    "  onProperty: __onProperty,",
    "  onTag: __onTag,",
    "  onDb: __onDb,",
    "  onTable: __onTable,",
    "  onColumn: __onColumn,",
    "  notebook: { define: __nbDefine, export: __nbDefine, call: (name, ...args) => __nbCall(name, args) },",
    "};",
    "window.riddlenote = __api;",
    "window.riddle = __api;",
    "})();",
  ].join("\n");
}

function extractTopLevelFnNames(code: string): string[] {
  const names: string[] = [];
  const re = /(?:^|[;\n])\s*(?:async\s+)?function\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*\(/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(code)) !== null) {
    if (!names.includes(m[1])) names.push(m[1]);
  }
  return names;
}

/** Build the sandboxed-iframe document for a `js:` block/inline expression. */
export function riddleSrcdoc(
  userCode: string,
  currentPath: string,
  expr = false,
  notebookId?: string
): string {
  const safeCode = (expr ? `return (${userCode})` : userCode).replaceAll("</script", "<\\/script");
  const exportedFns = expr ? [] : extractTopLevelFnNames(userCode);
  const exportLines =
    notebookId && exportedFns.length
      ? exportedFns
          .map((n) => `  if (typeof ${n} === 'function') window.riddlenote.notebook.define(${JSON.stringify(n)}, ${n});`)
          .join("\n")
      : "";
  const note = JSON.stringify({ path: currentPath });
  const shim = [
    buildRiddlenoteShimScript(currentPath, { notebookId }),
    "let __viewed = false;",
    "function __view(kind, data) { __viewed = true;",
    "  const payload = Object.assign({ type: 'rn-riddle-view', kind }, data);",
    "  try { parent.postMessage(JSON.parse(JSON.stringify(payload)), '*'); }",
    "  catch (e) { parent.postMessage({ type: 'rn-riddle-view', kind: 'error', text: 'view() failed: ' + String(e) }, '*'); } }",
    "window.riddlenote.view = {",
    "  table: (headers, rows) => __view('table', { headers, rows }),",
    "  list: (items) => __view('list', { items }),",
    "  header: (level, text) => __view('header', { level, text: String(text) }),",
    "  text: (s) => __view('text', { text: String(s) }),",
    "  markdown: (s) => __view('markdown', { text: String(s) }),",
    "  html: (s) => __view('text', { text: String(s) }),",
    "};",
    "(async () => { try {",
    `  const __r = await (async () => { ${safeCode}\n${exportLines} })();`,
    "  if (!__viewed && __r !== undefined) {",
    "    if (__r && typeof __r === 'object' && Array.isArray(__r.rows)) {",
    "      __view('table', { headers: __r.columns || [], rows: __r.rows });",
    "    } else if (Array.isArray(__r) && __r.length && __r[0] && typeof __r[0] === 'object' && !Array.isArray(__r[0])) {",
    "      const headers = Object.keys(__r[0]);",
    "      __view('table', { headers, rows: __r.map((o) => headers.map((h) => o[h])) });",
    "    } else if (Array.isArray(__r)) { __view('list', { items: __r }); }",
    "    else __view('text', { text: String(__r) });",
    "  }",
    "} catch (e) { const msg = e && typeof e === 'object' ? ((e.name ? e.name + ': ' : '') + (e.message || String(e))) : String(e); const st = e && e.stack ? String(e.stack) : ''; __view('error', { text: st && st.indexOf(e && e.message ? e.message : '__never__') === -1 ? msg + '\\n' + st : (st || msg) }); } })();",
  ].join("\n");
  void note;
  return `<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0;font:14px system-ui"><script>${shim}<\/script></body></html>`;
}

export function queryResultTable(res: DbQueryResult): HTMLElement {
  const scroll = document.createElement("div");
  scroll.className = "rn-sql-table-scroll";
  scroll.tabIndex = 0;

  const table = document.createElement("table");
  table.className = "rn-sql-table";
  const colgroup = document.createElement("colgroup");
  const widths = res.columns.map((colName, i) => {
    let maxLen = String(colName).length;
    for (const row of res.rows.slice(0, 200)) {
      const text = formatDbValue(row[i]);
      for (const line of text.split("\n")) maxLen = Math.max(maxLen, line.length);
    }
    return Math.max(96, Math.min(360, Math.min(maxLen, 46) * 7.4 + 28));
  });
  const autoWidths = [...widths];
  const cols: HTMLTableColElement[] = widths.map((w) => {
    const c = document.createElement("col");
    c.style.width = `${w}px`;
    colgroup.appendChild(c);
    return c;
  });
  table.appendChild(colgroup);
  const resizeAll = () => {
    const total = widths.reduce((sum, w) => sum + w, 0);
    table.style.width = `${total}px`;
  };
  resizeAll();

  const thead = document.createElement("thead");
  const headRow = document.createElement("tr");
  for (let i = 0; i < res.columns.length; i++) {
    const th = document.createElement("th");
    const label = document.createElement("span");
    label.className = "rn-sql-colhead";
    label.textContent = res.columns[i];
    th.appendChild(label);
    const handle = document.createElement("span");
    handle.className = "rn-sql-resize";
    handle.setAttribute("role", "separator");
    handle.setAttribute("aria-orientation", "vertical");
    handle.addEventListener("mousedown", (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      e.stopPropagation();
      const startX = e.clientX;
      const startW = widths[i];
      document.body.classList.add("rn-col-resizing");
      const onMove = (ev: MouseEvent) => {
        widths[i] = Math.max(72, Math.round(startW + ev.clientX - startX));
        cols[i].style.width = `${widths[i]}px`;
        resizeAll();
      };
      const onUp = () => {
        document.body.classList.remove("rn-col-resizing");
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
      };
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
    });
    handle.addEventListener("dblclick", (e) => {
      e.preventDefault();
      e.stopPropagation();
      widths[i] = autoWidths[i];
      cols[i].style.width = `${widths[i]}px`;
      resizeAll();
    });
    th.appendChild(handle);
    headRow.appendChild(th);
  }
  thead.appendChild(headRow);
  table.appendChild(thead);

  const tbody = document.createElement("tbody");
  for (const row of res.rows) {
    const tr = document.createElement("tr");
    for (const cell of row) {
      const td = document.createElement("td");
      td.textContent = formatDbValue(cell);
      tr.appendChild(td);
    }
    tbody.appendChild(tr);
  }
  table.appendChild(tbody);
  scroll.appendChild(table);

  // Preview-mode table interaction: select a range of cells and copy as TSV.
  let selecting = false;
  let sel: { r0: number; c0: number; r1: number; c1: number } | null = null;
  const allCell = (target: EventTarget | null): HTMLTableCellElement | null => {
    const el = target instanceof Element ? target : null;
    if (!el || el.closest(".rn-sql-resize")) return null;
    const cell = el.closest<HTMLTableCellElement>("th, td");
    return cell && table.contains(cell) ? cell : null;
  };
  const cellPos = (cell: HTMLTableCellElement) => {
    const tr = cell.parentElement as HTMLTableRowElement | null;
    if (!tr) return null;
    const rowsArr = Array.from(table.rows);
    const r = rowsArr.indexOf(tr);
    const c = Array.from(tr.cells).indexOf(cell);
    return r >= 0 && c >= 0 ? { r, c } : null;
  };
  const clearSelection = () => {
    for (const el of table.querySelectorAll(".rn-sql-selected")) {
      el.classList.remove("rn-sql-selected");
    }
  };
  const applySelection = () => {
    clearSelection();
    if (!sel) return;
    const r0 = Math.min(sel.r0, sel.r1);
    const r1 = Math.max(sel.r0, sel.r1);
    const c0 = Math.min(sel.c0, sel.c1);
    const c1 = Math.max(sel.c0, sel.c1);
    sel = { r0, c0, r1, c1 };
    for (let r = r0; r <= r1; r++) {
      const tr = table.rows[r];
      if (!tr) continue;
      for (let c = c0; c <= c1; c++) tr.cells[c]?.classList.add("rn-sql-selected");
    }
  };
  const copySelection = (): string => {
    if (!sel) return "";
    const lines: string[] = [];
    for (let r = sel.r0; r <= sel.r1; r++) {
      const tr = table.rows[r];
      if (!tr) continue;
      const cells: string[] = [];
      for (let c = sel.c0; c <= sel.c1; c++) {
        cells.push((tr.cells[c]?.textContent ?? "").trim());
      }
      lines.push(cells.join("\t"));
    }
    const text = lines.join("\n");
    if (text) {
      try {
        void navigator.clipboard?.writeText(text);
      } catch {
        // clipboard unavailable
      }
    }
    return text;
  };
  table.addEventListener("mousedown", (e) => {
    if (e.button !== 0) return;
    const cell = allCell(e.target);
    if (!cell) return;
    const pos = cellPos(cell);
    if (!pos) return;
    e.preventDefault();
    scroll.focus({ preventScroll: true });
    selecting = true;
    sel = { r0: pos.r, c0: pos.c, r1: pos.r, c1: pos.c };
    applySelection();
    const onMove = (ev: MouseEvent) => {
      if (!selecting) return;
      const over = allCell(document.elementFromPoint(ev.clientX, ev.clientY));
      if (!over) return;
      const p = cellPos(over);
      if (!p || !sel) return;
      sel = { r0: sel.r0, c0: sel.c0, r1: p.r, c1: p.c };
      applySelection();
    };
    const onUp = () => {
      selecting = false;
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  });
  scroll.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "c" && sel) {
      e.preventDefault();
      copySelection();
    }
  });
  scroll.addEventListener("copy", (e) => {
    if (!sel) return;
    const text = copySelection();
    if (!text) return;
    e.preventDefault();
    e.clipboardData?.setData("text/plain", text);
  });

  return scroll;
}

export function renderRiddleViewInto(container: HTMLElement, data: Record<string, unknown>) {
  const kind = String(data.kind ?? "text");
  if (kind === "table") {
    const headers = (Array.isArray(data.headers) ? data.headers : []) as unknown[];
    const rowsData = (Array.isArray(data.rows) ? data.rows : []) as unknown[][];
    container.replaceChildren(
      queryResultTable({ columns: headers.map((h) => formatDbValue(h)), rows: rowsData, truncated: false })
    );
  } else if (kind === "list") {
    const ul = document.createElement("ul");
    for (const item of (Array.isArray(data.items) ? data.items : []) as unknown[]) {
      const li = document.createElement("li");
      li.textContent = formatDbValue(item);
      ul.appendChild(li);
    }
    container.replaceChildren(ul);
  } else if (kind === "header") {
    const level = Math.min(6, Math.max(1, Number(data.level) || 2));
    const h = document.createElement(`h${level}`);
    h.textContent = String(data.text ?? "");
    container.replaceChildren(h);
  } else if (kind === "markdown") {
    const div = document.createElement("div");
    div.innerHTML = renderMarkdownToHtml(String(data.text ?? "")).html;
    container.replaceChildren(div);
  } else if (kind === "error") {
    const div = document.createElement("div");
    div.className = "rn-sql-error";
    div.textContent = String(data.text ?? "error");
    container.replaceChildren(div);
  } else {
    const div = document.createElement("div");
    div.textContent = String(data.text ?? "");
    container.replaceChildren(div);
  }
}

// ---------------------------------------------------------------------------
// host dispatch (postMessage from the sandboxed iframe)
// ---------------------------------------------------------------------------

export interface RiddleHostOptions {
  vaultPath: string;
  relPath: string;
  vaultEntries: VaultEntry[];
}

/**
 * Parse an optional leading `db(filename)` directive from an inline or fenced `sql:` body.
 * Examples:
 *   `db(timelog.rdb) SELECT * FROM entries`
 *   `db("folder/tasks.rdb")\nSELECT * FROM tasks`
 */
export function parseSqlTarget(raw: string): { db: string | null; sql: string } {
  const trimmed = raw.trim();
  const m = trimmed.match(/^db\(\s*(?:"([^"]+)"|'([^']+)'|([^)\s]+))\s*\)\s*([\s\S]*)$/i);
  if (!m) {
    return { db: null, sql: trimmed };
  }
  const db = (m[1] ?? m[2] ?? m[3] ?? "").trim();
  const sql = (m[4] ?? "").trim();
  return { db: db || null, sql };
}

/** Resolve a `.rdb` database reference (relative path, filename, or stem) to an absolute path. */
export function resolveVaultDbAbsolutePath(
  vaultPath: string,
  vaultEntries: VaultEntry[],
  ref: unknown
): string {
  const wanted = String(ref ?? "").trim();
  const extra = Array.from(createdDbPaths.get(vaultPath) ?? []).map((relPath) => ({
    relPath,
    isDir: false,
  }));
  const seen = new Set<string>();
  const dbs = [...vaultEntries, ...extra].filter((e) => {
    if (e.isDir || !e.relPath.toLowerCase().endsWith(".rdb")) return false;
    const key = e.relPath.toLowerCase();
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
  const found =
    dbs.find((e) => e.relPath === wanted) ??
    dbs.find((e) => e.relPath.toLowerCase() === wanted.toLowerCase()) ??
    dbs.find((e) => {
      const base = e.relPath.split("/").pop() ?? "";
      return (
        base.toLowerCase() === wanted.toLowerCase() ||
        base.replace(/\.rdb$/i, "").toLowerCase() === wanted.toLowerCase()
      );
    });
  if (!found) {
    const available = dbs.map((e) => e.relPath).join(", ") || "(none in vault)";
    throw new Error(`database not found: ${wanted || "(empty)"} — available: ${available}`);
  }
  return dbAbsolutePath(vaultPath, found.relPath);
}

/** Execute a `sql:` block/inline query against either a targeted `.rdb` file or the vault index. */
export async function executeSqlQuery(
  vaultPath: string,
  vaultEntries: VaultEntry[],
  rawCode: string,
  params: unknown[] = []
): Promise<DbQueryResult> {
  const { db, sql } = parseSqlTarget(rawCode);
  if (!sql) {
    throw new Error("SQL query is empty");
  }
  if (db) {
    const absPath = resolveVaultDbAbsolutePath(vaultPath, vaultEntries, db);
    return dbQuery(absPath, sql, params);
  }
  return vaultQuery(buildVaultTables(getActiveVaultIndex()), sql, params);
}

export function createRiddleHost(opts: RiddleHostOptions) {
  const index = () => getActiveVaultIndex();
  const resolveDbPath = (ref: unknown) =>
    resolveVaultDbAbsolutePath(opts.vaultPath, opts.vaultEntries, ref);

  async function handle(method: string, args: Record<string, unknown>): Promise<unknown> {
    const idx = index();
    switch (method) {
      case "vault.query":
        return vaultQuery(
          buildVaultTables(idx),
          String(args.sql ?? ""),
          Array.isArray(args.params) ? args.params : []
        );
      case "vault.pages":
        if (!idx) throw new Error("vault index unavailable");
        return queryPages(idx, args.filter);
      case "vault.page": {
        if (!idx) throw new Error("vault index unavailable");
        return resolvePage(idx, String(args.path ?? ""));
      }
      case "vault.tasks":
        if (!idx) throw new Error("vault index unavailable");
        return queryTasks(idx, args.filter);
      case "vault.headings":
        if (!idx) throw new Error("vault index unavailable");
        return queryHeadings(idx, args.filter);
      case "vault.tags":
        if (!idx) throw new Error("vault index unavailable");
        return tagsSummary(idx);
      case "vault.folders":
        if (!idx) throw new Error("vault index unavailable");
        return foldersSummary(idx);
      case "note.current":
        return idx ? pageObject(idx, opts.relPath) : { path: opts.relPath };
      case "db.create": {
        const rel = normalizeDbCreateRel(args.path);
        const abs = dbAbsolutePath(opts.vaultPath, rel);
        const id = await dbCreate(abs);
        let set = createdDbPaths.get(opts.vaultPath);
        if (!set) {
          set = new Set();
          createdDbPaths.set(opts.vaultPath, set);
        }
        set.add(rel);
        return { path: rel, id };
      }
      case "db.createTable":
      case "db.addTable":
        return dbAddTable(
          resolveDbPath(args.db),
          String(args.name ?? ""),
          Array.isArray(args.columns)
            ? (args.columns as Array<{ name: string; kind: string }>)
            : []
        );
      case "db.addColumn":
        return dbAddColumn(
          resolveDbPath(args.db),
          String(args.table ?? ""),
          String(args.name ?? ""),
          String(args.kind ?? "text"),
          typeof args.targetTable === "string" ? args.targetTable : null,
          typeof args.targetColumn === "string" ? args.targetColumn : null
        );
      case "db.renameTable":
        return dbRenameTable(
          resolveDbPath(args.db),
          String(args.table ?? ""),
          String(args.newName ?? "")
        );
      case "db.dropTable":
        return dbDropTable(resolveDbPath(args.db), String(args.table ?? ""));
      case "db.insertRow":
        return dbInsertRow(
          resolveDbPath(args.db),
          String(args.table ?? ""),
          (args.values as Record<string, unknown>) ?? {}
        );
      case "db.updateRow":
        return dbUpdateCells(
          resolveDbPath(args.db),
          String(args.table ?? ""),
          String(args.rowId ?? ""),
          (args.values as Record<string, unknown>) ?? {}
        );
      case "db.deleteRow":
        return dbDeleteRow(
          resolveDbPath(args.db),
          String(args.table ?? ""),
          String(args.rowId ?? "")
        );
      case "db.query":
        return dbQuery(
          resolveDbPath(args.db),
          String(args.sql ?? ""),
          Array.isArray(args.params) ? args.params : []
        );
      case "db.exec":
        return dbExec(
          resolveDbPath(args.db),
          String(args.sql ?? ""),
          Array.isArray(args.params) ? args.params : []
        );
      case "db.tables":
        return dbOpenSchema(resolveDbPath(args.db));
      case "db.rows": {
        const page = await dbListRows(
          resolveDbPath(args.db),
          String(args.table ?? ""),
          typeof args.limit === "number" ? args.limit : 200,
          typeof args.after === "string" ? args.after : null
        );
        const nameById = new Map(page.columns.map((c) => [c.columnId, c.name]));
        return {
          columns: page.columns.map((c) => c.name),
          nextCursor: page.nextCursor,
          rows: page.rows.map((r) => {
            const out: Record<string, unknown> = { rowId: r.rowId };
            for (const [colId, v] of Object.entries(r.values)) {
              out[nameById.get(colId) ?? colId] = plainDbCellValue(v);
            }
            return out;
          }),
        };
      }
      case "typst.render": {
        const rel = resolveVaultRelInput(args.path, opts.relPath);
        const src = typeof args.source === "string" ? args.source : null;
        const autoFetch = args.autoFetchPackages !== false;
        return typstRenderSvg(opts.vaultPath, rel, src, autoFetch);
      }
      case "typst.exportPdf": {
        const rel = resolveVaultRelInput(args.path, opts.relPath);
        const src = typeof args.source === "string" ? args.source : null;
        const outRel = normalizeVaultOutRel(args.outPath);
        const outAbs = dbAbsolutePath(opts.vaultPath, outRel);
        const autoFetch = args.autoFetchPackages !== false;
        return typstExportPdf(opts.vaultPath, rel, src, outAbs, autoFetch);
      }
      case "typst.exportSvg": {
        const rel = resolveVaultRelInput(args.path, opts.relPath);
        const src = typeof args.source === "string" ? args.source : null;
        const outRel = normalizeVaultOutRel(args.outPath);
        const outAbs = dbAbsolutePath(opts.vaultPath, outRel);
        const autoFetch = args.autoFetchPackages !== false;
        return typstExportSvg(opts.vaultPath, rel, src, outAbs, autoFetch);
      }
      case "typst.format":
        return typstFormat(String(args.source ?? ""));
      case "typst.complete": {
        const rel = resolveVaultRelInput(args.path, opts.relPath);
        const src = typeof args.source === "string" ? args.source : null;
        return typstComplete(
          opts.vaultPath,
          rel,
          src,
          Number(args.cursor ?? 0),
          Boolean(args.explicit)
        );
      }
      case "typst.hover": {
        const rel = resolveVaultRelInput(args.path, opts.relPath);
        const src = typeof args.source === "string" ? args.source : null;
        return typstHover(opts.vaultPath, rel, src, Number(args.cursor ?? 0));
      }
      case "typst.definition": {
        const rel = resolveVaultRelInput(args.path, opts.relPath);
        const src = typeof args.source === "string" ? args.source : null;
        return typstDefinition(opts.vaultPath, rel, src, Number(args.cursor ?? 0));
      }
      case "typst.initTemplate": {
        const spec = String(args.spec ?? "").trim();
        if (!spec) throw new Error("typst.initTemplate requires a package spec");
        const targetDir =
          typeof args.targetDir === "string" && args.targetDir.trim()
            ? normalizeVaultOutRel(args.targetDir)
            : undefined;
        return typstInitTemplate(opts.vaultPath, spec, targetDir);
      }
      default:
        throw new Error(`unknown riddle method: ${method}`);
    }
  }

  return { handle };
}

function resolveSubSpecForVault(
  rawSpec: Record<string, unknown>,
  vaultPath: string,
  vaultEntries: VaultEntry[]
): RiddleSubSpec | null {
  const kind = String(rawSpec.kind ?? "") as RiddleSubSpec["kind"];
  if (!["note", "property", "tag", "db", "table", "column"].includes(kind)) return null;
  const spec: RiddleSubSpec = { kind };
  if (typeof rawSpec.path === "string" && rawSpec.path.trim()) spec.path = rawSpec.path.trim();
  if (typeof rawSpec.folder === "string" && rawSpec.folder.trim()) spec.folder = rawSpec.folder.trim();
  if (typeof rawSpec.property === "string" && rawSpec.property.trim()) spec.property = rawSpec.property.trim();
  if (typeof rawSpec.tag === "string" && rawSpec.tag.trim()) spec.tag = rawSpec.tag.trim();
  if (typeof rawSpec.includeNoteUpdates === "boolean") spec.includeNoteUpdates = rawSpec.includeNoteUpdates;
  if (typeof rawSpec.table === "string" && rawSpec.table.trim()) spec.table = rawSpec.table.trim();
  if (typeof rawSpec.column === "string" && rawSpec.column.trim()) spec.column = rawSpec.column.trim();
  if (typeof rawSpec.db === "string" && rawSpec.db.trim()) {
    const raw = rawSpec.db.trim().replace(/^\/+/, "");
    const lower = raw.toLowerCase();
    const withExt = lower.endsWith(".rdb") ? raw : `${raw}.rdb`;
    const match = vaultEntries.find(
      (e) =>
        !e.isDir &&
        e.ext === "rdb" &&
        (e.relPath.toLowerCase() === lower ||
          e.relPath.toLowerCase() === withExt.toLowerCase() ||
          e.name.toLowerCase() === lower ||
          e.name.toLowerCase() === withExt.toLowerCase())
    );
    spec.dbPath = dbAbsolutePath(vaultPath, match ? match.relPath : withExt);
  }
  return spec;
}

function handleSubscriptionMessage(
  ctx: IframeContext | undefined,
  data: Record<string, unknown>,
  source: Window | null
): boolean {
  if (!source) return false;
  if (data.type === "rn-riddle-unsub-all") {
    riddleEventBus.disposeWindow(source);
    return true;
  }
  if (data.type === "rn-riddle-unsub" && typeof data.subId === "string") {
    riddleEventBus.unsubscribeForWindow(source, data.subId);
    return true;
  }
  if (data.type === "rn-riddle-sub" && typeof data.subId === "string" && data.spec && typeof data.spec === "object") {
    if (!ctx) return false;
    const spec = resolveSubSpecForVault(
      data.spec as Record<string, unknown>,
      ctx.vaultPath,
      ctx.vaultEntries ?? []
    );
    if (spec) {
      if (spec.kind === "db" || spec.kind === "table" || spec.kind === "column") ensureDbEventBridge();
      riddleEventBus.subscribeForWindow(source, data.subId, spec);
    }
    return true;
  }
  return false;
}

setRiddleBridgeHandler({
  buildShim: buildRiddlenoteShimScript,
  handleCall: (ctx: IframeContext, method: string, args: Record<string, unknown>) =>
    createRiddleHost({
      vaultPath: ctx.vaultPath,
      relPath: ctx.baseRelPath,
      vaultEntries: ctx.vaultEntries ?? [],
    }).handle(method, args),
  handleNotebookMessage,
  handleSubscriptionMessage,
});

// ---------------------------------------------------------------------------
// inline exec mounting (tables, inline code spans)
// ---------------------------------------------------------------------------

export interface RiddleExecContext {
  vaultPath: string;
  relPath: string;
  allowJs: boolean;
  vaultEntries: VaultEntry[];
}

/**
 * Run an inline `sql:` / `js:` expression into `target`, refreshing when the
 * vault index changes. Returns a cleanup that detaches listeners/timers.
 */
export function mountRiddleExec(
  target: HTMLElement,
  kind: "sql" | "js",
  code: string,
  opts: RiddleExecContext,
  onAfter?: () => void
): () => void {
  let cancelled = false;
  let detachHost: (() => void) | null = null;
  let refreshTimer: ReturnType<typeof setTimeout> | null = null;

  const render = () => {
    if (cancelled) return;
    detachHost?.();
    detachHost = null;
    if (kind === "sql") {
      target.textContent = "…";
      void (async () => {
        try {
          const res = await executeSqlQuery(opts.vaultPath, opts.vaultEntries, code);
          if (cancelled) return;
          renderSqlQueryResult(target, res, true);
        } catch (e) {
          if (cancelled) return;
          target.classList.add("rn-sql-error");
          target.textContent = String(e);
        }
        onAfter?.();
      })();
      return;
    }
    if (!opts.allowJs) {
      target.classList.add("rn-sql-error");
      target.textContent = "(js disabled)";
      onAfter?.();
      return;
    }
    target.replaceChildren();
    const iframe = document.createElement("iframe");
    iframe.className = "rn-js-frame";
    iframe.setAttribute("sandbox", "allow-scripts");
    iframe.title = "js inline";
    iframe.style.height = "1px";
    iframe.style.opacity = "0";
    iframe.srcdoc = riddleSrcdoc(code, opts.relPath, true);
    const resultBox = document.createElement("span");
    resultBox.className = "rn-js-result";
    target.append(iframe, resultBox);
    detachHost = attachRiddleIframe(iframe, opts, (d) => {
      if (cancelled) return;
      renderRiddleViewInto(resultBox, d);
      onAfter?.();
    });
  };

  render();
  const scheduleRefresh = () => {
    if (refreshTimer) clearTimeout(refreshTimer);
    refreshTimer = setTimeout(() => {
      if (cancelled) return;
      render();
      onAfter?.();
    }, 300);
  };
  const unsub = subscribeVaultContentChanges(scheduleRefresh);
  const unsubDb = subscribeDbChanges(scheduleRefresh);

  return () => {
    cancelled = true;
    detachHost?.();
    detachHost = null;
    if (refreshTimer) clearTimeout(refreshTimer);
    unsub();
    unsubDb();
  };
}

// ---------------------------------------------------------------------------
// shared exec plumbing (reading preview blocks, live-preview widgets, tables)
// ---------------------------------------------------------------------------

/**
 * Route one sandboxed riddle iframe's messages to a host: `rn-riddle-call`
 * requests are answered via postMessage, `rn-riddle-view` payloads go to
 * `onView`. Returns a detach function removing the window listener.
 */
export function attachRiddleIframe(
  iframe: HTMLIFrameElement,
  opts: { vaultPath: string; relPath: string; vaultEntries: VaultEntry[] },
  onView: (data: Record<string, unknown>) => void
): () => void {
  const host = createRiddleHost(opts);
  const handler = (event: MessageEvent) => {
    if (event.source !== iframe.contentWindow) return;
    const d = event.data as Record<string, unknown> | null;
    if (!d || typeof d !== "object") return;
    if (d.type === "rn-riddle-call") {
      void (async () => {
        try {
          const result = await host.handle(String(d.method ?? ""), d);
          iframe.contentWindow?.postMessage(
            { type: "rn-riddle-response", id: d.id, result },
            "*"
          );
        } catch (e) {
          iframe.contentWindow?.postMessage(
            { type: "rn-riddle-response", id: d.id, error: String(e) },
            "*"
          );
        }
      })();
    } else if (d.type === "rn-riddle-sub" || d.type === "rn-riddle-unsub" || d.type === "rn-riddle-unsub-all") {
      handleSubscriptionMessage(
        { vaultPath: opts.vaultPath, baseRelPath: opts.relPath, vaultEntries: opts.vaultEntries },
        d,
        iframe.contentWindow
      );
    } else if (d.type === "rn-riddle-view") {
      onView(d);
    }
  };
  window.addEventListener("message", handler);
  return () => {
    window.removeEventListener("message", handler);
    riddleEventBus.disposeWindow(iframe.contentWindow);
  };
}

/**
 * Render a vault-query result into a container: a single-cell result as
 * plain text when `singleAsText`, otherwise a result table plus the
 * truncation note. Error rendering stays with each caller.
 */
export function renderSqlQueryResult(
  container: HTMLElement,
  res: DbQueryResult,
  singleAsText: boolean
): void {
  if (singleAsText && res.rows.length === 1 && res.rows[0].length === 1) {
    container.replaceChildren(document.createTextNode(formatDbValue(res.rows[0][0])));
    return;
  }
  container.replaceChildren(queryResultTable(res));
  if (res.truncated) {
    const note = document.createElement("div");
    note.className = "rn-sql-note";
    note.textContent = "… (result truncated)";
    container.appendChild(note);
  }
}

export interface RiddleBlockHydrationOptions {
  vaultPath: string;
  relPath: string;
  allowJs: boolean;
  vaultEntries: VaultEntry[];
  notebookId?: string;
}

/**
 * Hydrate every unclaimed `sql:`/`js:` block (fenced or inline) under `el`
 * for the reading preview. Returns a cleanup detaching the js listeners.
 * Blocks inside embedded notes are deliberately not handled here — the
 * embeds pipeline has never run exec fences, and that omission is
 * preserved.
 */
export function hydrateRiddleBlocks(
  el: HTMLElement,
  opts: RiddleBlockHydrationOptions
): () => void {
  const detachFns: Array<() => void> = [];

  const sqlTargets: Array<{ block: HTMLElement; inline: boolean; src: string }> = [];
  const sqlBlocks = el.querySelectorAll<HTMLElement>(
    "[data-rn-sql]:not([data-rn-done]), [data-rn-sql-inline]:not([data-rn-done])"
  );
  for (const block of sqlBlocks) {
    block.dataset.rnDone = "true";
    const inline = block.hasAttribute("data-rn-sql-inline");
    const src =
      block.querySelector(".rn-sql-src-inline, .rn-sql-src")?.textContent ?? "";
    sqlTargets.push({ block, inline, src });
  }
  const runAllSql = async () => {
    for (const { block, inline, src } of sqlTargets) {
      if (!block.isConnected) continue;
      try {
        const res = await executeSqlQuery(opts.vaultPath, opts.vaultEntries, src);
        if (!block.isConnected) continue;
        renderSqlQueryResult(block, res, inline);
      } catch (e) {
        if (!block.isConnected) continue;
        const errBox = document.createElement("div");
        errBox.className = "rn-sql-error";
        errBox.textContent = String(e);
        const pre = document.createElement("pre");
        pre.className = inline ? "rn-sql-src-inline" : "rn-sql-src";
        pre.textContent = src;
        block.replaceChildren(errBox, pre);
      }
    }
  };
  void runAllSql();
  if (sqlTargets.length > 0) {
    let sqlTimer: ReturnType<typeof setTimeout> | null = null;
    const scheduleSqlRefresh = () => {
      if (sqlTimer) clearTimeout(sqlTimer);
      sqlTimer = setTimeout(() => {
        void runAllSql();
      }, 300);
    };
    const unsubVault = subscribeVaultContentChanges(scheduleSqlRefresh);
    const unsubDb = subscribeDbChanges(scheduleSqlRefresh);
    detachFns.push(() => {
      if (sqlTimer) clearTimeout(sqlTimer);
      unsubVault();
      unsubDb();
    });
  }

  const blocks = el.querySelectorAll<HTMLElement>(
    "[data-rn-js]:not([data-rn-done]), [data-rn-js-inline]:not([data-rn-done])"
  );
  for (const block of blocks) {
    block.dataset.rnDone = "true";
    const inline = block.hasAttribute("data-rn-js-inline");
    const code = block.querySelector(".rn-js-src-inline, .rn-js-src")?.textContent ?? "";
    if (!opts.allowJs) {
      const note = document.createElement("span");
      note.className = "rn-sql-error";
      note.textContent = "JavaScript is disabled in Settings → Security (js: blocks are shown as code).";
      const pre = document.createElement("pre");
      pre.className = inline ? "rn-js-src-inline" : "rn-js-src";
      pre.textContent = code;
      block.replaceChildren(note, pre);
      continue;
    }
    const iframe = document.createElement("iframe");
    iframe.className = "rn-js-frame";
    iframe.setAttribute("sandbox", "allow-scripts");
    iframe.title = "js block";
    iframe.style.height = "1px";
    iframe.style.opacity = "0.01";
    iframe.srcdoc = riddleSrcdoc(code, opts.relPath, inline, opts.notebookId);
    const result = document.createElement(inline ? "span" : "div");
    result.className = "rn-js-result";
    block.replaceChildren(iframe, result);
    detachFns.push(
      attachRiddleIframe(
        iframe,
        { vaultPath: opts.vaultPath, relPath: opts.relPath, vaultEntries: opts.vaultEntries },
        (d) => renderRiddleViewInto(result, d)
      )
    );
  }

  return () => {
    for (const detach of detachFns) detach();
  };
}
