mod broker;
mod config;
mod dns;
mod domains;
mod firewall;
mod http;
mod net;
mod payloads;
mod tls;
mod wobkot;

use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

use dns::DnsController;
use http::AppState;

/// Runs the short-lived privileged port helper when the process was started
/// with `--bind-privileged-ports`. Returns true when this process was the
/// helper, so `main` must not start the app.
pub fn run_privileged_helper_from_args() -> bool {
    broker::run_helper_from_args()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            std::fs::create_dir_all(&config_dir)?;
            let config_path = config::default_path(&config_dir);
            let (mut cfg, config_warning) = config::load_or_create(&config_path);

            let mut warnings = Vec::new();
            if let Some(warning) = config_warning {
                warnings.push(warning);
            }

            let wobkot_dir = config_dir.join("wobkot");
            if let Err(err) = wobkot::ensure_runtime(&wobkot_dir) {
                warnings.push(format!("wobkot folder could not be prepared: {err}"));
            }
            let payloads = Arc::new(payloads::Payloads::new(wobkot_dir.join("src").join("ps5")));

            // HTTPS on 443: generate a self-signed certificate with SANs for
            // localhost, the LAN address and the redirected PSN domains.
            let lan_ip = net::detect_lan_ipv4();
            let tls_dir = config_dir.join("tls");
            let tls_material = match tls::ensure_certificate(&tls_dir, lan_ip) {
                Ok(material) => Some(material),
                Err(err) => {
                    warnings.push(format!("HTTPS certificate unavailable: {err}"));
                    None
                }
            };

            let bind_host = cfg.http.bind.clone();
            let http_host = match bind_host.trim() {
                "" => "127.0.0.1".to_string(),
                "auto" => "0.0.0.0".to_string(),
                other => other.to_string(),
            };
            // Console redirects need DNS on 53 and the hub on 80/443. Windows
            // allows those ports for a normal user; Linux and macOS need
            // privilege, so ask for it once and receive the sockets back.
            let dns_host = {
                let value = cfg.dns.bind.trim();
                if value.is_empty() || value.eq_ignore_ascii_case("auto") {
                    "0.0.0.0".to_string()
                } else if value.parse::<std::net::Ipv4Addr>().is_ok() {
                    value.to_string()
                } else {
                    "0.0.0.0".to_string()
                }
            };
            let mut privileged = broker::Privileged::default();
            let mut privileged_ports: Vec<u16> = Vec::new();
            if cfg.dns.enabled && cfg.dns.port == 53 && broker::needs_privilege(&dns_host, 53, true)
            {
                privileged_ports.push(53);
            }
            if cfg.http.port == 80 && broker::needs_privilege(&http_host, 80, false) {
                privileged_ports.push(80);
            }
            if tls_material.is_some() && broker::needs_privilege(&http_host, 443, false) {
                privileged_ports.push(443);
            }
            if !privileged_ports.is_empty() {
                let ports = privileged_ports
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                println!("[hub] asking the system for administrator rights to open ports {ports}");
                match broker::request(&http_host, &dns_host, &privileged_ports) {
                    Ok(sockets) => {
                        for failure in &sockets.failures {
                            warnings.push(failure.clone());
                        }
                        let opened = [
                            (sockets.dns_udp.is_some(), "53"),
                            (sockets.http.is_some(), "80"),
                            (sockets.https.is_some(), "443"),
                        ]
                        .iter()
                        .filter(|(opened, _)| *opened)
                        .map(|(_, port)| *port)
                        .collect::<Vec<_>>()
                        .join(", ");
                        if !opened.is_empty() {
                            println!(
                                "[hub] ports {opened} are served through the privileged helper"
                            );
                        }
                        privileged = sockets;
                    }
                    Err(err) => warnings.push(format!(
                        "ports {ports} need administrator rights and could not be opened: {err}"
                    )),
                }
            }

            // DNS next: it is cheap to bind and independent of the web server.
            let dns = Arc::new(DnsController::new());
            if cfg.dns.enabled {
                let started = match (privileged.dns_udp.take(), privileged.dns_tcp.take()) {
                    (Some(udp), Some(tcp)) => {
                        dns.start_with_sockets(&cfg.dns, vec![udp], vec![tcp], cfg.dns.port)
                    }
                    _ => dns.start(&cfg.dns),
                };
                if let Err(err) = started {
                    warnings.push(format!("DNS resolver could not start: {err}"));
                    cfg.dns.enabled = false;
                    let _ = config::save(&config_path, &cfg);
                } else if let Some(note) = dns.status().note {
                    warnings.push(note);
                }
            }
            let dns_active = dns.status().running;

            // Bind a std listener synchronously so the port is known before the
            // window is created. The socket already accepts connections while
            // axum's async serve loop starts.
            let (std_listener, actual_http_port, http_note) = match privileged.http.take() {
                Some(listener) => (listener, cfg.http.port, None),
                None => bind_http(&bind_host, cfg.http.port),
            };
            if let Some(note) = http_note {
                warnings.push(note);
            }

            let (std_https_listener, actual_https_port, https_note) = if tls_material.is_some() {
                match privileged.https.take() {
                    Some(listener) => (Some(listener), 443, None),
                    None => bind_https(&bind_host, 443),
                }
            } else {
                (None, 0, None)
            };
            if let Some(note) = &https_note {
                warnings.push(note.clone());
            }
            let https_enabled = std_https_listener.is_some();

            let state = Arc::new(AppState {
                config_path: config_path.clone(),
                config: Mutex::new(cfg.clone()),
                dns: Arc::clone(&dns),
                http_port: actual_http_port,
                http_desired_port: cfg.http.port,
                http_bind: bind_host.clone(),
                https_port: actual_https_port,
                https_desired_port: 443,
                https_enabled,
                https_note: https_note.clone(),
                firewall_dns: AtomicBool::new(if dns_active {
                    firewall::dns_rules_present()
                } else {
                    true
                }),
                wobkot_dir: wobkot_dir.clone(),
                payloads: Arc::clone(&payloads),
                started_at: http::now_ms(),
                warnings: Mutex::new(warnings.clone()),
            });

            let router = http::router(Arc::clone(&state));
            let router_https = router.clone();
            tauri::async_runtime::block_on(async move {
                std_listener.set_nonblocking(true)?;
                let listener = tokio::net::TcpListener::from_std(std_listener)?;
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = axum::serve(
                        listener,
                        router.into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .await
                    {
                        eprintln!("[hub] HTTP server stopped: {err}");
                    }
                });

                if let (Some(std_https), Some((cert, key))) =
                    (std_https_listener, tls_material)
                {
                    match axum_server::tls_rustls::RustlsConfig::from_pem(cert, key).await {
                        Ok(tls_config) => match axum_server::from_tcp_rustls(
                            std_https,
                            tls_config,
                        ) {
                            Ok(server) => {
                                tauri::async_runtime::spawn(async move {
                                    if let Err(err) = server
                                        .serve(
                                            router_https
                                                .into_make_service_with_connect_info::<SocketAddr>(
                                                ),
                                        )
                                        .await
                                    {
                                        eprintln!("[hub] HTTPS server stopped: {err}");
                                    }
                                });
                            }
                            Err(err) => {
                                eprintln!("[hub] HTTPS listener could not start: {err}");
                            }
                        },
                        Err(err) => {
                            eprintln!("[hub] HTTPS certificate could not be loaded: {err}");
                        }
                    }
                }

                Ok::<(), std::io::Error>(())
            })?;

            app.manage(Arc::clone(&state));

            // Payloads are downloaded in the background so the window opens
            // immediately. Existing files are never replaced unless the saved
            // selection follows `latest` and a newer release exists.
            let startup_payloads = Arc::clone(&payloads);
            let startup_payload_config = cfg.payloads.clone();
            std::thread::spawn(move || {
                if let Err(err) = startup_payloads.ensure_kexp(&startup_payload_config) {
                    eprintln!("[hub] kexp could not be prepared: {err}");
                }
                if let Err(err) = startup_payloads.ensure_shortcut() {
                    eprintln!("[hub] bundled shortcut could not be prepared: {err}");
                }
                if let Err(err) = startup_payloads.ensure_app_sources() {
                    eprintln!("[hub] app install sources could not be prepared: {err}");
                }
                if !startup_payload_config.auto_download {
                    return;
                }
                match startup_payloads.ensure(&startup_payload_config) {
                    Ok(()) => eprintln!(
                        "[hub] payloads ready in {}",
                        startup_payloads.dir().display()
                    ),
                    Err(err) => eprintln!("[hub] payload download failed: {err}"),
                }
            });

            for warning in &warnings {
                eprintln!("[hub] {warning}");
            }
            let local_host = match bind_host.as_str() {
                "0.0.0.0" | "::" | "" | "auto" => "127.0.0.1",
                other => other,
            };
            let local_suffix = if actual_http_port == 80 {
                String::new()
            } else {
                format!(":{}", actual_http_port)
            };
            println!("[hub] serving the hub on http://{local_host}{local_suffix}/");
            if bind_host == "0.0.0.0" || bind_host == "auto" {
                if let Some(lan) = lan_ip {
                    println!("[hub] LAN hub URL http://{lan}{local_suffix}/");
                }
            }
            if https_enabled {
                let https_suffix = if actual_https_port == 443 {
                    String::new()
                } else {
                    format!(":{}", actual_https_port)
                };
                println!("[hub] HTTPS hub on https://{local_host}{https_suffix}/");
                if let Some(lan) = lan_ip {
                    println!("[hub] LAN HTTPS URL https://{lan}{https_suffix}/");
                }
            } else if let Some(note) = &https_note {
                println!("[hub] HTTPS disabled: {note}");
            }
            let dns_state = dns.status();
            if dns_state.running {
                let endpoints = dns_state
                    .bind
                    .split(',')
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("{value}:{}", dns_state.port))
                    .collect::<Vec<_>>()
                    .join(", ");
                println!(
                    "[hub] DNS resolver on {} (target {}){}",
                    endpoints,
                    dns_state.target,
                    if dns_state.tcp { ", UDP+TCP" } else { ", UDP" }
                );
            } else {
                println!("[hub] DNS resolver is stopped");
            }

            let wob = wobkot::status(&wobkot_dir);
            println!(
                "[hub] wobkot on /wobkot/ ({}); payload folder {}",
                if wob.ready { "payloads ready" } else { "payloads missing" },
                wob.root
            );

            let url = format!("http://127.0.0.1:{actual_http_port}/?client=tauri");
            #[allow(unused_mut)]
            let mut window = WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::External(tauri::Url::parse(&url)?),
            )
            .title("PS5 Payload Hub");

            #[cfg(desktop)]
            {
                window = window.inner_size(1280.0, 880.0).min_inner_size(900.0, 600.0);
            }

            // The hub probes payload web UIs on arbitrary LAN ports. Keep those
            // calls direct (no proxy) by disabling the webview's same-origin
            // policy. The page is a trusted local asset. WebView2 only: WebKit
            // (macOS/Linux) and Android WebView have no equivalent switch.
            #[cfg(windows)]
            {
                window = window.additional_browser_args(
                    "--disable-web-security --disable-site-isolation-trials \
                     --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
                );
            }

            window.build()?;

            // If the inbound DNS firewall rules are missing, ask Windows for
            // elevation once (UAC is the user confirmation) and add them.
            if dns_active && !state.firewall_dns.load(Ordering::Relaxed) {
                let firewall_state = Arc::clone(&state);
                let firewall_dir = config_dir.clone();
                std::thread::spawn(move || {
                    eprintln!(
                        "[hub] requesting elevation to allow inbound DNS on UDP/TCP 53..."
                    );
                    match firewall::ensure_dns_rules(&firewall_dir) {
                        Ok(()) => {
                            firewall_state.firewall_dns.store(true, Ordering::Relaxed);
                            eprintln!("[hub] inbound DNS firewall rules are present");
                        }
                        Err(err) => {
                            eprintln!("[hub] inbound DNS firewall rules not added: {err}");
                        }
                    }
                });
            }

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build the PS5 Payload Hub client");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<Arc<AppState>>() {
                state.dns.stop();
            }
        }
    });
}

