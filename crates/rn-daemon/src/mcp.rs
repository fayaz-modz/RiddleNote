//! Minimal Model Context Protocol server (stateless streamable-HTTP mode).
//!
//! Implements `initialize`, `ping`, `tools/list` and `tools/call` over
//! JSON-RPC 2.0 at `POST /mcp`. Responses are single `application/json`
//! bodies (no SSE stream), which the stdio shim in `rn-mcp` bridges for
//! stdio-only clients. Tools dispatch straight into `rn-core` services;
//! `mcp`/`mcp-write` token scopes gate read vs write tools.

use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use axum::Json;
use serde_json::{json, Value as JsonValue};

use crate::auth::AuthUser;
use crate::state::DaemonState;

const PROTOCOL_VERSION: &str = "2024-11-05";

fn tool(name: &str, description: &str, properties: JsonValue, required: &[&str], write: bool) -> JsonValue {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
        },
        "_write": write,
    })
}

pub fn tools_list() -> Vec<JsonValue> {
    vec![
        tool("vault_list_vaults", "List all active multi-vault sync v2 vaults hosted by this daemon.",
            json!({}), &[], false),
        tool("vault_list_tree", "List files/folders in a vault (recursive tree).",
            json!({ "vaultPath": { "type": "string" } }), &["vaultPath"], false),
        tool("vault_read_file", "Read a text file from a vault.",
            json!({ "vaultPath": { "type": "string" }, "relPath": { "type": "string" } }),
            &["vaultPath", "relPath"], false),
        tool("vault_write_file", "Write a text file in a vault (creates parent dirs). Notifies sync.",
            json!({ "vaultPath": { "type": "string" }, "relPath": { "type": "string" }, "content": { "type": "string" } }),
            &["vaultPath", "relPath", "content"], true),
        tool("vault_create_entry", "Create a file or folder entry in a vault.",
            json!({ "vaultPath": { "type": "string" }, "relPath": { "type": "string" }, "isDir": { "type": "boolean" } }),
            &["vaultPath", "relPath", "isDir"], true),
        tool("vault_delete_entry", "Delete a file or folder (recursive) from a vault.",
            json!({ "vaultPath": { "type": "string" }, "relPath": { "type": "string" } }),
            &["vaultPath", "relPath"], true),
        tool("vault_rename_entry", "Rename/move a vault entry.",
            json!({ "vaultPath": { "type": "string" }, "oldRel": { "type": "string" }, "newRel": { "type": "string" } }),
            &["vaultPath", "oldRel", "newRel"], true),
        tool("vault_query_tags", "Query the vault tag index (notes with #tags).",
            json!({ "vaultPath": { "type": "string" }, "prefix": { "type": "string" } }),
            &["vaultPath"], false),
        tool("vault_index_rebuild", "Rebuild the vault tag index from disk.",
            json!({ "vaultPath": { "type": "string" } }), &["vaultPath"], true),
        tool("db_query", "Run a validated SELECT query against a syncable .rdb database file.",
            json!({ "path": { "type": "string" }, "nodeId": { "type": "string" }, "sql": { "type": "string" }, "params": { "type": "array" } }),
            &["path", "nodeId", "sql"], false),
        tool("db_list_rows", "List rows of a table in an .rdb database (paginated).",
            json!({ "path": { "type": "string" }, "nodeId": { "type": "string" }, "table": { "type": "string" }, "limit": { "type": "integer" }, "after": { "type": "string" } }),
            &["path", "nodeId", "table"], false),
        tool("db_exec", "Execute a validated write/SQL statement against an .rdb database (syncs ops to peers).",
            json!({ "path": { "type": "string" }, "nodeId": { "type": "string" }, "sql": { "type": "string" }, "params": { "type": "array" } }),
            &["path", "nodeId", "sql"], true),
        tool("sync_state", "Get local node id, shares, pending joins/offers/deletes and peer statuses for a vault.",
            json!({ "vaultPath": { "type": "string" }, "deviceName": { "type": "string" }, "avatarId": { "type": "string" } }),
            &["vaultPath"], false),
        tool("sync_now", "Force a riddlenote/sync/2 sync round for a vault (all shares or a specific shareId).",
            json!({ "vaultPath": { "type": "string" }, "shareId": { "type": "string" } }),
            &["vaultPath"], true),
    ]
}

