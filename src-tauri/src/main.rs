// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

const HELP: &str = r#"RiddleNote

USAGE:
  riddlenote                  Launch the desktop app
  riddlenote serve [OPTIONS]  Run the headless daemon (sync + HTTP API + MCP + dashboard)
  riddlenote token create|list|revoke [OPTIONS]
                              Manage daemon API tokens
  riddlenote password set     Set the daemon login password (RN_DAEMON_PASSWORD env)
  riddlenote mcp [OPTIONS]    Stdio MCP shim (forwards to a running daemon)
  riddlenote --help           Show this help
  riddlenote --version        Show version

Run `riddlenote serve --help` for daemon options.
The standalone `riddlenote-daemon` / `riddlenote-mcp` binaries accept the same arguments.
"#;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        // Headless daemon CLI (same entry point as the riddlenote-daemon binary).
        Some("serve" | "token" | "password") => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("failed to build tokio runtime");
            if let Err(e) = rt.block_on(rn_daemon::cli(args)) {
                eprintln!("riddlenote: {e}");
                std::process::exit(1);
            }
        }
        // Stdio MCP shim (same entry point as the riddlenote-mcp binary).
        Some("mcp") => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to build tokio runtime");
            let code = rt.block_on(rn_mcp::cli(&args));
            std::process::exit(if code == std::process::ExitCode::SUCCESS { 0 } else { 1 });
        }
        Some("--help" | "-h" | "help") => {
            println!("{HELP}");
        }
        Some("--version" | "-V" | "version") => {
            println!("riddlenote {}", env!("CARGO_PKG_VERSION"));
        }
        // Anything else (no args, deep-link URLs, unknown flags) launches
        // the desktop app, matching historical behavior.
        _ => {
            riddlenote_lib::run()
        }
    }
}
