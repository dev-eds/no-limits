//! Automatic preparation of the PS5 payloads used by the Wobkot jailbreak page.
//!
//! The jailbreak script fetches `src/ps5/kexp.bin`, `src/ps5/pldmgr.elf` and
//! `src/ps5/elfldr.elf` from the writable runtime folder. kexp is seeded from
//! the bundled copy; the other two are kept in sync with the GitHub releases
//! the user selects in the Wobkot panel. The offline shortcut installer is a
//! custom build bundled with the client, not downloaded. The module also
//! streams `pldmgr.elf` and that shortcut to the console's elfldr on port 9021
//! when the jailbreak page asks for them.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::PayloadsConfig;

pub const LATEST: &str = "latest";

/// kexp is not published as a GitHub release, so the copy the user provided is
/// bundled with the client and seeded on first run.
const KEXP_BYTES: &[u8] = include_bytes!("../assets/kexp.bin");
/// Optional local kexp source. Set `payloads.kexp_source` in the config file
/// to use your own build; missing files are skipped.
#[cfg(windows)]
const DEFAULT_KEXP_SOURCE: &str = "";
/// Bundled Really No Limits build (v1.1.7) of the WebKit Autoloader installer.
/// Relapse-only: no Poops or firmware-offset assets are cached. The PS5
/// homescreen icon is the client's icon.png artwork; the splash and installer
/// use the PS5-style layout.
/// The source and build script live in `client/autoloader`;
/// `build_really_no_limits.ps1` refreshes it.
const BUNDLED_SHORTCUT: &[u8] = include_bytes!("../assets/shortcut.elf");
/// Keep this in sync with the installer version built by
/// `client/autoloader/build_really_no_limits.ps1`. The installer keeps the
/// `NEOH00001` title ID so the existing homescreen app updates in place.
const BUNDLED_SHORTCUT_VERSION: &str = "1.1.7";
/// Bundled per-app and per-payload icon overrides (data URIs), keyed by app
/// port and payload id. Filled from each project's own artwork.
const APP_ICONS_JSON: &str = include_str!("../assets/app-icons.json");

const USER_AGENT: &str = "ps5-payload-hub";
const MAX_ASSET_BYTES: u64 = 32 * 1024 * 1024;
const RELEASES_TTL: Duration = Duration::from_secs(10 * 60);
const CATALOG_URL: &str = "https://itsplk.github.io/ps5-payloads-mirror/payloads_v2.json";
const CATALOG_TTL: Duration = Duration::from_secs(10 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(90);

const ELFLDR_PORT: u16 = 9021;
const LAUNCH_CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const LAUNCH_RETRY_WINDOW: Duration = Duration::from_secs(30);
const LAUNCH_WRITE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Pldmgr,
    Elfldr,
    Shortcut,
}

impl Kind {
    /// GitHub-managed payloads. The shortcut installer is bundled.
    pub const ALL: [Kind; 2] = [Kind::Pldmgr, Kind::Elfldr];
    /// Every payload that is delivered to the console as an ELF.
    pub const ALL_ELF: [Kind; 3] = [Kind::Pldmgr, Kind::Elfldr, Kind::Shortcut];

    /// Resolve a payload file name (`pldmgr.elf`, `elfldr.elf`,
    /// `shortcut.elf`) to the payload it belongs to.
    pub fn from_file_name(name: &str) -> Option<Kind> {
        let name = name.trim();
        Kind::ALL_ELF
            .into_iter()
            .find(|kind| kind.file_name().eq_ignore_ascii_case(name))
    }

