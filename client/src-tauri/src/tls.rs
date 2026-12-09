use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;

/// Generate (or reuse) a self-signed certificate for the local HTTPS listener.
///
/// Browsers still show the usual self-signed warning, but the certificate is
/// valid for localhost, the detected LAN address, and the redirected PSN
/// domains. Any change to the SAN list (for example a new DHCP address)
/// regenerates the pair.
pub fn ensure_certificate(
    dir: &Path,
    lan_ip: Option<Ipv4Addr>,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let sans = sans_for(lan_ip);
    let marker = sans.join("\n");
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    let marker_path = dir.join("sans.txt");

    if cert_path.is_file() && key_path.is_file() {
        let same_sans = fs::read_to_string(&marker_path)
            .map(|value| value == marker)
            .unwrap_or(false);

        if same_sans {
            if let (Ok(cert), Ok(key)) = (fs::read(&cert_path), fs::read(&key_path)) {
                return Ok((cert, key));
            }
        }
    }

    fs::create_dir_all(dir).map_err(|err| format!("could not create {}: {err}", dir.display()))?;

    let certified = rcgen::generate_simple_self_signed(sans.clone())
        .map_err(|err| format!("could not generate TLS certificate: {err}"))?;

    let cert_pem = certified.cert.pem();
    let key_pem = certified.signing_key.serialize_pem();

    fs::write(&cert_path, &cert_pem)
        .map_err(|err| format!("could not write {}: {err}", cert_path.display()))?;
    fs::write(&key_path, &key_pem)
        .map_err(|err| format!("could not write {}: {err}", key_path.display()))?;
    fs::write(&marker_path, marker)
        .map_err(|err| format!("could not write {}: {err}", marker_path.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));
    }

    Ok((cert_pem.into_bytes(), key_pem.into_bytes()))
}

fn sans_for(lan_ip: Option<Ipv4Addr>) -> Vec<String> {
    let mut sans = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "::1".to_string(),
        "playstation.com".to_string(),
        "*.playstation.com".to_string(),
        "playstation.net".to_string(),
        "*.playstation.net".to_string(),
        "psndl.net".to_string(),
        "*.psndl.net".to_string(),
    ];

    if let Some(ip) = lan_ip {
        let ip = ip.to_string();
        if !sans.contains(&ip) {
            sans.push(ip);
        }
    }

    sans
}
