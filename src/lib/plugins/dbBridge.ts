import { invoke } from "@tauri-apps/api/core";
import { dbAbsolutePath, dbExec, dbQuery } from "$lib/api/database";
import type { PluginDbApi, PluginDbExecResult, PluginDbQueryResult } from "./types";

export function createPluginDbApi(vaultPath: string, pluginId: string): PluginDbApi {
  return {
    shared(relPath: string) {
      const absPath = dbAbsolutePath(vaultPath, relPath);
      return {
        async query(sql: string, params: unknown[] = []): Promise<PluginDbQueryResult> {
          const res = await dbQuery(absPath, sql, params);
          return {
            columns: res.columns,
            rows: res.rows,
            truncated: res.truncated,
          };
        },
        async exec(sql: string, _params: unknown[] = []): Promise<PluginDbExecResult> {
          const res = await dbExec(absPath, sql);
          return {
            changes: res.affected,
            lastInsertRowid: 0,
          };
        },
      };
    },
    local(name = "data") {
      return {
        async query(sql: string, params: unknown[] = []): Promise<PluginDbQueryResult> {
          return invoke<PluginDbQueryResult>("plugin_local_db_query", {
            vaultPath,
            pluginId,
            dbName: name,
            sql,
            params,
          });
        },
        async exec(sql: string, params: unknown[] = []): Promise<PluginDbExecResult> {
          return invoke<PluginDbExecResult>("plugin_local_db_exec", {
            vaultPath,
            pluginId,
            dbName: name,
            sql,
            params,
          });
        },
        async batch(sql: string): Promise<void> {
          await invoke("plugin_local_db_batch", {
            vaultPath,
            pluginId,
            dbName: name,
            sql,
          });
        },
      };
    },
  };
}