    pub fn key(self) -> &'static str {
        match self {
            Kind::Pldmgr => "pldmgr",
            Kind::Elfldr => "elfldr",
            Kind::Shortcut => "shortcut",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Pldmgr => "Payload Manager",
            Kind::Elfldr => "elfldr",
            Kind::Shortcut => "Offline shortcut",
        }
    }

    pub fn file_name(self) -> &'static str {
        match self {
            Kind::Pldmgr => "pldmgr.elf",
            Kind::Elfldr => "elfldr.elf",
            Kind::Shortcut => "shortcut.elf",
        }
    }

    fn repo(self) -> &'static str {
        match self {
            Kind::Pldmgr => "itsPLK/ps5-payload-manager",
            Kind::Elfldr => "ps5-payload-dev/elfldr",
            Kind::Shortcut => "itsPLK/ps5-webkit-autoloader",
        }
    }

    fn matches_asset(self, name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".elf") {
            return false;
        }
        match self {
            Kind::Pldmgr => lower.starts_with("pldmgr"),
            Kind::Elfldr => lower.starts_with("elfldr") && lower.contains("ps5"),
            Kind::Shortcut => lower.starts_with("webkit-autoloader-installer"),
        }
    }

    /// Asset name used by the Atom feed fallback, where the asset list is not
    /// available. Release assets follow these names today.
    fn asset_for_tag(self, tag: &str) -> String {
        match self {
            Kind::Pldmgr => {
                if tag.eq_ignore_ascii_case("v0.1.1") {
                    "pldmgr-v0.1.1.elf".to_string()
                } else {
                    format!("pldmgr_{tag}.elf")
                }
            }
            Kind::Elfldr => "elfldr-ps5.elf".to_string(),
            Kind::Shortcut => format!("webkit-autoloader-installer_{tag}.elf"),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionInfo {
    pub tag: String,
    pub name: String,
    pub published_at: Option<String>,
    pub prerelease: bool,
    pub asset: String,
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PayloadStatus {
    pub key: &'static str,
    pub label: &'static str,
    pub file: &'static str,
    pub path: String,
    pub present: bool,
    pub size: u64,
    pub selected: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub installed_tag: Option<String>,
    pub installed_asset: Option<String>,
    pub installed_at: Option<u64>,
    pub latest: Option<String>,
    pub versions: Vec<VersionInfo>,
    pub versions_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchStatus {
    pub console: String,
    pub file: &'static str,
    pub ok: bool,
    pub message: String,
    pub at: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub folder: String,
    pub busy: bool,
    pub error: Option<String>,
    pub last_updated: Option<u64>,
    pub launching: bool,
    pub launch: Option<LaunchStatus>,
    pub send_shortcut: bool,
    pub pldmgr: PayloadStatus,
    pub elfldr: PayloadStatus,
    pub shortcut: PayloadStatus,
}

#[derive(Debug, Default)]
struct CacheEntry {
    fetched: Option<Instant>,
    versions: Vec<VersionInfo>,
}

pub struct Payloads {
    dir: PathBuf,
    cache: Mutex<HashMap<Kind, CacheEntry>>,
    catalog: Mutex<Option<(Instant, Vec<serde_json::Value>)>>,
    busy: AtomicBool,
    last_error: Mutex<Option<String>>,
    last_updated: Mutex<Option<u64>>,
    launching: AtomicBool,
    launch: Mutex<Option<LaunchStatus>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Manifest {
    pldmgr: Option<Installed>,
    elfldr: Option<Installed>,
    shortcut: Option<Installed>,
    /// Optional install sources for offline apps, keyed by the app's HTTP port.
    /// Example: `"6969": { "repo": "owner/repo", "asset": "app.elf" }`.
    apps: std::collections::HashMap<String, AppSource>,
}

/// A GitHub release source for an app that is not running on the console.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSource {
    pub repo: String,
    #[serde(default)]
    pub asset: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub elf: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Installed {
    tag: String,
    asset: String,
    size: u64,
    downloaded_at: u64,
}

impl Manifest {
    fn get(&self, kind: Kind) -> &Option<Installed> {
        match kind {
            Kind::Pldmgr => &self.pldmgr,
            Kind::Elfldr => &self.elfldr,
            Kind::Shortcut => &self.shortcut,
        }
    }

    fn set(&mut self, kind: Kind, installed: Installed) {
        match kind {
            Kind::Pldmgr => self.pldmgr = Some(installed),
            Kind::Elfldr => self.elfldr = Some(installed),
            Kind::Shortcut => self.shortcut = Some(installed),
        }
    }
}

impl Payloads {
    /// `dir` is the folder the jailbreak script reads the payloads from
    /// (normally `<config>/wobkot/src/ps5`).
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            cache: Mutex::new(HashMap::new()),
            catalog: Mutex::new(None),
            busy: AtomicBool::new(false),
            last_error: Mutex::new(None),
            last_updated: Mutex::new(None),
            launching: AtomicBool::new(false),
            launch: Mutex::new(None),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, kind: Kind) -> PathBuf {
        self.dir.join(kind.file_name())
    }

    fn manifest_path(&self) -> PathBuf {
        self.dir.join("payloads.json")
    }

    fn manifest(&self) -> Manifest {
        let text = match fs::read_to_string(self.manifest_path()) {
            Ok(text) => text,
            Err(_) => return Manifest::default(),
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        serde_json::from_str(text).unwrap_or_default()
    }

    fn save_manifest(&self, manifest: &Manifest) -> Result<(), String> {
        fs::create_dir_all(&self.dir)
            .map_err(|err| format!("could not create {}: {err}", self.dir.display()))?;
        let text = serde_json::to_string_pretty(manifest)
            .map_err(|err| format!("could not encode payload manifest: {err}"))?;
        fs::write(self.manifest_path(), format!("{text}\n"))
            .map_err(|err| format!("could not write payload manifest: {err}"))
    }

    fn set_error(&self, error: Option<String>) {
        if let Ok(mut slot) = self.last_error.lock() {
            *slot = error;
        }
    }

    pub fn status(&self, cfg: &PayloadsConfig) -> Status {
        let manifest = self.manifest();
        let error = self.last_error.lock().ok().and_then(|slot| slot.clone());
        let last_updated = self.last_updated.lock().ok().and_then(|slot| *slot);
        let busy = self.busy.load(Ordering::SeqCst);

        let build = |kind: Kind| {
            let path = self.path(kind);
            let size = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            let present = path.is_file();
            let installed = manifest
                .get(kind)
                .clone()
                .filter(|installed| present && installed.size == size);
            let (versions, versions_error) = self.versions(kind, false);
            let latest = latest_tag(&versions);
            PayloadStatus {
                key: kind.key(),
                label: kind.label(),
                file: kind.file_name(),
                path: path.display().to_string(),
                present,
                size,
                selected: selection(cfg, kind).to_string(),
                version: None,
                installed_tag: installed.as_ref().map(|installed| installed.tag.clone()),
                installed_asset: installed.as_ref().map(|installed| installed.asset.clone()),
                installed_at: installed.as_ref().map(|installed| installed.downloaded_at),
                latest,
                versions,
                versions_error,
            }
        };

        let pldmgr = build(Kind::Pldmgr);
        let elfldr = build(Kind::Elfldr);
        let shortcut = self.bundled_status();

        Status {
            folder: self.dir.display().to_string(),
            busy,
            error,
            last_updated,
            launching: self.launching.load(Ordering::SeqCst),
            launch: self.launch.lock().ok().and_then(|slot| slot.clone()),
            send_shortcut: cfg.send_shortcut,
            pldmgr,
            elfldr,
            shortcut,
        }
    }

    /// Send `pldmgr.elf` to elfldr on `console:9021`, followed by the offline
    /// shortcut installer when requested. The transfers run on a background
    /// thread so the browser request can return immediately.
    pub fn request_launch(
        self: &Arc<Self>,
        console: IpAddr,
        send_shortcut: bool,
    ) -> Result<String, String> {
        if console.is_unspecified() {
            return Err("the console address is not known".to_string());
        }
        if self.launching.load(Ordering::SeqCst) {
            return Ok("Payload Manager launch is already in progress".to_string());
        }
        if let Ok(slot) = self.launch.lock() {
            if let Some(last) = slot.as_ref() {
                if last.ok && now_ms().saturating_sub(last.at) < 30_000 {
                    return Ok(format!(
                        "Payload Manager was already sent to {}",
                        last.console
                    ));
                }
            }
        }
        if self
            .launching
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok("Payload Manager launch is already in progress".to_string());
        }

        let path = self.path(Kind::Pldmgr);
        let pldmgr = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.launching.store(false, Ordering::SeqCst);
                return Err(format!("could not read {}: {err}", path.display()));
            }
        };
        if pldmgr.len() < 4 || &pldmgr[..4] != b"\x7fELF" {
            self.launching.store(false, Ordering::SeqCst);
            return Err(format!("{} is not an ELF file", path.display()));
        }

        let mut shortcut = None;
        let mut shortcut_note = None;
        if send_shortcut {
            let path = self.path(Kind::Shortcut);
            match fs::read(&path) {
                Ok(bytes) if bytes.len() >= 4 && &bytes[..4] == b"\x7fELF" => {
                    shortcut = Some(bytes);
                }
                Ok(_) => {
                    shortcut_note = Some(format!("{} is not an ELF file", path.display()));
                }
                Err(err) => {
                    shortcut_note = Some(format!("could not read {}: {err}", path.display()));
                }
            }
        }

        let payloads = Arc::clone(self);
        let console_text = console.to_string();
        let has_shortcut = shortcut.is_some();
        let launch_file: &'static str = if has_shortcut {
            "shortcut.elf + pldmgr.elf"
        } else {
            "pldmgr.elf"
        };
        let mut message = if has_shortcut {
            format!(
                "Sending the offline shortcut installer, then pldmgr.elf ({} bytes) to {}:{}",
                pldmgr.len(),
                console,
                ELFLDR_PORT
            )
        } else {
            format!(
                "Sending pldmgr.elf ({} bytes) to {}:{}",
                pldmgr.len(),
                console,
                ELFLDR_PORT
            )
        };
        if let Some(note) = &shortcut_note {
            message.push_str(&format!("; shortcut skipped: {note}"));
        }

        std::thread::spawn(move || {
            let addr = SocketAddr::new(console, ELFLDR_PORT);
            let mut parts = Vec::new();
            let mut ok = true;

            // The shortcut installer is the first payload after elfldr starts.
            if let Some(shortcut) = shortcut {
                match write_payload_to_elfldr(addr, &shortcut) {
                    Ok(outcome) => {
                        parts.push(format!("shortcut: {outcome}"));
                        // Give elfldr a moment to return to its accept loop
                        // before sending Payload Manager.
                        std::thread::sleep(Duration::from_millis(1500));
                    }
                    Err(err) => {
                        ok = false;
                        parts.push(format!("shortcut: {err}"));
                    }
                }
            } else if let Some(note) = shortcut_note {
                parts.push(format!("shortcut skipped: {note}"));
            }

            if ok {
                match write_payload_to_elfldr(addr, &pldmgr) {
                    Ok(outcome) => parts.push(format!("pldmgr: {outcome}")),
                    Err(err) => {
                        ok = false;
                        parts.push(format!("pldmgr: {err}"));
                    }
                }
            }

            let outcome = parts.join("; ");
            payloads.record_launch(&console_text, launch_file, ok, &outcome);
        });

        Ok(message)
    }

    /// Send one payload file (pldmgr, elfldr or the offline shortcut) to
    /// elfldr on `console:9021`. Used by the per-file "Send to console"
    /// buttons so each ELF can be pushed on its own.
    pub fn request_send(
        self: &Arc<Self>,
        console: IpAddr,
        kind: Kind,
    ) -> Result<String, String> {
        if console.is_unspecified() {
            return Err("the console address is not known".to_string());
        }
        if kind == Kind::Shortcut {
            // The installer is bundled; make sure the runtime copy exists.
            let _ = self.ensure_shortcut();
        }
        if self.launching.load(Ordering::SeqCst) {
            return Ok("a payload send is already in progress".to_string());
        }
        if let Ok(slot) = self.launch.lock() {
            if let Some(last) = slot.as_ref() {
                if last.ok
                    && last.file == kind.file_name()
                    && now_ms().saturating_sub(last.at) < 30_000
                {
                    return Ok(format!(
                        "{} was already sent to {}",
                        kind.file_name(),
                        last.console
                    ));
                }
            }
        }
        if self
            .launching
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok("a payload send is already in progress".to_string());
        }

        let path = self.path(kind);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.launching.store(false, Ordering::SeqCst);
                return Err(format!("could not read {}: {err}", path.display()));
            }
        };
        if bytes.len() < 4 || &bytes[..4] != b"\x7fELF" {
            self.launching.store(false, Ordering::SeqCst);
            return Err(format!("{} is not an ELF file", path.display()));
        }

        let size = bytes.len();
        let payloads = Arc::clone(self);
        let console_text = console.to_string();
        std::thread::spawn(move || {
            let addr = SocketAddr::new(console, ELFLDR_PORT);
            let (ok, parts) = match write_payload_to_elfldr(addr, &bytes) {
                Ok(outcome) => (true, vec![format!("{}: {outcome}", kind.file_name())]),
                Err(err) => (false, vec![format!("{}: {err}", kind.file_name())]),
            };
            let outcome = parts.join("; ");
            payloads.record_launch(&console_text, kind.file_name(), ok, &outcome);
        });

        Ok(format!(
            "Sending {} ({} bytes) to {}:{}",
            kind.file_name(),
            size,
            console,
            ELFLDR_PORT
        ))
    }

    /// Store the result of a payload transfer and release the launch flag.
    fn record_launch(&self, console: &str, file: &'static str, ok: bool, outcome: &str) {
        if let Ok(mut slot) = self.launch.lock() {
            *slot = Some(LaunchStatus {
                console: console.to_string(),
                file,
                ok,
                message: outcome.to_string(),
                at: now_ms(),
            });
        }
        self.launching.store(false, Ordering::SeqCst);
        eprintln!("[hub] launch on {}: {}", console, outcome);
    }

    /// Install source configured for an app port in `payloads.json`.
    pub fn app_source(&self, port: u16) -> Option<AppSource> {
        self.manifest().apps.get(&port.to_string()).cloned()
    }

    /// Bundled icon overrides: `{"apps": {port: dataURI}, "payloads": {id: dataURI}}`.
    pub fn icons(&self) -> serde_json::Value {
        serde_json::from_str(APP_ICONS_JSON)
            .unwrap_or_else(|_| serde_json::json!({ "apps": {}, "payloads": {} }))
    }

    /// The official payload repository catalog (cached for a few minutes).
    pub fn catalog(&self) -> Result<Vec<serde_json::Value>, String> {
        if let Ok(cache) = self.catalog.lock() {
            if let Some((at, items)) = cache.as_ref() {
                if at.elapsed() < CATALOG_TTL {
                    return Ok(items.clone());
                }
            }
        }

        let text = agent()
            .get(CATALOG_URL)
            .set("Accept", "application/json")
            .call()
            .map_err(|err| format!("could not load the payload catalog: {err}"))?
            .into_string()
            .map_err(|err| format!("could not read the payload catalog: {err}"))?;
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|err| format!("could not parse the payload catalog: {err}"))?;
        let icons = fetch_catalog_icons();
        let overrides: serde_json::Value =
            serde_json::from_str(APP_ICONS_JSON).unwrap_or_else(|_| serde_json::json!({}));
        let payload_icons = overrides
            .get("payloads")
            .and_then(|payloads| payloads.as_object());

        let mut items = Vec::new();
        let mut push_payload = |payload: &serde_json::Value, source_name: &str| {
            let id = payload
                .get("id")
                .and_then(|id| id.as_str())
                .or_else(|| payload.get("name").and_then(|name| name.as_str()))
                .unwrap_or("");
            if id.is_empty() || id.eq_ignore_ascii_case("pldmgr") {
                return;
            }
            let icon_key = payload
                .get("icon_key")
                .and_then(|key| key.as_str())
                .unwrap_or("");
            let icon = payload_icons
                .and_then(|map| map.get(id))
                .and_then(|value| value.as_str())
                .map(str::to_string)
                .or_else(|| icons.get(icon_key).cloned());
            items.push(serde_json::json!({
                "id": id,
                "name": payload.get("name").and_then(|v| v.as_str()).unwrap_or(id),
                "filename": payload.get("filename").and_then(|v| v.as_str()).unwrap_or(""),
                "description": payload.get("description").and_then(|v| v.as_str()).unwrap_or(""),
                "version": payload.get("version").and_then(|v| v.as_str()).unwrap_or(""),
                "category": payload.get("category").and_then(|v| v.as_str()).unwrap_or(""),
                "url": payload.get("url").and_then(|v| v.as_str()).unwrap_or(""),
                "source": payload.get("source").and_then(|v| v.as_str()).unwrap_or(""),
                "source_name": source_name,
                "icon": icon,
                "webPort": catalog_web_port(id),
            }));
        };

        if let Some(sources) = value.get("sources").and_then(|sources| sources.as_array()) {
            for source in sources {
                let source_name = source
                    .get("name")
                    .and_then(|name| name.as_str())
                    .unwrap_or("Official Repository");
                if let Some(payloads) = source.get("payloads").and_then(|list| list.as_array()) {
                    for payload in payloads {
                        push_payload(payload, source_name);
                    }
                }
            }
        } else if let Some(payloads) = value.get("payloads").and_then(|list| list.as_array()) {
            for payload in payloads {
                push_payload(payload, "Official Repository");
            }
        }

        if items.is_empty() {
            return Err("the payload catalog did not contain any payloads".to_string());
        }
        if let Ok(mut cache) = self.catalog.lock() {
            *cache = Some((Instant::now(), items.clone()));
        }
        Ok(items)
    }

    /// Install one catalog payload from the official mirror, then run it
    /// through Payload Manager.
    pub fn install_catalog_payload(
        &self,
        console: IpAddr,
        manager_port: u16,
        id: &str,
    ) -> Result<String, String> {
        let items = self.catalog()?;
        let item = items
            .iter()
            .find(|item| item.get("id").and_then(|value| value.as_str()) == Some(id))
            .ok_or_else(|| format!("{id} is not in the payload catalog"))?;
        let url = item
            .get("url")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let filename = item
            .get("filename")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        if !url.starts_with("https://github.com/itsPLK/ps5-payloads-mirror/") {
            return Err("the catalog payload URL is not from the official mirror".to_string());
        }

        let bytes = download_asset(url)?;
        let elf_name = safe_elf_name(filename);
        self.upload_and_run(console, manager_port, &elf_name, &bytes)?;
        Ok(format!(
            "Installed {elf_name} from the official repository and started it"
        ))
    }

    /// Upload an ELF to Payload Manager and run it from storage.
    fn upload_and_run(
        &self,
        console: IpAddr,
        manager_port: u16,
        elf_name: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        let base = format!("http://{}:{}", console, manager_port);
        let upload = format!(
            "{}/manage:upload?filename={}&mode=replace",
            base, elf_name
        );
        agent()
            .post(&upload)
            .set("Content-Type", "application/octet-stream")
            .set("X-PLDMGR-Request", "1")
            .send_bytes(bytes)
            .map_err(|err| {
                format!(
                    "could not upload {elf_name} to Payload Manager at {}: {err}",
                    base
                )
            })?;

        let launch = format!("{}/loadpayload:{}", base, elf_name);
        agent()
            .post(&launch)
            .set("X-PLDMGR-Request", "1")
            .call()
            .map_err(|err| format!("{elf_name} was uploaded, but launching it failed: {err}"))?;
        Ok(())
    }

    /// List the payloads currently managed by Payload Manager on the console.
    pub fn list_manager_payloads(
        &self,
        console: IpAddr,
        manager_port: u16,
    ) -> Result<Vec<serde_json::Value>, String> {
        let url = format!("http://{}:{}/list_payloads", console, manager_port);
        let text = agent()
            .get(&url)
            .call()
            .map_err(|err| format!("could not reach Payload Manager at {}: {err}", url))?
            .into_string()
            .map_err(|err| format!("could not read the Payload Manager payload list: {err}"))?;
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|err| format!("could not parse the Payload Manager payload list: {err}"))?;
        let items = value
            .get("items")
            .and_then(|items| items.as_array())
            .cloned()
            .unwrap_or_default();

        let mut payloads = Vec::new();
        for item in items {
            let filename = item
                .get("filename")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            if filename.is_empty() || filename.to_ascii_lowercase().contains("pldmgr") {
                continue;
            }
            let display = item
                .get("name")
                .and_then(|value| value.as_str())
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| filename.trim_end_matches(".elf").to_string());
            payloads.push(serde_json::json!({
                "slot": item.get("slot"),
                "filename": filename,
                "name": display,
                "version": item.get("version"),
                "author": item.get("author"),
                "description": item.get("description"),
                "kind": item.get("kind"),
            }));
        }
        Ok(payloads)
    }

    /// Ask Payload Manager to run one of its stored payloads.
    pub fn run_manager_payload(
        &self,
        console: IpAddr,
        manager_port: u16,
        slot: &str,
    ) -> Result<String, String> {
        let slot = slot.trim();
        if slot.is_empty() || slot.contains("..") || slot.starts_with('/') {
            return Err("invalid payload reference".to_string());
        }
        let url = format!(
            "http://{}:{}/loadpayload:{}",
            console,
            manager_port,
            encode_path_segment(slot)
        );
        let reply = agent()
            .post(&url)
            .set("X-PLDMGR-Request", "1")
            .call()
            .map_err(|err| format!("could not start {slot} via Payload Manager: {err}"))?
            .into_string()
            .unwrap_or_default();
        Ok(if reply.trim().is_empty() {
            format!("started {slot} via Payload Manager")
        } else {
            reply.trim().to_string()
        })
    }

    /// Download an app's ELF from its configured GitHub release, upload it to
    /// Payload Manager on the console, and launch it from there.
    pub fn install_app(
        &self,
        console: IpAddr,
        app_port: u16,
        manager_port: u16,
    ) -> Result<String, String> {
        let source = self.app_source(app_port).ok_or_else(|| {
            format!(
                "no install source configured for port {app_port}; add it under \"apps\" in payloads.json"
            )
        })?;
        let repo = source.repo.trim().trim_matches('/').to_string();
        if repo.is_empty() {
            return Err(format!(
                "the install source for port {app_port} has no GitHub repository"
            ));
        }
        let filter = source.asset.as_deref().unwrap_or("").trim().to_string();
        let versions = fetch_repo_releases(&repo, &filter)?;
        let pinned = source
            .tag
            .as_deref()
            .map(str::trim)
            .filter(|tag| !tag.is_empty());
        let version = match pinned {
            Some(tag) => versions.iter().find(|version| version.tag == tag),
            None => versions
                .iter()
                .find(|version| !version.prerelease)
                .or_else(|| versions.first()),
        }
        .ok_or_else(|| match pinned {
            Some(tag) => format!("{repo} has no release tagged {tag} with a matching ELF asset"),
            None => format!("{repo} has no release with a downloadable ELF asset"),
        })?;

        let bytes = download_asset(&version.url)?;
        let elf_name = safe_elf_name(source.elf.as_deref().unwrap_or(&version.asset));
        self.upload_and_run(console, manager_port, &elf_name, &bytes)?;

        eprintln!(
            "[hub] installed {} ({}) on {} and launched it via Payload Manager",
            elf_name,
            version.tag,
            console
        );
        Ok(format!(
            "Installed {} {} and started it via Payload Manager",
            elf_name, version.tag
        ))
    }

    /// Called once at startup. Existing files are kept; the latest release is
    /// fetched only when a payload is missing or the saved selection is
    /// `latest` and a newer release exists.
    pub fn ensure(&self, cfg: &PayloadsConfig) -> Result<(), String> {
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("a payload download is already running".to_string());
        }

        let mut errors = Vec::new();
        for kind in Kind::ALL {
            let path = self.path(kind);
            let present = path.is_file();
            let (versions, versions_error) = self.versions(kind, false);
            let wanted = match resolve(&versions, selection(cfg, kind)) {
                Ok(wanted) => wanted,
                Err(err) => {
                    // A missing file is a real problem; an existing file can
                    // stay as-is when GitHub is unreachable.
                    if !present {
                        errors.push(format!("{}: {err}", kind.label()));
                    }
                    continue;
                }
            };

            let size = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            let manifest = self.manifest();
            let installed_tag = manifest
                .get(kind)
                .as_ref()
                .filter(|installed| present && installed.size == size)
                .map(|installed| installed.tag.clone());
            let should_download = !present
                || (selection(cfg, kind) == LATEST
                    && installed_tag.as_deref() != Some(&wanted.tag));

            if !should_download {
                continue;
            }

            if let Err(err) = self.download(kind, &wanted) {
                let message = format!("{}: {err}", kind.label());
                if !present {
                    errors.push(message);
                } else {
                    eprintln!("[hub] payload update skipped: {message}");
                }
            } else if let Some(version_error) = versions_error {
                eprintln!("[hub] {}: {version_error}", kind.label());
            }
        }

        self.busy.store(false, Ordering::SeqCst);

        if errors.is_empty() {
            self.set_error(None);
            if let Ok(mut slot) = self.last_updated.lock() {
                *slot = Some(now_ms());
            }
            Ok(())
        } else {
            let message = errors.join("; ");
            self.set_error(Some(message.clone()));
            Err(message)
        }
    }

    fn bundled_status(&self) -> PayloadStatus {
        let path = self.path(Kind::Shortcut);
        let size = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        let present = path.is_file();
        PayloadStatus {
            key: Kind::Shortcut.key(),
            label: Kind::Shortcut.label(),
            file: Kind::Shortcut.file_name(),
            path: path.display().to_string(),
            present,
            size,
            selected: "bundled".to_string(),
            version: Some(BUNDLED_SHORTCUT_VERSION.to_string()),
            installed_tag: present.then(|| "bundled".to_string()),
            installed_asset: present.then(|| "bundled".to_string()),
            installed_at: None,
            latest: Some("bundled".to_string()),
            versions: Vec::new(),
            versions_error: None,
        }
    }

    /// Seed known per-app install sources into `payloads.json`. Existing
    /// entries are never overwritten, so user edits win.
    pub fn ensure_app_sources(&self) -> Result<(), String> {
        // port, repository, asset filter, pinned tag, stored ELF name
        let defaults: &[(&str, &str, Option<&str>, Option<&str>, &str)] = &[
            ("8097", "quer3q/kraken-mount", Some("kraken-mount.elf"), None, "kraken-mount.elf"),
            ("6969", "aloksaurabh/elf-arsenal", Some("elf-arsenal.elf"), None, "elf-arsenal.elf"),
            ("2878", "MiladRTX/Breeze", Some("breeze.elf"), None, "breeze.elf"),
            ("7070", "notmaj0r/ProsperoMgr", Some("ProsperoMgr.elf"), None, "ProsperoMgr.elf"),
            (
                "8585",
                "smoxa/ps5-new-overlay",
                Some("ps5-overlay-kus_*.elf"),
                None,
                "ps5-overlay-kus.elf",
            ),
            (
                "8888",
                "seregonwar/zftpd",
                Some("zftpd-ps5-zhttp-*.elf"),
                None,
                "zftpd-ps5-zhttp.elf",
            ),
            ("6800", "owendswang/ps5-aria2", Some("aria2-*.elf"), None, "aria2.elf"),
            (
                "6970",
                "pegasus-ps5/pegasus-dl",
                Some("pegasus_dl.elf"),
                Some("v1.11.0"),
                "pegasus_dl.elf",
            ),
            (
                "6971",
                "tsuramatsu1/apr-emu-updater",
                Some("apr_emu_updater*.elf"),
                None,
                "apr_emu_updater.elf",
            ),
            ("7777", "KarnerF/SMPlusGui", Some("SMPlusGui_*.elf"), None, "SMPlusGui.elf"),
            (
                "8095",
                "diegobarbosaa/OmniPad-PS5",
                Some("OmniPad-PS5-*.elf"),
                None,
                "OmniPad-PS5.elf",
            ),
            (
                "5910",
                "juma-sayeh/PS5-Game-Compressor",
                Some("game-compressor.elf"),
                None,
                "game-compressor.elf",
            ),
        ];

        let mut manifest = self.manifest();
        let mut changed = false;
        for entry in defaults {
            let (port, repo, asset, tag, elf) = *entry;
            if manifest.apps.contains_key(port) {
                continue;
            }
            manifest.apps.insert(
                port.to_string(),
                AppSource {
                    repo: repo.to_string(),
                    asset: asset.map(str::to_string),
                    tag: tag.map(str::to_string),
                    elf: Some(elf.to_string()),
                    name: None,
                },
            );
            changed = true;
        }
        if changed {
            self.save_manifest(&manifest)?;
            eprintln!("[hub] seeded app install sources in payloads.json");
        }
        Ok(())
    }

    /// Write the bundled Really No Limits shortcut installer to the payload
    /// folder. A different build on disk is replaced so app updates ship with
    /// the installer too.
    pub fn ensure_shortcut(&self) -> Result<(), String> {
        let destination = self.path(Kind::Shortcut);
        if fs::metadata(&destination).map(|meta| meta.len()).unwrap_or(0)
            == BUNDLED_SHORTCUT.len() as u64
        {
            if let Ok(existing) = fs::read(&destination) {
                if existing == BUNDLED_SHORTCUT {
                    return Ok(());
                }
            }
        }
        write_atomic(&destination, BUNDLED_SHORTCUT)?;
        eprintln!(
            "[hub] seeded bundled offline shortcut ({} bytes)",
            BUNDLED_SHORTCUT.len()
        );
        Ok(())
    }

    /// Seed `src/ps5/kexp.bin` from the local source file, or from the bundled
    /// copy when the source is unavailable. An existing file is preserved
    /// unless `kexp_source` is explicitly configured.
    pub fn ensure_kexp(&self, cfg: &PayloadsConfig) -> Result<(), String> {
        let destination = self.dir.join("kexp.bin");
        let destination_exists = destination.is_file();
        let explicit = cfg.kexp_source.trim();
        let destination_is_bundled = destination_exists
            && fs::read(&destination)
                .map(|bytes| bytes == KEXP_BYTES)
                .unwrap_or(false);

        let mut sources = Vec::new();
        if !explicit.is_empty() {
            sources.push(PathBuf::from(explicit));
        } else if !destination_exists || destination_is_bundled {
            // Use the provided local build on first run, and let a replaced
            // download file take over while the seeded copy is untouched.
            #[cfg(windows)]
            if !DEFAULT_KEXP_SOURCE.is_empty() {
                sources.push(PathBuf::from(DEFAULT_KEXP_SOURCE));
            }
            if let Some(home) = home_dir() {
                sources.push(home.join("Downloads").join("kexp_2026_05_25.bin"));
            }
        }

        for source in sources {
            if !source.is_file() {
                continue;
            }
            let bytes = fs::read(&source)
                .map_err(|err| format!("could not read {}: {err}", source.display()))?;
            if bytes.is_empty() {
                return Err(format!("{} is empty", source.display()));
            }
            if destination_exists {
                if let Ok(existing) = fs::read(&destination) {
                    if existing == bytes {
                        return Ok(());
                    }
                }
            }
            write_atomic(&destination, &bytes)?;
            eprintln!("[hub] imported kexp from {}", source.display());
            return Ok(());
        }

        if destination_exists {
            return Ok(());
        }

        write_atomic(&destination, KEXP_BYTES)?;
        eprintln!("[hub] seeded kexp.bin from the bundled copy");
        Ok(())
    }

    /// Download the versions selected in the Wobkot panel, replacing the files
    /// on disk.
    pub fn refresh(&self, cfg: &PayloadsConfig) -> Result<(), String> {
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("a payload download is already running".to_string());
        }

        let result = self.refresh_inner(cfg);
        self.busy.store(false, Ordering::SeqCst);

        match result {
            Ok(()) => {
                self.set_error(None);
                if let Ok(mut slot) = self.last_updated.lock() {
                    *slot = Some(now_ms());
                }
                Ok(())
            }
            Err(err) => {
                self.set_error(Some(err.clone()));
                Err(err)
            }
        }
    }

    /// Refresh one payload file. The offline shortcut is bundled, so refreshing
    /// it restores the copy shipped with the client.
    pub fn refresh_one(&self, cfg: &PayloadsConfig, kind: Kind) -> Result<(), String> {
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("a payload download is already running".to_string());
        }

        let result = if kind == Kind::Shortcut {
            self.ensure_shortcut()
        } else {
            self.download_kind(cfg, kind)
        };
        self.busy.store(false, Ordering::SeqCst);

        match result {
            Ok(()) => {
                self.set_error(None);
                if let Ok(mut slot) = self.last_updated.lock() {
                    *slot = Some(now_ms());
                }
                Ok(())
            }
            Err(err) => {
                self.set_error(Some(err.clone()));
                Err(err)
            }
        }
    }

    /// Resolve the selected release for `kind` and replace the file on disk.
    fn download_kind(&self, cfg: &PayloadsConfig, kind: Kind) -> Result<(), String> {
        let (versions, versions_error) = self.versions(kind, true);
        let wanted = resolve(&versions, selection(cfg, kind)).map_err(|err| match versions_error {
            Some(extra) => format!("{}: {err} ({extra})", kind.label()),
            None => format!("{}: {err}", kind.label()),
        })?;
        self.download(kind, &wanted)
    }

    fn refresh_inner(&self, cfg: &PayloadsConfig) -> Result<(), String> {
        let mut errors = Vec::new();
        for kind in Kind::ALL {
            // Force a release-list refresh so "Latest" picks up new tags.
            let (versions, versions_error) = self.versions(kind, true);
            let wanted = match resolve(&versions, selection(cfg, kind)) {
                Ok(wanted) => wanted,
                Err(err) => {
                    let message = match versions_error {
                        Some(extra) => format!("{}: {err} ({extra})", kind.label()),
                        None => format!("{}: {err}", kind.label()),
                    };
                    errors.push(message);
                    continue;
                }
            };
            if let Err(err) = self.download(kind, &wanted) {
                errors.push(format!("{}: {err}", kind.label()));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    fn versions(&self, kind: Kind, force: bool) -> (Vec<VersionInfo>, Option<String>) {
        if !force {
            if let Ok(cache) = self.cache.lock() {
                if let Some(entry) = cache.get(&kind) {
                    if entry
                        .fetched
                        .map(|at| at.elapsed() < RELEASES_TTL)
                        .unwrap_or(false)
                    {
                        return (entry.versions.clone(), None);
                    }
                }
            }
        }

        match fetch_releases(kind) {
            Ok(versions) => {
                if let Ok(mut cache) = self.cache.lock() {
                    cache.insert(
                        kind,
                        CacheEntry {
                            fetched: Some(Instant::now()),
                            versions: versions.clone(),
                        },
                    );
                }
                (versions, None)
            }
            Err(err) => {
                let stale = self
                    .cache
                    .lock()
                    .ok()
                    .and_then(|cache| cache.get(&kind).map(|entry| entry.versions.clone()))
                    .unwrap_or_default();
                (stale, Some(err))
            }
        }
    }

    fn download(&self, kind: Kind, version: &VersionInfo) -> Result<(), String> {
        fs::create_dir_all(&self.dir)
            .map_err(|err| format!("could not create {}: {err}", self.dir.display()))?;

        let agent = agent();
        let response = agent
            .get(&version.url)
            .set("Accept", "application/octet-stream")
            .call()
            .map_err(|err| format!("could not download {}: {err}", version.asset))?;

        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(MAX_ASSET_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|err| format!("could not read {}: {err}", version.asset))?;

        if bytes.len() as u64 > MAX_ASSET_BYTES {
            return Err(format!(
                "{} is larger than the {} MB payload limit",
                version.asset,
                MAX_ASSET_BYTES / (1024 * 1024)
            ));
        }
        if bytes.len() < 4 || &bytes[..4] != b"\x7fELF" {
            return Err(format!(
                "{} is not an ELF file (the download may have been blocked)",
                version.asset
            ));
        }

        let destination = self.path(kind);
        let temporary = self.dir.join(format!(".{}.part", kind.file_name()));
        fs::write(&temporary, &bytes)
            .map_err(|err| format!("could not write {}: {err}", temporary.display()))?;
        fs::rename(&temporary, &destination).map_err(|err| {
            let _ = fs::remove_file(&temporary);
            format!("could not replace {}: {err}", destination.display())
        })?;

        let mut manifest = self.manifest();
        manifest.set(
            kind,
            Installed {
                tag: version.tag.clone(),
                asset: version.asset.clone(),
                size: bytes.len() as u64,
                downloaded_at: now_ms(),
            },
        );
        self.save_manifest(&manifest)?;

        eprintln!(
            "[hub] downloaded {} {} ({} bytes) to {}",
            kind.label(),
            version.tag,
            bytes.len(),
            destination.display()
        );
        Ok(())
    }
}

/// elfldr accepts a raw ELF stream on port 9021. Connect, write the file, and
/// read the loader's short reply when it sends one.
fn write_payload_to_elfldr(addr: SocketAddr, bytes: &[u8]) -> Result<String, String> {
    let deadline = Instant::now() + LAUNCH_RETRY_WINDOW;
    let mut last_error: String;

    loop {
        match TcpStream::connect_timeout(&addr, LAUNCH_CONNECT_TIMEOUT) {
            Ok(mut stream) => {
                stream.set_write_timeout(Some(LAUNCH_WRITE_TIMEOUT)).ok();
                if let Err(err) = stream.write_all(bytes) {
                    return Err(format!("could not send to elfldr at {addr}: {err}"));
                }
                let _ = stream.shutdown(Shutdown::Write);

                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let mut reply = [0u8; 256];
                let count = stream.read(&mut reply).unwrap_or(0);
                let reply = String::from_utf8_lossy(&reply[..count]).trim().to_string();

                return Ok(if reply.is_empty() {
                    format!("sent {} bytes to elfldr at {addr}", bytes.len())
                } else {
                    format!("sent {} bytes to elfldr at {addr}: {reply}", bytes.len())
                });
            }
            Err(err) => {
                last_error = err.to_string();
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }

    Err(format!("could not reach elfldr at {addr}: {last_error}"))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
    }
    let temporary = path.with_extension("part");
    fs::write(&temporary, bytes)
        .map_err(|err| format!("could not write {}: {err}", temporary.display()))?;
    fs::rename(&temporary, path).map_err(|err| {
        let _ = fs::remove_file(&temporary);
        format!("could not replace {}: {err}", path.display())
    })
}

/// User home directory, used to look for a local `kexp.bin` download.
fn home_dir() -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

fn selection<'a>(cfg: &'a PayloadsConfig, kind: Kind) -> &'a str {
    let value = match kind {
        Kind::Pldmgr => &cfg.pldmgr,
        Kind::Elfldr => &cfg.elfldr,
        Kind::Shortcut => LATEST,
    };
    let value = value.trim();
    if value.is_empty() {
        LATEST
    } else {
        value
    }
}

pub fn normalize_selection(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case(LATEST) {
        LATEST.to_string()
    } else {
        value.chars().take(120).collect()
    }
}

fn latest_tag(versions: &[VersionInfo]) -> Option<String> {
    versions
        .iter()
        .find(|version| !version.prerelease)
        .or_else(|| versions.first())
        .map(|version| version.tag.clone())
}

fn resolve<'a>(versions: &'a [VersionInfo], requested: &str) -> Result<&'a VersionInfo, String> {
    if requested.eq_ignore_ascii_case(LATEST) {
        return versions
            .iter()
            .find(|version| !version.prerelease)
            .or_else(|| versions.first())
            .ok_or_else(|| "no releases with a downloadable ELF asset were found".to_string());
    }

    versions
        .iter()
        .find(|version| version.tag.eq_ignore_ascii_case(requested))
        .ok_or_else(|| format!("version {requested} was not found in the release list"))
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .user_agent(USER_AGENT)
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(READ_TIMEOUT)
        .timeout_write(READ_TIMEOUT)
        .build()
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    #[serde(default)]
    size: u64,
    browser_download_url: String,
}

