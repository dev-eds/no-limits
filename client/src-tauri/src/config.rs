use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::domains::DEFAULT_UPSTREAMS;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub http: HttpConfig,
    pub dns: DnsConfig,
    pub payloads: PayloadsConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            http: HttpConfig::default(),
            dns: DnsConfig::default(),
            payloads: PayloadsConfig::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HttpConfig {
    /// Desired port for the hub web server. Port 80 makes the DNS redirects
    /// work without appending a port to the URL.
    pub port: u16,
    /// Interface to bind. `0.0.0.0` lets LAN clients reach the hub, which is
    /// required when the DNS redirect target is this computer's LAN address.
    pub bind: String,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            port: 80,
            bind: "0.0.0.0".to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DnsConfig {
    pub enabled: bool,
    pub port: u16,
    /// Listener interfaces. `auto` binds loopback and the detected LAN address.
    pub bind: String,
    /// Address returned for every overridden domain. `auto` uses this
    /// computer's LAN address.
    pub target: String,
    pub ttl: u32,
    pub timeout_ms: u64,
    pub upstreams: Vec<String>,
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: 53,
            bind: "auto".to_string(),
            target: "auto".to_string(),
            ttl: 60,
            timeout_ms: 1500,
            upstreams: DEFAULT_UPSTREAMS.iter().map(|s| s.to_string()).collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PayloadsConfig {
    /// Fill missing payloads and follow the latest release on startup.
    pub auto_download: bool,
    /// `latest` or a release tag such as `v0.6.4`.
    pub pldmgr: String,
    /// `latest` or a release tag such as `v0.28`.
    pub elfldr: String,
    /// Send the bundled offline shortcut installer after Payload Manager.
    pub send_shortcut: bool,
    /// Optional local `kexp.bin` to copy into the payload folder. When empty,
    /// the bundled copy is used (or a matching file in Downloads).
    pub kexp_source: String,
}

impl Default for PayloadsConfig {
    fn default() -> Self {
        Self {
            auto_download: true,
            pldmgr: "latest".to_string(),
            elfldr: "latest".to_string(),
            send_shortcut: true,
            kexp_source: String::new(),
        }
    }
}

/// Rewrite configs produced by the first version of this client, whose
/// defaults were loopback-only. Only the exact old default set is migrated;
/// any user customisation is preserved.
fn migrate_legacy_loopback_defaults(cfg: AppConfig) -> (AppConfig, bool) {
    let legacy = cfg.http.bind == "127.0.0.1"
        && cfg.dns.bind == "127.0.0.1"
        && (cfg.dns.target == "127.0.0.1" || cfg.dns.target.eq_ignore_ascii_case("localhost"));

    if !legacy {
        return (cfg, false);
    }

    let mut migrated = cfg;
    migrated.http.bind = "0.0.0.0".to_string();
    migrated.dns.bind = "auto".to_string();
    migrated.dns.target = "auto".to_string();
    (migrated, true)
}

/// Load `config.json`, creating it with defaults when it does not exist.
/// Returns the config plus an optional human-readable warning.
pub fn load_or_create(path: &Path) -> (AppConfig, Option<String>) {
    match fs::read_to_string(path) {
        Ok(text) => {
            // Notepad/PowerShell may write a UTF-8 BOM; serde_json rejects it.
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            match serde_json::from_str::<AppConfig>(text) {
                Ok(cfg) => {
                    let (cfg, migrated) = migrate_legacy_loopback_defaults(cfg);
                    if migrated {
                        let warning = save(path, &cfg).err().map(|err| {
                            format!("could not update legacy config {}: {}", path.display(), err)
                        });
                        (cfg, warning)
                    } else {
                        (cfg, None)
                    }
                }
                Err(err) => (
                    AppConfig::default(),
                    Some(format!(
                        "{} is invalid ({}); using built-in defaults",
                        path.display(),
                        err
                    )),
                ),
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let cfg = AppConfig::default();
            let warning = match save(path, &cfg) {
                Ok(()) => None,
                Err(write_err) => Some(format!(
                    "could not create {}: {}",
                    path.display(),
                    write_err
                )),
            };
            (cfg, warning)
        }
        Err(err) => (
            AppConfig::default(),
            Some(format!(
                "could not read {}: {}; using built-in defaults",
                path.display(),
                err
            )),
        ),
    }
}

pub fn save(path: &Path, cfg: &AppConfig) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(cfg)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::Other, err))?;
    fs::write(path, format!("{text}\n"))
}

pub fn default_path(config_dir: &Path) -> PathBuf {
    config_dir.join("config.json")
}
