//! Bearer-token auth + login password storage.
//!
//! Tokens are opaque (`rn_` + 32 random bytes, base64url); only their
//! blake3 hash is persisted. The login password is stored as an argon2 PHC
//! string. A bootstrap token supplied via `RN_DAEMON_TOKEN` is accepted as
//! an admin token without being stored (handy for containers/tests).
//!
//! Scopes: `admin` (implies all), `write` (implies `read`), `read`,
//! `mcp` (MCP read tools), `mcp-write` (MCP read + write tools).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenRecord {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    /// blake3 hex of the token string.
    pub hash: String,
    pub created_at: u64,
    pub expires_at: Option<u64>,
    pub last_used_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AuthFile {
    pub password_hash: Option<String>,
    #[serde(default)]
    pub tokens: Vec<TokenRecord>,
}

pub struct AuthStore {
    path: PathBuf,
    file: Mutex<AuthFile>,
    bootstrap_hash: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: String,
    pub name: String,
    pub scopes: Vec<String>,
}

impl AuthUser {
    pub fn allows(&self, need: &str) -> bool {
        if self.scopes.iter().any(|s| s == "admin") {
            return true;
        }
        if self.scopes.iter().any(|s| s == need) {
            return true;
        }
        need == "read" && self.scopes.iter().any(|s| s == "write")
    }

    pub fn allows_mcp(&self) -> bool {
        self.scopes
            .iter()
            .any(|s| matches!(s.as_str(), "admin" | "mcp" | "mcp-write" | "write" | "read"))
    }