/// Repository icon map (icon_key -> data URI) published next to the catalog.
fn fetch_catalog_icons() -> HashMap<String, String> {
    let url = "https://itsplk.github.io/ps5-payloads-mirror/icons.json";
    let response = match agent().get(url).call() {
        Ok(response) => response,
        Err(_) => return HashMap::new(),
    };
    let text = match response.into_string() {
        Ok(text) => text,
        Err(_) => return HashMap::new(),
    };
    let value: serde_json::Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => return HashMap::new(),
    };
    let mut icons = HashMap::new();
    if let Some(map) = value.get("icons").and_then(|icons| icons.as_object()) {
        for (key, data) in map {
            if let Some(data) = data.as_str() {
                if data.starts_with("data:image/") {
                    icons.insert(key.clone(), data.to_string());
                }
            }
        }
    }
    icons
}

/// HTTP port served by a payload's own web interface, when it has one.
fn catalog_web_port(id: &str) -> Option<u16> {
    match id {
        "pldmgr" => Some(8084),
        "websrv" => Some(8080),
        "ps5-app-dumper" => Some(8081),
        "ps5upload" => Some(9180),
        "ps5-disk-space-analyzer" => Some(8833),
        "ps5-dump-forge" => Some(8095),
        "ps5-web-file-manager" => Some(8888),
        "zftpd" => Some(8888),
        "garlic-savemgr" => Some(8082),
        "PKG-Manager" => Some(8844),
        "PrefBar" => Some(8998),
        "BFpilot" => Some(5905),
        "CheatRunner" => Some(9999),
        "ShadowMountPlus" => Some(10101),
        "onionHEN" => Some(12800),
        "ps4mount" => Some(8770),
        "LiveShell" => Some(9050),
        "ps-patch-system" => Some(23900),
        "WelcomeHubActivator" => Some(7777),
        _ => None,
    }
}

