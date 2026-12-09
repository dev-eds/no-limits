use std::fs;
use std::path::{Component, Path};

use serde::Serialize;

/// Everything from the wobkot project except the exploit payloads. Payloads are
/// supplied by the user in the writable runtime folder and served from disk.
const EMBEDDED: &[(&str, &[u8])] = &[
    ("index.html", include_bytes!("../../site/wobkot/index.html")),
    ("README.md", include_bytes!("../../site/wobkot/README.md")),
    ("LICENSE.txt", include_bytes!("../../site/wobkot/LICENSE.txt")),
    ("host.py", include_bytes!("../../site/wobkot/host.py")),
    ("localhost.pem", include_bytes!("../../site/wobkot/localhost.pem")),
    (".gitignore", include_bytes!("../../site/wobkot/.gitignore")),
    (".prettierrc", include_bytes!("../../site/wobkot/.prettierrc")),
    ("src/main.js", include_bytes!("../../site/wobkot/src/main.js")),
    ("src/misc.js", include_bytes!("../../site/wobkot/src/misc.js")),
    (
        "src/userland.js",
        include_bytes!("../../site/wobkot/src/userland.js"),
    ),
    ("src/kernel.js", include_bytes!("../../site/wobkot/src/kernel.js")),
    ("src/lapse.js", include_bytes!("../../site/wobkot/src/lapse.js")),
    ("src/thread.js", include_bytes!("../../site/wobkot/src/thread.js")),
    ("src/worker.js", include_bytes!("../../site/wobkot/src/worker.js")),
    (
        "src/ps4/impl.js",
        include_bytes!("../../site/wobkot/src/ps4/impl.js"),
    ),
    (
        "src/ps5/impl.js",
        include_bytes!("../../site/wobkot/src/ps5/impl.js"),
    ),
    (
        "src/ps5/relapse.js",
        include_bytes!("../../site/wobkot/src/ps5/relapse.js"),
    ),
];

/// Bump when the seeded Wobkot page scripts change. The app then replaces the
/// previously seeded copies once; later user edits are preserved.
const RUNTIME_VERSION: &str = "2026-11-28-rnl4";

/// Scripts owned by the client and refreshed on a runtime version change.
const RUNTIME_SCRIPTS: &[&str] = &[
    "index.html",
    "src/main.js",
    "src/kernel.js",
    "src/ps5/impl.js",
];

const PAYLOAD_NOTE: &str = "\
Wobkot payloads
===============
Place the exploit files here, preserving the paths:

PS5 (firmware 3.00 - 13.60):
  src\\ps5\\kexp.bin
  src\\ps5\\pldmgr.elf
  src\\ps5\\elfldr.elf
  src\\ps5\\shortcut.elf

  The desktop client seeds kexp.bin and shortcut.elf from its bundled copies
  and downloads the Payload Manager and elfldr releases selected in the
  Wobkot panel. After elfldr starts, the exploit asks the hub to send
  shortcut.elf first, then pldmgr.elf, to the console's elfldr on port 9021.
  shortcut.elf is the Really No Limits offline installer (custom WebKit
  Autoloader build). It caches its page, creates a homescreen app, and exits.
  Reboot once after it finishes.

PS4 (firmware 9.00 - 12.02):
  src\\ps4\\payload.bin

The app serves this folder at /wobkot/. Page scripts are refreshed when the
client runtime version changes; payloads and later edits persist.
";

