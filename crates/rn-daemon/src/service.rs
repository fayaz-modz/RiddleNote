//! Cross-platform background daemon service installer & status helper for
//! Linux (`systemd --user`) and Windows (Task Scheduler).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct ServiceConfig {
    pub binary_path: PathBuf,
    pub data_dir: PathBuf,
    pub bind: String,
    pub vaults: Vec<PathBuf>,
}

fn quote_systemd_arg(arg: &str) -> String {
    let escaped = arg.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Render a battery-friendly `systemd --user` service unit for Linux.
pub fn render_systemd_unit(cfg: &ServiceConfig) -> String {
    let mut parts = vec![
        quote_systemd_arg(&cfg.binary_path.to_string_lossy()),
        "serve".to_string(),
        "--data-dir".to_string(),
        quote_systemd_arg(&cfg.data_dir.to_string_lossy()),
        "--bind".to_string(),
        quote_systemd_arg(&cfg.bind),
    ];
    for v in &cfg.vaults {
        parts.push("--vault".to_string());
        parts.push(quote_systemd_arg(&v.to_string_lossy()));
    }
    let exec_start = parts.join(" ");

    format!(
        "[Unit]\n\
         Description=RiddleNote Background Sync & API/MCP Daemon\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={exec_start}\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         Nice=10\n\
         IOSchedulingClass=idle\n\
         MemoryHigh=256M\n\
         Environment=RUST_LOG=warn\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

/// Render a Windows Task Scheduler XML definition (`RiddleNoteDaemon`) that starts at user logon,
/// runs hidden in the background, and stays active on battery without a 72h timeout.
pub fn render_windows_task_xml(cfg: &ServiceConfig) -> String {
    let mut args = vec![
        "serve".to_string(),
        "--data-dir".to_string(),
        format!("\"{}\"", cfg.data_dir.to_string_lossy()),
        "--bind".to_string(),
        format!("\"{}\"", cfg.bind),
    ];
    for v in &cfg.vaults {
        args.push("--vault".to_string());
        args.push(format!("\"{}\"", v.to_string_lossy()));
    }
    let command_xml = xml_escape(&cfg.binary_path.to_string_lossy());
    let args_xml = xml_escape(&args.join(" "));

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
         <Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
           <RegistrationInfo>\n\
             <Description>RiddleNote Background Sync &amp; API/MCP Daemon</Description>\n\
           </RegistrationInfo>\n\
           <Triggers>\n\
             <LogonTrigger>\n\
               <Enabled>true</Enabled>\n\
             </LogonTrigger>\n\
           </Triggers>\n\
           <Principals>\n\
             <Principal id=\"Author\">\n\
               <LogonType>InteractiveToken</LogonType>\n\
               <RunLevel>LeastPrivilege</RunLevel>\n\
             </Principal>\n\
           </Principals>\n\
           <Settings>\n\
             <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n\
             <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\n\
             <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\n\
             <AllowHardTerminate>true</AllowHardTerminate>\n\
             <StartWhenAvailable>true</StartWhenAvailable>\n\
             <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>\n\
             <AllowStartOnDemand>true</AllowStartOnDemand>\n\
             <Enabled>true</Enabled>\n\
             <Hidden>true</Hidden>\n\
             <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\n\
             <Priority>7</Priority>\n\
             <RestartOnFailure>\n\
               <Interval>PT1M</Interval>\n\
               <Count>3</Count>\n\
             </RestartOnFailure>\n\
           </Settings>\n\
           <Actions Context=\"Author\">\n\
             <Exec>\n\
               <Command>{command_xml}</Command>\n\
               <Arguments>{args_xml}</Arguments>\n\
             </Exec>\n\
           </Actions>\n\
         </Task>\n"
    )
}

pub fn systemd_unit_path() -> Result<PathBuf, String> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return Ok(PathBuf::from(xdg).join("systemd/user/riddlenote-daemon.service"));
        }
    }
    let home = std::env::var("HOME").map_err(|_| "HOME environment variable not set".to_string())?;
    Ok(PathBuf::from(home).join(".config/systemd/user/riddlenote-daemon.service"))
}

pub fn windows_task_xml_path(data_dir: &Path) -> PathBuf {
    data_dir.join("riddlenote-daemon-task.xml")
}