/// Download a payload asset and verify it is an ELF within the size limit.
fn download_asset(url: &str) -> Result<Vec<u8>, String> {
    let response = agent()
        .get(url)
        .set("Accept", "application/octet-stream")
        .call()
        .map_err(|err| format!("could not download {url}: {err}"))?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_ASSET_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("could not read {url}: {err}"))?;
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return Err(format!(
            "{url} is larger than the {} MB payload limit",
            MAX_ASSET_BYTES / (1024 * 1024)
        ));
    }
    if bytes.len() < 4 || &bytes[..4] != b"\x7fELF" {
        return Err(format!(
            "{url} is not an ELF file (the download may have been blocked)"
        ));
    }
    Ok(bytes)
}

fn fetch_releases(kind: Kind) -> Result<Vec<VersionInfo>, String> {    match fetch_api_releases(kind) {
        Ok(versions) => Ok(versions),
        Err(api_error) => fetch_atom_releases(kind).map_err(|feed_error| {
            format!("{api_error}; the releases feed fallback also failed: {feed_error}")
        }),
    }
}

/// Release list for an arbitrary repository, used by app install sources.
fn fetch_repo_releases(repo: &str, asset_filter: &str) -> Result<Vec<VersionInfo>, String> {
    match fetch_api_releases_for(repo, asset_filter) {
        Ok(versions) => Ok(versions),
        Err(api_error) => fetch_atom_releases_for(repo, asset_filter).map_err(|feed_error| {
            format!("{api_error}; the releases feed fallback also failed: {feed_error}")
        }),
    }
}

