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
import { getActiveVaultIndex } from "./vaultIndex.svelte";
import {
  dbAbsolutePath,
  dbExec,
  dbListRows,
  dbOpenSchema,
  dbQuery,
  formatDbValue,
  vaultQuery,
  type DbQueryResult,
  type VaultTempTable,
} from "$lib/api/database";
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

/** Build the sandboxed-iframe document for a `js:` block/inline expression. */
export function riddleSrcdoc(userCode: string, currentPath: string, expr = false): string {
  const safeCode = (expr ? `return (${userCode})` : userCode).replaceAll("</script", "<\\/script");
  const note = JSON.stringify({ path: currentPath });
  const shim = [
    "let __seq = 0; const __pending = new Map();",
    "window.addEventListener('message', (e) => { const d = e.data || {};",
    "  if (d.type === 'rn-riddle-response' && __pending.has(d.id)) {",
    "    const p = __pending.get(d.id); __pending.delete(d.id);",
    "    if (d.error) p.reject(new Error(d.error)); else p.resolve(d.result); } });",
    "function __call(method, args) { const id = ++__seq;",
    "  return new Promise((resolve, reject) => { __pending.set(id, { resolve, reject });",
    "    parent.postMessage(Object.assign({ type: 'rn-riddle-call', id, method }, args), '*');",
    "    setTimeout(() => { if (__pending.has(id)) { __pending.delete(id);",
    "      reject(new Error('riddle query timed out')); } }, 8000); }); }",
    "let __viewed = false;",
    "function __view(kind, data) { __viewed = true;",
    "  const payload = Object.assign({ type: 'rn-riddle-view', kind }, data);",
    "  parent.postMessage(payload, '*'); }",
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
    "  rows: async (table, limit) => { const p = await __call('db.rows', { db: name, table, limit: limit || 1000, after: null });",
    "    return __wrap(p.rows); },",
    "  table: (table) => ({ rows: async (limit) => {",
    "    const p = await __call('db.rows', { db: name, table, limit: limit || 1000, after: null });",
    "    return __wrap(p.rows); } }),",
    "}; }",
    "window.riddle = {",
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
    "  current: () => __call('note.current', {}),",
    `  currentNote: () => (${note}),`,
    "  view: {",
    "    table: (headers, rows) => __view('table', { headers, rows }),",
    "    list: (items) => __view('list', { items }),",
    "    header: (level, text) => __view('header', { level, text: String(text) }),",
    "    text: (s) => __view('text', { text: String(s) }),",
    "    markdown: (s) => __view('markdown', { text: String(s) }),",
    "    html: (s) => __view('text', { text: String(s) }),",
    "  },",
    "};",
    "(async () => { try {",
    `  const __r = await (async () => { ${safeCode} })();`,
    "  if (!__viewed && __r !== undefined) {",
    "    if (__r && typeof __r === 'object' && Array.isArray(__r.rows)) {",
    "      __view('table', { headers: __r.columns || [], rows: __r.rows });",
    "    } else if (Array.isArray(__r) && __r.length && __r[0] && typeof __r[0] === 'object' && !Array.isArray(__r[0])) {",
    "      const headers = Object.keys(__r[0]);",
    "      __view('table', { headers, rows: __r.map((o) => headers.map((h) => o[h])) });",
    "    } else if (Array.isArray(__r)) { __view('list', { items: __r }); }",
    "    else __view('text', { text: String(__r) });",
    "  }",
    "} catch (e) { __view('error', { text: String((e && e.stack) || e) }); } })();",
  ].join("\n");
  return `<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0;font:14px system-ui"><script>${shim}<\/script></body></html>`;
}

export function queryResultTable(res: DbQueryResult): HTMLElement {
  const table = document.createElement("table");
  table.className = "rn-sql-table";
  const thead = document.createElement("thead");
  const headRow = document.createElement("tr");
  for (const c of res.columns) {
    const th = document.createElement("th");
    th.textContent = c;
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
  return table;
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

function plainCell(v: unknown): unknown {
  if (v && typeof v === "object") {
    const o = v as Record<string, unknown>;
    if ("$ref_uuid" in o) return o.key ?? null;
    if ("$ref" in o) return o.$ref ?? null;
  }
  return v;
}

export function createRiddleHost(opts: RiddleHostOptions) {
  const index = () => getActiveVaultIndex();

  function resolveDbPath(ref: unknown): string {
    const wanted = String(ref ?? "").trim();
    const dbs = opts.vaultEntries.filter(
      (e) => !e.isDir && e.relPath.toLowerCase().endsWith(".rdb")
    );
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
    return dbAbsolutePath(opts.vaultPath, found.relPath);
  }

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
              out[nameById.get(colId) ?? colId] = plainCell(v);
            }
            return out;
          }),
        };
      }
      default:
        throw new Error(`unknown riddle method: ${method}`);
    }
  }

  return { handle };
}