#[derive(Debug, Clone, Serialize)]
pub struct Ps5Payloads {
    pub kexp: bool,
    pub pldmgr: bool,
    pub elfldr: bool,
    /// kexp + elfldr, the pair the jailbreak script needs to start.
    pub ready: bool,
    /// Also has Payload Manager available.
    pub complete: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Ps4Payloads {
    pub payload: bool,
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct WobkotStatus {
    pub root: String,
    pub url: &'static str,
    pub ps5: Ps5Payloads,
    pub ps4: Ps4Payloads,
    pub ready: bool,
}

/// Create the writable wobkot folder and seed the imported source files.
/// Existing files (including user payloads and edits) are left untouched.
pub fn ensure_runtime(root: &Path) -> Result<(), String> {
    for (rel, bytes) in EMBEDDED {
        let path = root.join(rel);
        if path.exists() {
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
        }
        fs::write(&path, bytes)
            .map_err(|err| format!("could not write {}: {err}", path.display()))?;
    }

    fs::create_dir_all(root.join("src/ps5"))
        .map_err(|err| format!("could not create payload folder: {err}"))?;
    fs::create_dir_all(root.join("src/ps4"))
        .map_err(|err| format!("could not create payload folder: {err}"))?;

    // A runtime version change replaces the client-owned page scripts once.
    // Payloads and later user edits are never touched by this step.
    let marker = root.join(".really-no-limits-wobkot-version");
    let installed = fs::read_to_string(&marker).unwrap_or_default();
    if installed.trim() != RUNTIME_VERSION {
        for rel in RUNTIME_SCRIPTS {
            if let Some((_, bytes)) = EMBEDDED.iter().find(|(name, _)| *name == *rel) {
                let path = root.join(rel);
                fs::write(&path, bytes)
                    .map_err(|err| format!("could not update {}: {err}", path.display()))?;
            }
        }
        fs::write(&marker, RUNTIME_VERSION)
            .map_err(|err| format!("could not write {}: {err}", marker.display()))?;
    }

    let note = root.join("PAYLOADS.txt");
    let refresh_note = match fs::read_to_string(&note) {
        Ok(existing) => !existing.contains("pldmgr.elf"),
        Err(_) => true,
    };
    if refresh_note {
        fs::write(&note, PAYLOAD_NOTE)
            .map_err(|err| format!("could not write {}: {err}", note.display()))?;
    }

    Ok(())
}

/// Serve a runtime file when present, otherwise the embedded project copy.
pub fn read_asset(root: &Path, rel: &str) -> Option<Vec<u8>> {
    let rel = sanitize_rel(rel)?;

    // The bundled PEM contains a private key. Keep it in the runtime project
    // folder for reference, but never expose it over the LAN HTTP server.
    if rel.eq_ignore_ascii_case("localhost.pem") {
        return None;
    }

    let path = root.join(&rel);
    if path.is_file() {
        if let Ok(bytes) = fs::read(&path) {
            return Some(bytes);
        }
    }

    embedded(&rel).map(|bytes| bytes.to_vec())
}

/// Normalize a URL path into a safe relative project path.
pub fn sanitize_rel(rel: &str) -> Option<String> {
    let rel = rel.trim().trim_start_matches('/');
    if rel.is_empty() || rel.contains('\\') || rel.contains('\0') {
        return None;
    }

    let mut parts = Vec::new();
    for component in Path::new(rel).components() {
        match component {
            Component::Normal(part) => {
                let part = part.to_str()?;
                if part.is_empty() || part == "." || part == ".." {
                    return None;
                }
                parts.push(part);
            }
            _ => return None,
        }
    }

    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn embedded(rel: &str) -> Option<&'static [u8]> {
    EMBEDDED
        .iter()
        .find(|(name, _)| *name == rel)
        .map(|(_, bytes)| *bytes)
}

pub fn content_type(rel: &str) -> &'static str {
    if rel.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if rel.ends_with(".js") {
        "application/javascript; charset=utf-8"
    } else if rel.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if rel.ends_with(".pem") {
        "application/x-pem-file"
    } else if rel.ends_with(".py") {
        "text/x-python; charset=utf-8"
    } else if rel.ends_with(".md") {
        "text/markdown; charset=utf-8"
    } else if rel.ends_with(".txt") || rel.ends_with(".prettierrc") || rel.ends_with(".gitignore") {
        "text/plain; charset=utf-8"
    } else if rel.ends_with(".bin") || rel.ends_with(".elf") {
        "application/octet-stream"
    } else {
        "application/octet-stream"
    }
}

pub fn status(root: &Path) -> WobkotStatus {
    let kexp = root.join("src/ps5/kexp.bin").is_file();
    let pldmgr = root.join("src/ps5/pldmgr.elf").is_file();
    let elfldr = root.join("src/ps5/elfldr.elf").is_file();
    let payload = root.join("src/ps4/payload.bin").is_file();
    let ps5_ready = kexp && elfldr;

    WobkotStatus {
        root: root.display().to_string(),
        url: "/wobkot/",
        ps5: Ps5Payloads {
            kexp,
            pldmgr,
            elfldr,
            ready: ps5_ready,
            complete: ps5_ready && pldmgr,
        },
        ps4: Ps4Payloads {
            payload,
            ready: payload,
        },
        ready: ps5_ready || payload,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_traversal() {
        assert!(sanitize_rel("../secret").is_none());
        assert!(sanitize_rel("src/../../secret").is_none());
        assert!(sanitize_rel("src\\..\\secret").is_none());
        assert_eq!(sanitize_rel("/etc/passwd").as_deref(), Some("etc/passwd"));
        assert_eq!(sanitize_rel("src/main.js").as_deref(), Some("src/main.js"));
        assert_eq!(sanitize_rel("/index.html").as_deref(), Some("index.html"));
    }

    #[test]
    fn embedded_assets_exist() {
        assert!(embedded("src/main.js").is_some());
        assert!(embedded("src/ps5/impl.js").is_some());
        assert!(embedded("missing.js").is_none());
    }

    #[test]
    fn updates_the_seeded_ps5_script_once() {
        let root = std::env::temp_dir().join(format!("wobkot-runtime-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src/ps5")).unwrap();
        fs::write(
            root.join("src/ps5/impl.js"),
            "async function post_jailbreak() {}\n",
        )
        .unwrap();

        ensure_runtime(&root).unwrap();
        let updated = fs::read_to_string(root.join("src/ps5/impl.js")).unwrap();
        assert!(updated.contains("request_pldmgr_launch"));

        // Later custom edits are preserved because the marker is present.
        fs::write(root.join("src/ps5/impl.js"), "custom edit\n").unwrap();
        ensure_runtime(&root).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("src/ps5/impl.js")).unwrap(),
            "custom edit\n"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