fn asset_matches(name: &str, filter: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with(".elf") {
        return false;
    }
    let filter = filter.trim().to_ascii_lowercase();
    if filter.is_empty() {
        return true;
    }
    if !filter.contains('*') {
        return lower == filter;
    }

    // Simple glob: '*' matches any run of characters. A leading pattern is
    // anchored at the start, a trailing one at the end.
    let parts: Vec<&str> = filter.split('*').collect();
    let mut pos = 0usize;
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if index == 0 {
            if !lower.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else {
            match lower[pos..].find(part) {
                Some(found) => pos += found + part.len(),
                None => return false,
            }
        }
    }
    if !filter.ends_with('*') {
        if let Some(last) = parts.iter().rev().find(|part| !part.is_empty()) {
            if !lower.ends_with(last) {
                return false;
            }
        }
    }
    true
}

fn fetch_api_releases_for(repo: &str, asset_filter: &str) -> Result<Vec<VersionInfo>, String> {
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=50");
    let response = agent()
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|err| format!("GitHub release list unavailable: {err}"))?;
    let text = response
        .into_string()
        .map_err(|err| format!("could not read the GitHub release list: {err}"))?;
    let releases: Vec<GhRelease> = serde_json::from_str(&text)
        .map_err(|err| format!("could not parse the GitHub release list: {err}"))?;

    let mut versions = Vec::new();
    for release in releases {
        if release.draft {
            continue;
        }
        let Some(asset) = release
            .assets
            .into_iter()
            .find(|asset| asset_matches(&asset.name, asset_filter))
        else {
            continue;
        };
        if !asset.browser_download_url.starts_with("https://") {
            continue;
        }
        versions.push(VersionInfo {
            name: release.name.unwrap_or_else(|| release.tag_name.clone()),
            tag: release.tag_name,
            published_at: release.published_at,
            prerelease: release.prerelease,
            asset: asset.name,
            size: asset.size,
            url: asset.browser_download_url,
        });
    }

    if versions.is_empty() {
        Err(format!(
            "{repo} has no release with a matching .elf asset"
        ))
    } else {
        Ok(versions)
    }
}

