import { invoke } from "@tauri-apps/api/core";

/** Frontend API for syncable SQLite `.rdb` databases (see SQLITE_SYNC_PLAN.md).
 *  The database node id is a stable per-install UUID persisted in
 *  localStorage; P3 sync will bind it to the iroh EndpointId. */

export interface DbColumn {
  columnId: string;
  name: string;
  kind: string;
  ordinal: number;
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
  return `${vaultPath.replace(/\/$/, "")}/${relPath.replace(/^\//, "")}`;
}

export async function dbCreate(path: string): Promise<string> {
  return invoke<string>("db_create", { path, nodeId: dbNodeId() });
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
  return invoke<string>("db_insert_row", { path, nodeId: dbNodeId(), table, values });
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
}

export async function dbDeleteRow(path: string, table: string, rowId: string): Promise<void> {
  await invoke("db_delete_row", { path, nodeId: dbNodeId(), table, rowId });
}

export async function dbAddColumn(
  path: string,
  table: string,
  name: string,
  kind: string
): Promise<string> {
  return invoke<string>("db_add_column", {
    path,
    nodeId: dbNodeId(),
    table,
    name,
    kind,
    targetTable: null,
    targetColumn: null,
  });
}

export async function dbAddTable(
  path: string,
  name: string,
  columns: Array<{ name: string; kind: string }>
): Promise<string> {
  return invoke<string>("db_add_table", {
    path,
    nodeId: dbNodeId(),
    name,
    columns,
    dedupMode: "none",
  });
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
  return invoke<DbExecResult>("db_exec", { path, nodeId: dbNodeId(), sql, params });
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