fn is_write_tool(name: &str) -> Option<bool> {
    tools_list()
        .iter()
        .find(|t| t["name"] == name)
        .map(|t| t["_write"].as_bool().unwrap_or(false))
}

fn arg_str(args: &JsonValue, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("missing or non-string argument: {key}"))
}

fn arg_opt_str(args: &JsonValue, key: &str) -> Option<String> {
    args.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

async fn call_tool(state: &DaemonState, user: &AuthUser, name: &str, args: &JsonValue) -> Result<JsonValue, String> {
    let write = is_write_tool(name).ok_or_else(|| format!("unknown tool: {name}"))?;
    if !user.mcp_tool_allowed(write) {
        return Err(format!(
            "token scope does not allow {} tools",
            if write { "write" } else { "read" }
        ));
    }
    match name {
        "vault_list_vaults" => {
            let hosts = state.sync_v2.list_open_vaults().await;
            let mut vaults = Vec::with_capacity(hosts.len());
            for h in hosts {
                if let Ok(st) = h.status_json() {
                    vaults.push(st);
                }
            }
            Ok(json!({ "protocol": "riddlenote/sync/2", "vaults": vaults }))
        }
        "vault_list_tree" => {
            let vp = arg_str(args, "vaultPath")?;
            Ok(serde_json::to_value(rn_core::vault::list_vault_tree(vp)?).unwrap_or(JsonValue::Null))
        }
        "vault_read_file" => {
            let vp = arg_str(args, "vaultPath")?;
            let rel = arg_str(args, "relPath")?;
            Ok(json!({ "content": rn_core::vault::read_vault_file(vp, rel)? }))
        }
        "vault_write_file" => {
            let vp = arg_str(args, "vaultPath")?;
            let rel = arg_str(args, "relPath")?;
            let content = arg_str(args, "content")?;
            match state
                .sync_v2
                .try_client_write(std::path::Path::new(&vp), &rel, content.as_bytes().to_vec())
            {
                Some(res) => {
                    let _ = res?;
                }
                None => rn_core::vault::write_vault_file(vp.clone(), rel, content)?,
            }
            state.sync_v2.notify_fs_change(std::path::Path::new(&vp));
            rn_core::collab::notify_fs_change(&state.hooks.engine, &state.hooks.host, &vp);
            Ok(json!({ "ok": true }))
        }
        "vault_create_entry" => {
            let vp = arg_str(args, "vaultPath")?;
            let rel = arg_str(args, "relPath")?;
            let is_dir = args.get("isDir").and_then(|v| v.as_bool()).unwrap_or(false);
            rn_core::vault::create_vault_entry(Some(&state.hooks), vp, rel, is_dir)?;
            Ok(json!({ "ok": true }))
        }
        "vault_delete_entry" => {
            let vp = arg_str(args, "vaultPath")?;
            let rel = arg_str(args, "relPath")?;
            rn_core::vault::delete_vault_entry(Some(&state.hooks), vp, rel).await?;
            Ok(json!({ "ok": true }))
        }
        "vault_rename_entry" => {
            let vp = arg_str(args, "vaultPath")?;
            let old_rel = arg_str(args, "oldRel")?;
            let new_rel = arg_str(args, "newRel")?;
            rn_core::vault::rename_vault_entry(Some(&state.hooks), vp, old_rel, new_rel)?;
            Ok(json!({ "ok": true }))
        }
        "vault_query_tags" => {
            let vp = arg_str(args, "vaultPath")?;
            let rows = rn_core::tag_index::vault_index_query_tags(vp, arg_opt_str(args, "prefix"))?;
            Ok(serde_json::to_value(rows).unwrap_or(JsonValue::Null))
        }
        "vault_index_rebuild" => {
            let vp = arg_str(args, "vaultPath")?;
            let status = rn_core::tag_index::vault_index_rebuild(state.index_sink.clone(), vp).await?;
            Ok(serde_json::to_value(status).unwrap_or(JsonValue::Null))
        }
        "db_query" => {
            let path = arg_str(args, "path")?;
            let node_id = arg_str(args, "nodeId")?;
            let sql = arg_str(args, "sql")?;
            let params: Option<Vec<JsonValue>> = args.get("params").and_then(|v| serde_json::from_value(v.clone()).ok());
            let r = rn_core::database::db_query(&state.db_pool, path, node_id, sql, params)?;
            Ok(serde_json::to_value(r).unwrap_or(JsonValue::Null))
        }
        "db_list_rows" => {
            let path = arg_str(args, "path")?;
            let node_id = arg_str(args, "nodeId")?;
            let table = arg_str(args, "table")?;
            let limit = args.get("limit").and_then(|v| v.as_u64()).map(|n| n as usize);
            let r = rn_core::database::db_list_rows(&state.db_pool, path, node_id, table, limit, arg_opt_str(args, "after"))?;
            Ok(serde_json::to_value(r).unwrap_or(JsonValue::Null))
        }
        "db_exec" => {
            let path = arg_str(args, "path")?;
            let node_id = arg_str(args, "nodeId")?;
            let sql = arg_str(args, "sql")?;
            let params: Option<Vec<JsonValue>> = args.get("params").and_then(|v| serde_json::from_value(v.clone()).ok());
            let r = rn_core::database::db_exec(Some(&state.hooks), &state.db_pool, path.clone(), node_id, sql, params)?;
            state.sync_v2.notify_db_file_change(std::path::Path::new(&path));
            Ok(serde_json::to_value(r).unwrap_or(JsonValue::Null))
        }
        "sync_state" => {
            let vp = arg_str(args, "vaultPath")?;
            let r = rn_core::collab::collab_get_state(
                state.hooks.host.clone(),
                &state.engine,
                vp,
                arg_opt_str(args, "deviceName"),
                arg_opt_str(args, "avatarId"),
            )
            .await?;
            Ok(serde_json::to_value(r).unwrap_or(JsonValue::Null))
        }
        "sync_now" => {
            let vp = arg_str(args, "vaultPath")?;
            let share_id = arg_opt_str(args, "shareId");
            state.sync_vault_v2(&vp, share_id.as_deref()).await
        }
        _ => Err(format!("unknown tool: {name}")),
    }
}

fn rpc_error(id: &JsonValue, code: i64, message: &str) -> JsonValue {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn rpc_result(id: &JsonValue, result: JsonValue) -> JsonValue {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub async fn handle_mcp(
    State(state): State<DaemonState>,
    Extension(user): Extension<AuthUser>,
    Json(req): Json<JsonValue>,
) -> Response {
    if !user.allows_mcp() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "token scope does not allow MCP access" })),
        )
            .into_response();
    }
    let id = req.get("id").cloned().unwrap_or(JsonValue::Null);
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    // Notifications (no id) get an empty 202.
    if req.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    let resp = match method {
        "initialize" => {
            let requested = req
                .get("params")
                .and_then(|p| p.get("protocolVersion"))
                .and_then(|v| v.as_str())
                .unwrap_or(PROTOCOL_VERSION);
            rpc_result(
                &id,
                json!({
                    "protocolVersion": requested,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "riddlenote", "version": crate::http::VERSION },
                }),
            )
        }
        "ping" => rpc_result(&id, json!({})),
        "tools/list" => {
            let tools: Vec<JsonValue> = tools_list()
                .into_iter()
                .map(|mut t| {
                    if let JsonValue::Object(map) = &mut t {
                        map.remove("_write");
                    }
                    t
                })
                .collect();
            rpc_result(&id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(JsonValue::Null);
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match call_tool(&state, &user, name, &args).await {
                Ok(value) => rpc_result(
                    &id,
                    json!({
                        "content": [{ "type": "text", "text": serde_json::to_string(&value).unwrap_or_default() }],
                        "isError": false,
                    }),
                ),
                Err(e) => rpc_result(
                    &id,
                    json!({
                        "content": [{ "type": "text", "text": e }],
                        "isError": true,
                    }),
                ),
            }
        }
        _ => rpc_error(&id, -32601, &format!("method not found: {method}")),
    };
    (StatusCode::OK, Json(resp)).into_response()
}