fn fetch_atom_releases_for(repo: &str, asset_filter: &str) -> Result<Vec<VersionInfo>, String> {
    let asset = asset_filter.trim();
    if asset.is_empty() {
        return Err(
            "set an exact \"asset\" name in payloads.json to use the release feed fallback"
                .to_string(),
        );
    }
    if !asset.to_ascii_lowercase().ends_with(".elf") {
        return Err("the configured install asset is not an .elf file".to_string());
    }
    if asset.contains('*') {
        return Err(
            "wildcard asset patterns need the GitHub API; the release feed fallback cannot resolve them"
                .to_string(),
        );
    }

    let url = format!("https://github.com/{repo}/releases.atom");
    let response = agent()
        .get(&url)
        .set("Accept", "application/atom+xml")
        .call()
        .map_err(|err| format!("release feed unavailable: {err}"))?;
    let text = response
        .into_string()
        .map_err(|err| format!("could not read the release feed: {err}"))?;

    let mut versions = Vec::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("<entry>") {
        let after = &rest[start + "<entry>".len()..];
        let Some(end) = after.find("</entry>") else {
            break;
        };
        let entry = &after[..end];
        rest = &after[end + "</entry>".len()..];

        let Some(title) = xml_tag(entry, "title") else {
            continue;
        };
        let tag = unescape_xml(&title).trim().to_string();
        if tag.is_empty() {
            continue;
        }
        let download = format!(
            "https://github.com/{repo}/releases/download/{}/{}",
            tag, asset
        );
        versions.push(VersionInfo {
            name: tag.clone(),
            published_at: xml_tag(entry, "updated").map(|value| value.trim().to_string()),
            tag,
            prerelease: false,
            asset: asset.to_string(),
            size: 0,
            url: download,
        });
    }

    if versions.is_empty() {
        Err("the release feed did not contain any entries".to_string())
    } else {
        Ok(versions)
    }
}