    pub fn mcp_tool_allowed(&self, write: bool) -> bool {
        if self.scopes.iter().any(|s| s == "admin") {
            return true;
        }
        if write {
            self.scopes.iter().any(|s| matches!(s.as_str(), "write" | "mcp-write"))
        } else {
            self.allows_mcp()
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random_bytes(n: usize) -> Vec<u8> {
    // /dev/urandom is available on every platform the daemon targets
    // (Linux/macOS headless servers); fall back to time+pid mixing.
    // NOTE: read exactly n bytes — /dev/urandom never reaches EOF.
    use std::io::Read as _;
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let mut buf = vec![0u8; n];
        if f.read_exact(&mut buf).is_ok() {
            return buf;
        }
    }
    let mut out = Vec::with_capacity(n);
    let mut seed = now_secs().wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (std::process::id() as u64) << 32;
    while out.len() < n {
        // xorshift64*
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        let v = seed.wrapping_mul(0x2545_F491_4F6C_DD1D);
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.truncate(n);
    out
}

fn token_hash(token: &str) -> String {
    hex::encode(blake3::hash(token.as_bytes()).as_bytes())
}

impl AuthStore {
    pub fn load(data_dir: &Path) -> Result<AuthStore, String> {
        let path = data_dir.join("auth.json");
        let file = if path.exists() {
            let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            serde_json::from_str(&raw).map_err(|e| e.to_string())?
        } else {
            AuthFile::default()
        };
        let bootstrap_hash = std::env::var("RN_DAEMON_TOKEN")
            .ok()
            .filter(|t| !t.trim().is_empty())
            .map(|t| token_hash(t.trim()));
        Ok(AuthStore {
            path,
            file: Mutex::new(file),
            bootstrap_hash,
        })
    }

    fn save(&self) -> Result<(), String> {
        let guard = self.file.lock().map_err(|_| "auth store poisoned".to_string())?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(&*guard).map_err(|e| e.to_string())?;
        std::fs::write(&self.path, json).map_err(|e| e.to_string())
    }

    pub fn set_password(&self, password: &str) -> Result<(), String> {
        use argon2::password_hash::{PasswordHasher, SaltString};
        use argon2::Argon2;
        let salt = SaltString::encode_b64(&random_bytes(16)).map_err(|e| e.to_string())?;
        let hash = Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map_err(|e| e.to_string())?
            .to_string();
        {
            let mut guard = self.file.lock().map_err(|_| "auth store poisoned".to_string())?;
            guard.password_hash = Some(hash);
        }
        self.save()
    }

    pub fn has_password(&self) -> bool {
        self.file
            .lock()
            .map(|f| f.password_hash.is_some())
            .unwrap_or(false)
    }

    pub fn verify_password(&self, password: &str) -> bool {
        use argon2::password_hash::{PasswordHash, PasswordVerifier};
        use argon2::Argon2;
        let stored = {
            let Ok(guard) = self.file.lock() else { return false };
            guard.password_hash.clone()
        };
        let Some(stored) = stored else { return false };
        let Ok(parsed) = PasswordHash::new(&stored) else { return false };
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    }

    /// Create a token; returns (record, plaintext token). The plaintext is
    /// shown once — only its hash is stored.
    pub fn create_token(
        &self,
        name: &str,
        scopes: Vec<String>,
        expires_at: Option<u64>,
    ) -> Result<(TokenRecord, String), String> {
        let token = format!("rn_{}", URL_SAFE_NO_PAD.encode(random_bytes(32)));
        let record = TokenRecord {
            id: format!("tok-{}", &token_hash(&token)[..12]),
            name: if name.trim().is_empty() { "unnamed".into() } else { name.trim().to_string() },
            scopes,
            hash: token_hash(&token),
            created_at: now_secs(),
            expires_at,
            last_used_at: None,
        };
        {
            let mut guard = self.file.lock().map_err(|_| "auth store poisoned".to_string())?;
            guard.tokens.push(record.clone());
        }
        self.save()?;
        Ok((record, token))
    }

    pub fn list_tokens(&self) -> Vec<TokenRecord> {
        self.file.lock().map(|f| f.tokens.clone()).unwrap_or_default()
    }

    pub fn revoke_token(&self, id: &str) -> Result<bool, String> {
        let mut removed = false;
        {
            let mut guard = self.file.lock().map_err(|_| "auth store poisoned".to_string())?;
            let before = guard.tokens.len();
            guard.tokens.retain(|t| t.id != id);
            removed = guard.tokens.len() != before;
        }
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    /// Reload from disk (picks up tokens created/revoked via the CLI
    /// while the daemon is running). Returns true if the file changed.
    fn reload(&self) -> bool {
        let Ok(raw) = std::fs::read_to_string(&self.path) else { return false };
        let Ok(parsed) = serde_json::from_str::<AuthFile>(&raw) else { return false };
        if let Ok(mut guard) = self.file.lock() {
            if guard.password_hash != parsed.password_hash || guard.tokens.len() != parsed.tokens.len() {
                let changed = *guard != parsed;
                *guard = parsed;
                return changed;
            }
        }
        false
    }

    pub fn authenticate(&self, token: &str) -> Option<AuthUser> {
        self.authenticate_inner(token).or_else(|| {
            // Token may have been minted/stored via CLI after startup.
            if self.reload() {
                self.authenticate_inner(token)
            } else {
                None
            }
        })
    }

    fn authenticate_inner(&self, token: &str) -> Option<AuthUser> {
        let presented = token_hash(token.trim());
        if let Some(bootstrap) = &self.bootstrap_hash {
            if presented == *bootstrap {
                return Some(AuthUser {
                    id: "env-bootstrap".to_string(),
                    name: "RN_DAEMON_TOKEN".to_string(),
                    scopes: vec!["admin".to_string()],
                });
            }
        }
        let now = now_secs();
        let mut matched: Option<AuthUser> = None;
        let mut touch_id: Option<String> = None;
        if let Ok(mut guard) = self.file.lock() {
            for rec in guard.tokens.iter_mut() {
                let expired = rec.expires_at.map(|exp| exp < now).unwrap_or(false);
                if !expired && rec.hash == presented {
                    rec.last_used_at = Some(now);
                    touch_id = Some(rec.id.clone());
                    matched = Some(AuthUser {
                        id: rec.id.clone(),
                        name: rec.name.clone(),
                        scopes: rec.scopes.clone(),
                    });
                }
            }
        }
        if touch_id.is_some() {
            let _ = self.save();
        }
        matched
    }
}

pub fn parse_scopes(input: &str) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for part in input.split(',') {
        let p = part.trim().to_string();
        if !p.is_empty() && !seen.contains(&p) {
            seen.push(p);
        }
    }
    if seen.is_empty() {
        seen.push("read".to_string());
    }
    seen
}

