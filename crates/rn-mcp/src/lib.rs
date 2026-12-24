//! `riddlenote-mcp` — stdio MCP shim.
//!
//! Reads newline-delimited JSON-RPC from stdin, forwards each message to
//! the daemon's HTTP MCP endpoint (`POST /mcp` with a bearer token), and
//! prints each response as one JSON line on stdout. This lets stdio-only
//! MCP clients (Claude Desktop/Code, Cursor, …) talk to a long-lived
//! daemon. Diagnostics go to stderr; stdout is protocol-only.
//!
//! Env: `RN_DAEMON_URL` (default http://127.0.0.1:7432), `RN_DAEMON_TOKEN`.
//! Flags: `--url URL`, `--token TOKEN`, `--token-file PATH`.

use std::io::Write as _;
use std::process::ExitCode;

use tokio::io::{AsyncBufReadExt, BufReader};

fn parse_flag(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].clone())
}

/// CLI entry point shared by the standalone `riddlenote-mcp` binary and
/// the unified `riddlenote` binary (`riddlenote mcp …`).
pub async fn cli(args: &[String]) -> ExitCode {
    let url = parse_flag(args, "--url")
        .or_else(|| std::env::var("RN_DAEMON_URL").ok())
        .unwrap_or_else(|| "http://127.0.0.1:7432".to_string());
    let endpoint = format!("{}/mcp", url.trim_end_matches('/'));
    let token = parse_flag(args, "--token")
        .or_else(|| std::env::var("RN_DAEMON_TOKEN").ok())
        .or_else(|| {
            parse_flag(args, "--token-file").and_then(|path| {
                std::fs::read_to_string(&path)
                    .ok()
                    .map(|s| s.trim().to_string())
            })
        })
        .unwrap_or_default();
    if token.is_empty() {
        eprintln!(
            "riddlenote-mcp: warning: no token configured (set RN_DAEMON_TOKEN or --token/--token-file); \
             requests will be rejected by the daemon"
        );
    }

    let client = reqwest::Client::new();
    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();
    let mut stdout = std::io::stdout().lock();

    while let Ok(Some(line)) = lines.next_line().await {
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        let value: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let id = extract_id(&line);
                let resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32700, "message": format!("parse error: {e}") },
                });
                let _ = writeln!(stdout, "{resp}");
                let _ = stdout.flush();
                continue;
            }
        };
        let is_notification = value.get("id").is_none();
        let mut req = client.post(&endpoint).json(&value);
        if !token.is_empty() {
            req = req.bearer_auth(&token);
        }
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                if status == reqwest::StatusCode::ACCEPTED || is_notification {
                    continue;
                }
                match resp.text().await {
                    Ok(body) if !body.trim().is_empty() => {
                        let _ = writeln!(stdout, "{}", body.trim());
                        let _ = stdout.flush();
                    }
                    Ok(_) => {}
                    Err(e) => eprintln!("riddlenote-mcp: failed to read daemon response: {e}"),
                }
            }
            Err(e) => {
                eprintln!("riddlenote-mcp: daemon request failed ({endpoint}): {e}");
                if !is_notification {
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": value.get("id").cloned().unwrap_or(serde_json::Value::Null),
                        "error": { "code": -32603, "message": format!("daemon unreachable: {e}") },
                    });
                    let _ = writeln!(stdout, "{resp}");
                    let _ = stdout.flush();
                }
            }
        }
    }
    ExitCode::SUCCESS
}

fn extract_id(_line: &str) -> serde_json::Value {
    serde_json::Value::Null
}