/// Percent-encode a value used as a single URL path or query segment.
fn encode_path_segment(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Keep an uploaded payload name to a safe subset of characters.
fn safe_elf_name(candidate: &str) -> String {
    let base = candidate
        .rsplit(|c: char| c == '/' || c == '\\')
        .next()
        .unwrap_or(candidate)
        .trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('.').to_string();
    if cleaned.is_empty() {
        "payload.elf".to_string()
    } else if cleaned.to_ascii_lowercase().ends_with(".elf") {
        cleaned
    } else {
        format!("{cleaned}.elf")
    }
}

fn fetch_api_releases(kind: Kind) -> Result<Vec<VersionInfo>, String> {
    let url = format!(
        "https://api.github.com/repos/{}/releases?per_page=50",
        kind.repo()
    );
    let response = agent()
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|err| format!("GitHub release list unavailable: {err}"))?;

    let text = response
        .into_string()
        .map_err(|err| format!("could not read the GitHub release list: {err}"))?;
    let releases: Vec<GhRelease> = serde_json::from_str(&text)
        .map_err(|err| format!("could not parse the GitHub release list: {err}"))?;

    let mut versions = Vec::new();
    for release in releases {
        if release.draft {
            continue;
        }
        let Some(asset) = release
            .assets
            .into_iter()
            .find(|asset| kind.matches_asset(&asset.name))
        else {
            continue;
        };
        if !asset.browser_download_url.starts_with("https://") {
            continue;
        }
        versions.push(VersionInfo {
            name: release.name.unwrap_or_else(|| release.tag_name.clone()),
            tag: release.tag_name,
            published_at: release.published_at,
            prerelease: release.prerelease,
            asset: asset.name,
            size: asset.size,
            url: asset.browser_download_url,
        });
    }

    if versions.is_empty() {
        Err(format!("{} has no release with a .elf asset", kind.repo()))
    } else {
        Ok(versions)
    }
}

