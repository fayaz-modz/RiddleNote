import { riddleEventBus, type RiddleDbEvent } from "$lib/markdown/riddleEvents";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/** Frontend API for syncable SQLite `.rdb` databases (see SQLITE_SYNC_PLAN.md).
 *  The database node id is a stable per-install UUID persisted in
 *  localStorage; P3 sync will bind it to the iroh EndpointId. */

export interface DbColumn {
  columnId: string;
  name: string;
  kind: string;
  ordinal: number;
  targetTableId?: string | null;
  targetColumnId?: string | null;
  indexed?: boolean;
}

export interface DbTable {
  tableId: string;
  name: string;
  dedupMode: string;
  columns: DbColumn[];
}

export interface DbSchema {
  dbId: string;
  tables: DbTable[];
}

export interface DbRowsPage {
  columns: DbColumn[];
  rows: Array<{ rowId: string; values: Record<string, unknown> }>;
  nextCursor: string | null;
}

export interface DbQueryResult {
  columns: string[];
  rows: unknown[][];
  truncated: boolean;
}

export interface DbExecResult {
  affected: number;
  rowIds: string[];
  warnings: string[];
}

export interface VaultTempTable {
  name: string;
  columns: string[];
  rows: Array<Record<string, unknown>>;
}

export function dbNodeId(): string {
  const key = "rn:db-node-id";
  let id: string | null = null;
  try {
    id = localStorage.getItem(key);
  } catch {
    id = null;
  }
  if (!id) {
    id =
      typeof crypto !== "undefined" && "randomUUID" in crypto
        ? crypto.randomUUID()
        : `node-${Date.now()}-${Math.random().toString(36).slice(2)}`;
    try {
      localStorage.setItem(key, id);
    } catch {
      // storage unavailable; id is still stable for this session
    }
  }
  return id;
}