fn bind_http(bind_host: &str, desired_port: u16) -> (TcpListener, u16, Option<String>) {
    let host = match bind_host.trim() {
        "" => "127.0.0.1",
        "auto" => "0.0.0.0",
        other => other,
    };

    let mut candidates = vec![desired_port];
    if desired_port != 8080 {
        candidates.push(8080);
    }
    candidates.push(0);

    let mut last_error = String::new();
    for port in candidates {
        match TcpListener::bind((host, port)) {
            Ok(listener) => {
                let actual = listener
                    .local_addr()
                    .map(|addr| addr.port())
                    .unwrap_or(port);
                let note = if actual != desired_port {
                    Some(format!(
                        "HTTP port {} was unavailable ({}); serving on {} instead{}",
                        desired_port,
                        last_error,
                        actual,
                        if actual != 80 {
                            ". DNS redirects point at port 80, so open the hub URL explicitly"
                        } else {
                            ""
                        }
                    ))
                } else {
                    None
                };
                return (listener, actual, note);
            }
            Err(err) => last_error = err.to_string(),
        }
    }

    // The ephemeral candidate above only fails in extraordinary conditions.
    let listener = TcpListener::bind((host, 0)).expect("could not bind any HTTP port");
    let actual = listener.local_addr().map(|addr| addr.port()).unwrap_or(0);
    (
        listener,
        actual,
        Some(format!("HTTP ports unavailable: {last_error}")),
    )
}

fn bind_https(
    bind_host: &str,
    desired_port: u16,
) -> (Option<TcpListener>, u16, Option<String>) {
    let host = match bind_host.trim() {
        "" => "127.0.0.1",
        "auto" => "0.0.0.0",
        other => other,
    };

    let mut candidates = vec![desired_port];
    if desired_port != 8443 {
        candidates.push(8443);
    }
    candidates.push(0);

    let mut last_error = String::new();
    for port in candidates {
        match TcpListener::bind((host, port)) {
            Ok(listener) => {
                let actual = listener
                    .local_addr()
                    .map(|addr| addr.port())
                    .unwrap_or(port);
                let note = if actual != desired_port {
                    Some(format!(
                        "HTTPS port {} was unavailable ({}); serving HTTPS on {} instead",
                        desired_port, last_error, actual
                    ))
                } else {
                    None
                };
                return (Some(listener), actual, note);
            }
            Err(err) => last_error = err.to_string(),
        }
    }

    (
        None,
        0,
        Some(format!("HTTPS ports unavailable: {last_error}")),
    )
}