/// The unauthenticated GitHub API allows only 60 requests per hour. When that
/// limit is reached (or the API is blocked), the public Atom feed still lists
/// the recent tags. Asset names are deterministic, so the download URLs can be
/// built from the tag.
fn fetch_atom_releases(kind: Kind) -> Result<Vec<VersionInfo>, String> {
    let url = format!("https://github.com/{}/releases.atom", kind.repo());
    let response = agent()
        .get(&url)
        .set("Accept", "application/atom+xml")
        .call()
        .map_err(|err| format!("release feed unavailable: {err}"))?;
    let text = response
        .into_string()
        .map_err(|err| format!("could not read the release feed: {err}"))?;

    let mut versions = Vec::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("<entry>") {
        let after = &rest[start + "<entry>".len()..];
        let Some(end) = after.find("</entry>") else {
            break;
        };
        let entry = &after[..end];
        rest = &after[end + "</entry>".len()..];

        let Some(title) = xml_tag(entry, "title") else {
            continue;
        };
        let tag = unescape_xml(&title).trim().to_string();
        if tag.is_empty() {
            continue;
        }
        let published_at = xml_tag(entry, "updated").map(|value| value.trim().to_string());
        let asset = kind.asset_for_tag(&tag);
        let url = format!(
            "https://github.com/{}/releases/download/{}/{}",
            kind.repo(),
            tag,
            asset
        );
        versions.push(VersionInfo {
            name: tag.clone(),
            tag,
            published_at,
            prerelease: false,
            asset,
            size: 0,
            url,
        });
    }

    if versions.is_empty() {
        Err("the release feed did not contain any entries".to_string())
    } else {
        Ok(versions)
    }
}

fn xml_tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = xml.find(&open)? + open.len();
    let rest = &xml[start..];
    let end = rest.find(&close)?;
    Some(rest[..end].to_string())
}

fn unescape_xml(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(tag: &str, prerelease: bool) -> VersionInfo {
        VersionInfo {
            tag: tag.to_string(),
            name: tag.to_string(),
            published_at: None,
            prerelease,
            asset: "payload.elf".to_string(),
            size: 4,
            url: "https://example.invalid/payload.elf".to_string(),
        }
    }

    #[test]
    fn resolves_latest_to_first_stable_release() {
        let versions = vec![version("v2", true), version("v1", false)];
        assert_eq!(resolve(&versions, LATEST).unwrap().tag, "v1");
        assert_eq!(resolve(&versions, "v2").unwrap().tag, "v2");
        assert!(resolve(&versions, "v0").is_err());
    }

    #[test]
    fn parses_app_install_sources_and_sanitizes_names() {
        let manifest: Manifest = serde_json::from_str(
            r#"{"apps":{"6969":{"repo":"owner/repo","asset":"app.elf","elf":"Elf-Arsenal.elf"}}}"#,
        )
        .unwrap();
        let source = manifest.apps.get("6969").unwrap();
        assert_eq!(source.repo, "owner/repo");
        assert_eq!(source.asset.as_deref(), Some("app.elf"));
        assert_eq!(source.elf.as_deref(), Some("Elf-Arsenal.elf"));

        assert_eq!(safe_elf_name("Elf-Arsenal.v1.elf"), "Elf-Arsenal.v1.elf");
        assert_eq!(safe_elf_name("../../evil.sh"), "evil.sh.elf");
        assert_eq!(safe_elf_name("app"), "app.elf");
        assert_eq!(safe_elf_name(""), "payload.elf");
    }

    #[test]
    fn normalizes_selections() {
        assert_eq!(normalize_selection(""), LATEST);
        assert_eq!(normalize_selection(" LATEST "), LATEST);
        assert_eq!(normalize_selection(" v0.6.4 "), "v0.6.4");
    }

    #[test]
    fn matches_the_expected_assets() {
        assert!(Kind::Pldmgr.matches_asset("pldmgr_v0.6.4.elf"));
        assert!(Kind::Pldmgr.matches_asset("pldmgr-v0.1.1.elf"));
        assert!(!Kind::Pldmgr.matches_asset("elfldr-ps5.elf"));
        assert!(Kind::Elfldr.matches_asset("elfldr-ps5.elf"));
        assert!(!Kind::Elfldr.matches_asset("Payload.zip"));
        assert!(!Kind::Elfldr.matches_asset("elfldr-ps4.elf"));
        assert!(Kind::Shortcut.matches_asset("webkit-autoloader-installer_v0.8.4.elf"));
        assert!(!Kind::Shortcut.matches_asset("webkit-autoloader-host_v0.8.4.py"));
    }

    #[test]
    fn matches_app_asset_wildcards() {
        assert!(asset_matches("ps5-overlay-kus_v1.0.19.elf", "ps5-overlay-kus_*.elf"));
        assert!(asset_matches("zftpd-ps5-zhttp-v1.7.1.elf", "zftpd-ps5-zhttp-*.elf"));
        assert!(asset_matches("aria2-v1.37.0-3.elf", "aria2-*.elf"));
        assert!(asset_matches("apr_emu_updater_v2.0.6.elf", "apr_emu_updater*.elf"));
        assert!(asset_matches("SMPlusGui_v1.0.1.elf", "SMPlusGui_*.elf"));
        assert!(!asset_matches("overlay_payload.elf", "ps5-overlay-kus_*.elf"));
        assert!(!asset_matches("breeze.elf", "other_*.elf"));
    }

    #[test]
    fn atom_fallback_builds_asset_names() {
        assert_eq!(Kind::Pldmgr.asset_for_tag("v0.6.4"), "pldmgr_v0.6.4.elf");
        assert_eq!(Kind::Pldmgr.asset_for_tag("v0.1.1"), "pldmgr-v0.1.1.elf");
        assert_eq!(Kind::Elfldr.asset_for_tag("v0.28"), "elfldr-ps5.elf");
        assert_eq!(
            Kind::Shortcut.asset_for_tag("v0.8.4"),
            "webkit-autoloader-installer_v0.8.4.elf"
        );
    }

    #[test]
    fn parses_atom_fields() {
        let xml = "<entry><updated>2026-01-01T00:00:00Z</updated><title>v1.2.3</title></entry>";
        assert_eq!(xml_tag(xml, "title").as_deref(), Some("v1.2.3"));
        assert_eq!(unescape_xml("a &amp; b"), "a & b");
    }

    #[test]
    fn bundled_shortcut_is_the_really_no_limits_build() {
        let contains = |needle: &[u8]| {
            BUNDLED_SHORTCUT
                .windows(needle.len())
                .any(|window| window == needle)
        };
        assert!(BUNDLED_SHORTCUT.len() > 1_000_000);
        assert!(contains(b"Really No Limits"));
        // Keep the known-working title ID so the installer updates the
        // existing homescreen app in place instead of creating an unseen one.
        assert!(contains(b"NEOH00001"));
    }

    #[test]
    fn sends_payload_bytes_to_elfldr() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let payload = b"\x7fELF-test-payload".to_vec();
        let expected = payload.clone();

        let receiver = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            stream.read_to_end(&mut received).unwrap();
            stream.write_all(b"[elfldr.elf] ok\n").unwrap();
            received
        });

        let result = write_payload_to_elfldr(addr, &payload);
        let received = receiver.join().unwrap();

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(received, expected);
    }
}
