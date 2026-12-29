# riddlenote-daemon (via the unified `riddlenote` binary)

Headless RiddleNote: the `rn-core` engine (vault, iroh P2P sync/collab,
syncable `.rdb` databases, tag index) exposed over HTTP/WebSocket + MCP.
The Tauri app and the daemon are two thin shells over the same core crate
and share the same on-disk config/keys, so pairing tickets, shares and
vaults interoperate. The daemon must be the **sole** owner of a data dir
while running (an instance lock enforces this) — don't run the Tauri app
against the same data dir at the same time.

## Run

```sh
cargo build -p riddlenote   # the single unified binary (app + CLI)

# 1) set a login password (env-fed, argon2-hashed at rest)
RN_DAEMON_PASSWORD='…' riddlenote password set

# 2) serve (network-facing by default)
riddlenote serve --bind 0.0.0.0:7432 --vault ~/notes
#    --data-dir defaults to the Tauri app's data dir
#    (~/.local/share/com.snauts.riddlenote on Linux)
#    --tls-cert/--tls-key enable built-in TLS; otherwise terminate TLS
#    at a reverse proxy.
```

Token management (no server needed):

```sh
riddlenote token create --name ci --scope read,mcp
riddlenote token list
riddlenote token revoke --id tok-…
```

## Auth model

- `POST /v1/auth/login {"password": "…"}` → admin bearer token.
  Rate-limited per IP (5/min) with a 15-minute lockout after 5 failures;
  all routes additionally have a per-IP request bucket (600 burst, 10/s).
- Bearer tokens (`rn_…`, shown once, blake3-hashed at rest) with scopes:
  `admin` ⊃ `write` ⊃ `read`, plus `mcp` / `mcp-write` for the MCP
  endpoint. `RN_DAEMON_TOKEN` env is accepted as a bootstrap admin token.
- Public: `GET /health`, `GET /v1/health`, `POST /v1/auth/login` only.

## HTTP API (`/v1`, bearer auth)

Mirrors the Tauri command surface: `/config`, `/vaults/{open,create,close,forget}`,
`/files/{tree,content,binary,entries,delete,rename,move,copy-external,import-bytes}`
(content via GET/PUT with JSON bodies), `/settings`, `/fonts|themes|snippets`,
`/index/{rebuild,file,tags}`, `/db/{create,open,query,exec,list-rows,dump-hash,insert-row,update-cells,delete-row,restore-row,add-table,add-column,rename-table,drop-table,rename-column,drop-column,set-column-indexed}`,
`/vault-query`, `/plugin-db/{query,exec,batch}`,
`/sync/{state,shares,request-join,join-status,respond-join,mount-share,set-open-file,open-doc,doc-update,ack-disk-saved,awareness,live-preview,db-cursor,now,debug-stats,push-share-to-peer,respond-share-offer,remove-trusted-device,respond-delete-notice,restore-rejected-delete}`,
`/auth/{me,tokens}`. Errors are `{"error": "…"}` with 4xx codes;
bodies capped at 64 MiB.

`GET /v1/events` (WebSocket; `Authorization` header or `?token=`) streams
`{event, payload}` frames — the same names the Tauri app emits
(`vault-fs-changed`, `collab-state-changed`, `collab-doc-update`, …).

## MCP

`POST /mcp` (also `/v1/mcp`) speaks stateless streamable-HTTP MCP
(JSON-RPC: `initialize`, `ping`, `tools/list`, `tools/call`).
Tools: `vault_list_tree`, `vault_read_file`, `vault_write_file`,
`vault_create_entry`, `vault_delete_entry`, `vault_rename_entry`,
`vault_query_tags`, `vault_index_rebuild`, `db_query`, `db_list_rows`,
`db_exec`, `sync_state`, `sync_now`. `mcp` scope = read tools,
`mcp-write` = read + write tools.

For stdio-only clients, bridge through the shim:

```sh
RN_DAEMON_TOKEN=rn_… riddlenote mcp            # → http://127.0.0.1:7432/mcp
RN_DAEMON_URL=http://nas:7432 riddlenote mcp --token-file ~/.config/riddlenote/token
```

## Dashboard

`GET /dashboard` serves a self-contained monitoring page (no external
assets): daemon status/uptime, vault + node info, request counters,
token count, recent issues, and live logs. Sign in with the login
password or an admin token (kept in browser localStorage). Data comes
from admin-only APIs: `GET /v1/admin/status`, `GET|DELETE /v1/admin/logs`.

Logs are kept in a **bounded in-memory ring buffer** — fixed capacity
(`RN_DAEMON_LOG_CAPACITY`, default 1000, clamped 50–100000), oldest
entries evicted and counted as `dropped`, so memory stays flat forever.
Entries are volatile (restart clears them); durable retention stays with
journald/syslog capturing stderr.

## systemd example

```ini
[Unit]
Description=RiddleNote daemon
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/riddlenote serve --bind 0.0.0.0:7432 --vault /srv/notes
Restart=on-failure
Environment=RN_DAEMON_TOKEN=rn_…

[Install]
WantedBy=multi-user.target
```

Not in v1: Typst/PDF rendering commands (Tauri-only for now) and MCP
SSE streaming.

## Embedded in the Tauri app

The same server (API + MCP + dashboard) can run **inside the desktop/
mobile app**: Settings → Developer options → "Daemon API server" toggle
(+ bind address). It persists in app config (`developer.apiEnabled` /
`apiBind`), auto-starts on launch when enabled, shares the data dir
(login password/tokens with the CLI), and is mutually exclusive with a
CLI daemon via the same instance lock. No platform gating — it runs
wherever the app runs.