export function dbAbsolutePath(vaultPath: string, relPath: string): string {
  // Windows verbatim paths (\\?\...) disable Win32 slash normalization, so
  // mixing forward slashes into a Windows path makes fs/SQLite report "does not exist".
  if (/^\\\\\?\\/.test(vaultPath) || /^[A-Za-z]:\\/.test(vaultPath)) {
    const base = vaultPath.replace(/[\\/]+$/, "");
    const rel = relPath.replace(/^[\\/]+/, "").replace(/\//g, "\\");
    return `${base}\\${rel}`;
  }
  return `${vaultPath.replace(/\/$/, "")}/${relPath.replace(/^\//, "")}`;
}

// Every DatabaseGrid instance (main tab + note embeds) subscribes here so a
// write in one view refreshes all others showing the same .rdb.
type DbChangeListener = (absPath: string) => void;
const dbChangeListeners = new Set<DbChangeListener>();

export function subscribeDbChanges(fn: DbChangeListener): () => void {
  ensureDbEventBridge();
  dbChangeListeners.add(fn);
  return () => dbChangeListeners.delete(fn);
}

let dbBridgeStarted = false;
export function ensureDbEventBridge() {
  if (dbBridgeStarted || typeof window === "undefined") return;
  dbBridgeStarted = true;
  void listen<{ path?: string }>("db-changed", (ev) => {
    if (ev.payload?.path) notifyDbChanged(ev.payload.path);
  }).catch(() => {
    dbBridgeStarted = false;
  });
  void listen<{ vaultPath?: string; relPath?: string }>("db-synced", (ev) => {
    const vp = ev.payload?.vaultPath;
    const rp = ev.payload?.relPath;
    if (vp && rp) {
      notifyDbChanged(dbAbsolutePath(vp, rp), { action: "sync" });
    } else if (rp) {
      notifyDbChanged(rp);
    }
  }).catch(() => {});
}

export function notifyDbChanged(
  absPath: string,
  meta?: { table?: string; columns?: string[]; action?: RiddleDbEvent["action"] }
) {
  const norm = absPath.replace(/\\/g, "/");
  for (const fn of [...dbChangeListeners]) fn(norm);
  riddleEventBus.emitDbEvent(norm, meta);
}

export function notifyDbFileChanged(paths: string[]) {
  for (const p of paths) {
    if (p.toLowerCase().endsWith(".rdb")) notifyDbChanged(p);
  }
}

export async function dbCreate(path: string): Promise<string> {
  const id = await invoke<string>("db_create", { path, nodeId: dbNodeId() });
  notifyDbChanged(path);
  return id;
}

export async function dbOpenSchema(path: string): Promise<DbSchema> {
  return invoke<DbSchema>("db_open", { path, nodeId: dbNodeId() });
}

export async function dbListRows(
  path: string,
  table: string,
  limit = 200,
  after?: string | null
): Promise<DbRowsPage> {
  return invoke<DbRowsPage>("db_list_rows", {
    path,
    nodeId: dbNodeId(),
    table,
    limit,
    after: after ?? null,
  });
}

export async function dbInsertRow(
  path: string,
  table: string,
  values: Record<string, unknown>
): Promise<string> {
  const id = await invoke<string>("db_insert_row", { path, nodeId: dbNodeId(), table, values });
  notifyDbChanged(path, { table, columns: Object.keys(values), action: "insert" });
  return id;
}

export async function dbUpdateCells(
  path: string,
  table: string,
  rowId: string,
  values: Record<string, unknown>
): Promise<void> {
  await invoke("db_update_cells", {
    path,
    nodeId: dbNodeId(),
    table,
    rowId,
    values,
  });
  notifyDbChanged(path, { table, columns: Object.keys(values), action: "update" });
}

export async function dbDeleteRow(path: string, table: string, rowId: string): Promise<void> {
  await invoke("db_delete_row", { path, nodeId: dbNodeId(), table, rowId });
  notifyDbChanged(path, { table, action: "delete" });
}

export async function dbRestoreRow(path: string, table: string, rowId: string): Promise<void> {
  await invoke("db_restore_row", { path, nodeId: dbNodeId(), table, rowId });
  notifyDbChanged(path, { table, action: "restore" });
}

export async function dbAddColumn(
  path: string,
  table: string,
  name: string,
  kind: string,
  targetTable?: string | null,
  targetColumn?: string | null
): Promise<string> {
  const id = await invoke<string>("db_add_column", {
    path,
    nodeId: dbNodeId(),
    table,
    name,
    kind,
    targetTable: targetTable ?? null,
    targetColumn: targetColumn ?? null,
  });
  notifyDbChanged(path, { table, columns: [name], action: "schema" });
  return id;
}

export async function dbAddTable(
  path: string,
  name: string,
  columns: Array<{ name: string; kind: string }>
): Promise<string> {
  const id = await invoke<string>("db_add_table", {
    path,
    nodeId: dbNodeId(),
    name,
    columns,
    dedupMode: "none",
  });
  notifyDbChanged(path, { table: name, columns: columns.map((c) => c.name), action: "schema" });
  return id;
}

export async function dbRenameTable(
  path: string,
  table: string,
  newName: string
): Promise<void> {
  await invoke("db_rename_table", { path, nodeId: dbNodeId(), table, newName });
  notifyDbChanged(path, { table: newName, action: "schema" });
}

export async function dbDropTable(path: string, table: string): Promise<void> {
  await invoke("db_drop_table", { path, nodeId: dbNodeId(), table });
  notifyDbChanged(path, { table, action: "schema" });
}

export async function dbRenameColumn(
  path: string,
  table: string,
  column: string,
  newName: string
): Promise<void> {
  await invoke("db_rename_column", {
    path,
    nodeId: dbNodeId(),
    table,
    column,
    newName,
  });
  notifyDbChanged(path);
}

export async function dbDropColumn(
  path: string,
  table: string,
  column: string
): Promise<void> {
  await invoke("db_drop_column", { path, nodeId: dbNodeId(), table, column });
  notifyDbChanged(path, { table, columns: [column], action: "schema" });
}

export async function dbSetColumnIndexed(
  path: string,
  table: string,
  column: string,
  indexed: boolean
): Promise<void> {
  await invoke("db_set_column_indexed", { path, nodeId: dbNodeId(), table, column, indexed });
  notifyDbChanged(path);
}

export async function dbQuery(
  path: string,
  sql: string,
  params: unknown[] = []
): Promise<DbQueryResult> {
  return invoke<DbQueryResult>("db_query", { path, nodeId: dbNodeId(), sql, params });
}

export async function dbExec(
  path: string,
  sql: string,
  params: unknown[] = []
): Promise<DbExecResult> {
  const res = await invoke<DbExecResult>("db_exec", { path, nodeId: dbNodeId(), sql, params });
  notifyDbChanged(path);
  return res;
}

export async function vaultQuery(
  tables: VaultTempTable[],
  sql: string,
  params: unknown[] = []
): Promise<DbQueryResult> {
  return invoke<DbQueryResult>("vault_query", { tables, sql, params });
}

/** Human display text for a cell value coming back from the Rust layer. */
export function formatDbValue(v: unknown): string {
  if (v === null || v === undefined) return "";
  if (typeof v === "boolean") return v ? "true" : "false";
  if (typeof v === "number" || typeof v === "string") return String(v);
  if (typeof v === "object") {
    const o = v as Record<string, unknown>;
    if ("$ref_uuid" in o || "$ref" in o) {
      return formatDbValue(o.key ?? o.$ref);
    }
    if ("$bytes" in o) return "(blob)";
    if ("uuid" in o && "key" in o) return formatDbValue(o.key);
    return JSON.stringify(v);
  }
  return String(v);
}

/**
 * Reference values on the wire. The Rust layer encodes a foreign-key
 * reference as `{ $ref_uuid: <target row id>, key: <display key> }` (see
 * `json_input_to_value` in database.rs); that encoding is the sync format
 * and must not change. These helpers are the single frontend statement of
 * it — construction and each consumer's parsing, preserved verbatim.
 */
export function dbRefValue(rowId: string, key: unknown): { $ref_uuid: string; key: unknown } {
  return { $ref_uuid: rowId, key };
}

export function parseDbRefUuid(v: unknown): string | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  return typeof o.$ref_uuid === "string" ? o.$ref_uuid : null;
}

export function parseDbRefKey(v: unknown): unknown {
  if (!v || typeof v !== "object") return v;
  const o = v as Record<string, unknown>;
  if ("key" in o) return o.key;
  if ("$ref" in o) return o.$ref;
  return null;
}

/** Unwrap a cell value for script consumption: refs become their key. */
export function plainDbCellValue(v: unknown): unknown {
  if (v && typeof v === "object") {
    const o = v as Record<string, unknown>;
    if ("$ref_uuid" in o) return o.key ?? null;
    if ("$ref" in o) return o.$ref ?? null;
  }
  return v;
}