pub fn install_service(cfg: &ServiceConfig) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let unit_path = systemd_unit_path()?;
        if let Some(parent) = unit_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&unit_path, render_systemd_unit(cfg)).map_err(|e| e.to_string())?;
        let reload = std::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status()
            .map_err(|e| format!("failed to run systemctl: {e}"))?;
        if !reload.success() {
            return Err("systemctl --user daemon-reload failed".to_string());
        }
        let enable = std::process::Command::new("systemctl")
            .args(["--user", "enable", "--now", "riddlenote-daemon.service"])
            .status()
            .map_err(|e| format!("failed to enable systemd user service: {e}"))?;
        if !enable.success() {
            return Err("systemctl --user enable --now riddlenote-daemon.service failed".to_string());
        }
        return Ok(format!(
            "installed and started systemd user service at {}",
            unit_path.display()
        ));
    }

    #[cfg(target_os = "windows")]
    {
        std::fs::create_dir_all(&cfg.data_dir).map_err(|e| e.to_string())?;
        let xml_path = windows_task_xml_path(&cfg.data_dir);
        let xml = render_windows_task_xml(cfg);
        // Task Scheduler expects UTF-16LE with BOM when <?xml encoding="UTF-16"?> is declared.
        let mut utf16_bytes = vec![0xFFu8, 0xFEu8];
        for u in xml.encode_utf16() {
            utf16_bytes.extend_from_slice(&u.to_le_bytes());
        }
        std::fs::write(&xml_path, utf16_bytes).map_err(|e| e.to_string())?;
        let create = std::process::Command::new("schtasks")
            .args([
                "/Create",
                "/TN",
                "RiddleNoteDaemon",
                "/XML",
                &xml_path.to_string_lossy(),
                "/F",
            ])
            .status()
            .map_err(|e| format!("failed to run schtasks: {e}"))?;
        if !create.success() {
            return Err("schtasks /Create failed".to_string());
        }
        let _ = std::process::Command::new("schtasks")
            .args(["/Run", "/TN", "RiddleNoteDaemon"])
            .status();
        return Ok(format!(
            "installed and started Windows scheduled task RiddleNoteDaemon ({})",
            xml_path.display()
        ));
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = cfg;
        Err("service install is supported on Linux (systemd --user) and Windows (Task Scheduler); use `service render --platform linux|windows` to inspect definitions".to_string())
    }
}

pub fn uninstall_service(data_dir: &Path) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let _ = data_dir;
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "disable", "--now", "riddlenote-daemon.service"])
            .status();
        let unit_path = systemd_unit_path()?;
        if unit_path.exists() {
            std::fs::remove_file(&unit_path).map_err(|e| e.to_string())?;
        }
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        return Ok(format!(
            "uninstalled systemd user service ({})",
            unit_path.display()
        ));
    }

    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("schtasks")
            .args(["/End", "/TN", "RiddleNoteDaemon"])
            .status();
        let _ = std::process::Command::new("schtasks")
            .args(["/Delete", "/TN", "RiddleNoteDaemon", "/F"])
            .status();
        let xml_path = windows_task_xml_path(data_dir);
        if xml_path.exists() {
            let _ = std::fs::remove_file(&xml_path);
        }
        return Ok("uninstalled Windows scheduled task RiddleNoteDaemon".to_string());
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = data_dir;
        Err("service uninstall is supported on Linux and Windows".to_string())
    }
}

pub fn service_status() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let unit_path = systemd_unit_path()?;
        let installed = unit_path.exists();
        let out = std::process::Command::new("systemctl")
            .args(["--user", "is-active", "riddlenote-daemon.service"])
            .output()
            .map_err(|e| format!("failed to run systemctl: {e}"))?;
        let active = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Ok(format!(
            "platform: linux (systemd --user)\nunit: {} (installed: {})\nstate: {}",
            unit_path.display(),
            installed,
            if active.is_empty() { "inactive" } else { &active }
        ));
    }

    #[cfg(target_os = "windows")]
    {
        let out = std::process::Command::new("schtasks")
            .args(["/Query", "/TN", "RiddleNoteDaemon", "/FO", "LIST"])
            .output()
            .map_err(|e| format!("failed to run schtasks: {e}"))?;
        if !out.status.success() {
            return Ok("platform: windows (Task Scheduler)\nstate: not installed".to_string());
        }
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Ok("service status is supported on Linux and Windows".to_string())
    }
}
