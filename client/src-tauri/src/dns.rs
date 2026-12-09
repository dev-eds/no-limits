use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::config::DnsConfig;
use crate::domains;
use crate::net;

const MAX_LOG: usize = 250;
const QUERY_TIMEOUT_FLOOR_MS: u64 = 800;

#[derive(Debug, Clone, Serialize)]
pub struct DnsLogEntry {
    pub at: u64,
    pub domain: String,
    pub qtype: String,
    pub action: String,
    pub rule: Option<String>,
    pub answer: Option<String>,
    pub client: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsStatus {
    pub running: bool,
    pub port: u16,
    pub bind: String,
    pub target: String,
    pub ttl: u32,
    pub queries: u64,
    pub tcp: bool,
    pub since: Option<u64>,
    pub error: Option<String>,
    pub note: Option<String>,
}

impl Default for DnsStatus {
    fn default() -> Self {
        Self {
            running: false,
            port: 0,
            bind: String::new(),
            target: String::new(),
            ttl: 60,
            queries: 0,
            tcp: false,
            since: None,
            error: None,
            note: None,
        }
    }
}

struct DnsRuntime {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    /// Sockets handed back by the workers when they stop, so the resolver can
    /// be restarted on the same ports (including ports obtained from the
    /// privileged helper).
    udp_return: Arc<Mutex<Vec<UdpSocket>>>,
    tcp_return: Arc<Mutex<Vec<TcpListener>>>,
}

struct ControllerState {
    runtime: Option<DnsRuntime>,
    status: DnsStatus,
    log: Arc<Mutex<VecDeque<DnsLogEntry>>>,
    queries: Arc<AtomicU64>,
    retained_udp: Vec<UdpSocket>,
    retained_tcp: Vec<TcpListener>,
}

pub struct DnsController {
    state: Mutex<ControllerState>,
}

impl Default for DnsController {
    fn default() -> Self {
        Self::new()
    }
}

impl DnsController {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(ControllerState {
                runtime: None,
                status: DnsStatus::default(),
                log: Arc::new(Mutex::new(VecDeque::new())),
                queries: Arc::new(AtomicU64::new(0)),
                retained_udp: Vec::new(),
                retained_tcp: Vec::new(),
            }),
        }
    }

    pub fn status(&self) -> DnsStatus {
        let mut status = self
            .state
            .lock()
            .map(|guard| guard.status.clone())
            .unwrap_or_default();
        status.queries = self
            .state
            .lock()
            .map(|guard| guard.queries.load(Ordering::Relaxed))
            .unwrap_or(0);
        status
    }

    pub fn log(&self) -> Vec<DnsLogEntry> {
        self.state
            .lock()
            .ok()
            .and_then(|guard| guard.log.lock().ok().map(|log| log.iter().cloned().collect()))
            .unwrap_or_default()
    }

    pub fn clear_log(&self) {
        if let Ok(guard) = self.state.lock() {
            if let Ok(mut log) = guard.log.lock() {
                log.clear();
            }
        }
    }

    /// Start the UDP + TCP resolver. Returns the resulting status even when a
    /// fallback port had to be used.
    pub fn start(&self, cfg: &DnsConfig) -> Result<DnsStatus, String> {
        let mut guard = self.state.lock().map_err(|_| "DNS state poisoned".to_string())?;

        if guard.runtime.is_some() {
            return Ok(guard.status.clone());
        }

        // Reuse the sockets kept from the previous session so a stop/start
        // cycle (the DNS toggle) keeps port 53, including when the port was
        // obtained from the privileged helper.
        if !guard.retained_udp.is_empty() {
            let udp = std::mem::take(&mut guard.retained_udp);
            let tcp = std::mem::take(&mut guard.retained_tcp);
            let port = udp
                .first()
                .and_then(|socket| socket.local_addr().ok())
                .map(|addr| addr.port())
                .unwrap_or(cfg.port);
            return begin(&mut guard, cfg, udp, tcp, port);
        }
        guard.retained_tcp.clear();

        let requested_bind = cfg.bind.clone();
        let bind_ips = net::listen_ips(&requested_bind);
        let target = net::resolve_target(&cfg.target);
        let wildcard = bind_ips.len() == 1 && bind_ips[0].is_unspecified();

        let mut notes: Vec<String> = Vec::new();
        let mut candidates: Vec<u16> = vec![cfg.port];
        if cfg.port == 53 {
            candidates.push(5353);
        }
        candidates.push(0);

        let mut udp_sockets: Vec<UdpSocket> = Vec::new();
        let mut chosen_ips: Vec<Ipv4Addr> = Vec::new();
        let mut actual_port = cfg.port;
        let mut last_err = String::new();

        'ports: for port in candidates {
            // A wildcard request is tried first, then loopback + LAN. Windows
            // ICS/SharedAccess often owns 0.0.0.0:53, but specific addresses
            // can still bind, which keeps both local and LAN clients working.
            let attempts: Vec<Vec<Ipv4Addr>> = if wildcard {
                vec![vec![Ipv4Addr::UNSPECIFIED], net::listen_ips("auto")]
            } else {
                vec![bind_ips.clone()]
            };

            for (attempt_index, attempt) in attempts.into_iter().enumerate() {
                let attempted_wildcard = attempt.len() == 1 && attempt[0].is_unspecified();
                let mut sockets = Vec::new();
                let mut errors = Vec::new();

                for ip in &attempt {
                    match UdpSocket::bind(SocketAddr::from((*ip, port))) {
                        Ok(socket) => sockets.push(socket),
                        Err(err) => {
                            last_err = err.to_string();
                            errors.push(format!("{ip}:{port} ({err})"));
                        }
                    }
                }

                if sockets.is_empty() {
                    continue;
                }

                actual_port = sockets[0]
                    .local_addr()
                    .map(|addr| addr.port())
                    .unwrap_or(port);
                udp_sockets = sockets;
                chosen_ips = attempt;

                if attempt_index > 0 && !attempted_wildcard {
                    notes.push(format!(
                        "could not bind 0.0.0.0:{} ({}); listening on {} instead",
                        port,
                        errors.first().cloned().unwrap_or_else(|| last_err.clone()),
                        format_ips(&chosen_ips, port)
                    ));
                } else if !errors.is_empty() {
                    notes.push(format!(
                        "some DNS listeners failed: {}",
                        errors.join("; ")
                    ));
                }

                break 'ports;
            }
        }

        if udp_sockets.is_empty() {
            let status = DnsStatus {
                running: false,
                port: cfg.port,
                bind: bind_ips
                    .iter()
                    .map(|ip| ip.to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                target: target.to_string(),
                ttl: cfg.ttl,
                queries: guard.queries.load(Ordering::Relaxed),
                tcp: false,
                since: None,
                error: Some(format!("could not bind UDP {}: {}", cfg.port, last_err)),
                note: None,
            };
            guard.status = status;
            return Err(last_err);
        }

        if actual_port != cfg.port {
            notes.push(format!(
                "DNS port {} was unavailable ({}); using port {} instead",
                cfg.port, last_err, actual_port
            ));
        }

        let mut tcp_listeners = Vec::new();
        for ip in &chosen_ips {
            match TcpListener::bind(SocketAddr::from((*ip, actual_port))) {
                Ok(listener) => {
                    let _ = listener.set_nonblocking(true);
                    tcp_listeners.push(listener);
                }
                Err(err) => {
                    eprintln!("[hub] DNS TCP listener {ip}:{actual_port} unavailable: {err}");
                }
            }
        }

        for socket in &udp_sockets {
            let _ = socket.set_read_timeout(Some(Duration::from_millis(400)));
        }

        let (runtime, status) = launch(
            cfg,
            target,
            actual_port,
            &chosen_ips,
            udp_sockets,
            tcp_listeners,
            notes,
            Arc::clone(&guard.log),
            Arc::clone(&guard.queries),
        );
        if let Some(runtime) = runtime {
            guard.runtime = Some(runtime);
        }
        guard.status = status.clone();
        if status.running {
            Ok(status)
        } else {
            Err(status
                .error
                .clone()
                .unwrap_or_else(|| "DNS resolver failed to start".to_string()))
        }
    }

    /// Start the resolver on sockets handed over by the privileged helper.
    /// The app owns the descriptors, so peer addresses are preserved.
    pub fn start_with_sockets(
        &self,
        cfg: &DnsConfig,
        udp_sockets: Vec<UdpSocket>,
        tcp_listeners: Vec<TcpListener>,
        actual_port: u16,
    ) -> Result<DnsStatus, String> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "DNS state poisoned".to_string())?;
        if guard.runtime.is_some() {
            return Ok(guard.status.clone());
        }

        begin(&mut guard, cfg, udp_sockets, tcp_listeners, actual_port)
    }

    pub fn stop(&self) -> DnsStatus {
        let mut guard = match self.state.lock() {
            Ok(guard) => guard,
            Err(_) => return DnsStatus::default(),
        };

        if let Some(runtime) = guard.runtime.take() {
            runtime.stop.store(true, Ordering::SeqCst);
            for handle in runtime.threads {
                let _ = handle.join();
            }
            if let Ok(mut sockets) = runtime.udp_return.lock() {
                guard.retained_udp = std::mem::take(&mut *sockets);
            }
            if let Ok(mut listeners) = runtime.tcp_return.lock() {
                guard.retained_tcp = std::mem::take(&mut *listeners);
            }
        }

        guard.status.running = false;
        guard.status.port = 0;
        guard.status.tcp = false;
        guard.status.since = None;
        guard.status.error = None;
        guard.status.queries = guard.queries.load(Ordering::Relaxed);
        guard.status.clone()
    }
}

/// Start the workers on the supplied sockets and store the runtime.
fn begin(
    guard: &mut ControllerState,
    cfg: &DnsConfig,
    udp_sockets: Vec<UdpSocket>,
    tcp_listeners: Vec<TcpListener>,
    actual_port: u16,
) -> Result<DnsStatus, String> {
    let target = net::resolve_target(&cfg.target);
    let mut chosen_ips = Vec::new();
    for socket in &udp_sockets {
        if let Ok(addr) = socket.local_addr() {
            if let IpAddr::V4(ip) = addr.ip() {
                if !chosen_ips.contains(&ip) {
                    chosen_ips.push(ip);
                }
            }
        }
    }
    if chosen_ips.is_empty() {
        chosen_ips.push(Ipv4Addr::UNSPECIFIED);
    }

    let (runtime, status) = launch(
        cfg,
        target,
        actual_port,
        &chosen_ips,
        udp_sockets,
        tcp_listeners,
        Vec::new(),
        Arc::clone(&guard.log),
        Arc::clone(&guard.queries),
    );
    if let Some(runtime) = runtime {
        guard.runtime = Some(runtime);
    }
    guard.status = status.clone();
    if status.running {
        Ok(status)
    } else {
        Err(status
            .error
            .clone()
            .unwrap_or_else(|| "DNS resolver failed to start".to_string()))
    }
}

/// Spawn the worker threads on the supplied sockets and build the status.
#[allow(clippy::too_many_arguments)]
fn launch(
    cfg: &DnsConfig,
    target: Ipv4Addr,
    actual_port: u16,
    chosen_ips: &[Ipv4Addr],
    udp_sockets: Vec<UdpSocket>,
    tcp_listeners: Vec<TcpListener>,
    notes: Vec<String>,
    log: Arc<Mutex<VecDeque<DnsLogEntry>>>,
    queries: Arc<AtomicU64>,
) -> (Option<DnsRuntime>, DnsStatus) {
    for socket in &udp_sockets {
        let _ = socket.set_read_timeout(Some(Duration::from_millis(400)));
    }
    for listener in &tcp_listeners {
        let _ = listener.set_nonblocking(true);
    }

    let stop = Arc::new(AtomicBool::new(false));
    let ctx = Arc::new(DnsContext {
        target,
        ttl: cfg.ttl.max(1),
        upstreams: cfg.upstreams.clone(),
        timeout_ms: cfg.timeout_ms.max(QUERY_TIMEOUT_FLOOR_MS),
        log,
        queries: Arc::clone(&queries),
    });

    let mut threads = Vec::new();
    let mut tcp = false;
    let udp_return = Arc::new(Mutex::new(Vec::new()));
    let tcp_return = Arc::new(Mutex::new(Vec::new()));

    for socket in udp_sockets {
        let stop = Arc::clone(&stop);
        let ctx = Arc::clone(&ctx);
        let returned = Arc::clone(&udp_return);
        match thread::Builder::new()
            .name("hub-dns-udp".to_string())
            .spawn(move || udp_loop(socket, ctx, stop, returned))
        {
            Ok(handle) => threads.push(handle),
            Err(err) => {
                eprintln!("[hub] could not start DNS UDP worker: {err}");
            }
        }
    }

    for listener in tcp_listeners {
        let stop = Arc::clone(&stop);
        let ctx = Arc::clone(&ctx);
        let returned = Arc::clone(&tcp_return);
        match thread::Builder::new()
            .name("hub-dns-tcp".to_string())
            .spawn(move || tcp_loop(listener, ctx, stop, returned))
        {
            Ok(handle) => {
                threads.push(handle);
                tcp = true;
            }
            Err(err) => {
                eprintln!("[hub] could not start DNS TCP worker: {err}");
            }
        }
    }

    let running = !threads.is_empty();
    let status = DnsStatus {
        running,
        port: if running { actual_port } else { cfg.port },
        bind: chosen_ips
            .iter()
            .map(|ip| ip.to_string())
            .collect::<Vec<_>>()
            .join(", "),
        target: target.to_string(),
        ttl: cfg.ttl,
        queries: queries.load(Ordering::Relaxed),
        tcp,
        since: running.then(now_ms),
        error: if running {
            None
        } else {
            Some("could not start any DNS worker thread".to_string())
        },
        note: if !running || notes.is_empty() {
            None
        } else {
            Some(notes.join(" · "))
        },
    };

    if running {
        (
            Some(DnsRuntime {
                stop,
                threads,
                udp_return,
                tcp_return,
            }),
            status,
        )
    } else {
        (None, status)
    }
}

struct DnsContext {
    target: Ipv4Addr,
    ttl: u32,
    upstreams: Vec<String>,
    timeout_ms: u64,
    log: Arc<Mutex<VecDeque<DnsLogEntry>>>,
    queries: Arc<AtomicU64>,
}

fn udp_loop(
    socket: UdpSocket,
    ctx: Arc<DnsContext>,
    stop: Arc<AtomicBool>,
    returned: Arc<Mutex<Vec<UdpSocket>>>,
) {
    let mut buf = [0u8; 4096];

    while !stop.load(Ordering::Relaxed) {
        match socket.recv_from(&mut buf) {
            Ok((len, client)) => {
                if let Some(response) = handle_query(&buf[..len], &ctx, client) {
                    let _ = socket.send_to(&response, client);
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
    }

    // Keep the socket for a later restart (for example the DNS toggle).
    if let Ok(mut sockets) = returned.lock() {
        sockets.push(socket);
    }
}

fn tcp_loop(
    listener: TcpListener,
    ctx: Arc<DnsContext>,
    stop: Arc<AtomicBool>,
    returned: Arc<Mutex<Vec<TcpListener>>>,
) {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, client)) => {
                let ctx = Arc::clone(&ctx);
                let _ = thread::Builder::new()
                    .name("hub-dns-tcp-conn".to_string())
                    .spawn(move || handle_tcp_client(stream, ctx, client));
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(150));
            }
            Err(_) => break,
        }
    }

    if let Ok(mut listeners) = returned.lock() {
        listeners.push(listener);
    }
}

fn handle_tcp_client(mut stream: TcpStream, ctx: Arc<DnsContext>, client: SocketAddr) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(4000)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(4000)));

    let mut len_buf = [0u8; 2];
    if stream.read_exact(&mut len_buf).is_err() {
        return;
    }

    let len = u16::from_be_bytes(len_buf) as usize;
    if len == 0 || len > 4096 {
        return;
    }

    let mut packet = vec![0u8; len];
    if stream.read_exact(&mut packet).is_err() {
        return;
    }

    if let Some(response) = handle_query(&packet, &ctx, client) {
        if response.len() <= u16::MAX as usize {
            let _ = stream.write_all(&(response.len() as u16).to_be_bytes());
            let _ = stream.write_all(&response);
        }
    }
}

#[derive(Debug)]
struct Question {
    qname: String,
    qtype: u16,
    qclass: u16,
    end: usize,
}

fn handle_query(packet: &[u8], ctx: &DnsContext, client: SocketAddr) -> Option<Vec<u8>> {
    let question = parse_question(packet)?;
    ctx.queries.fetch_add(1, Ordering::Relaxed);

    let domain = question.qname.clone();
    let client_text = client.to_string();

    // qclass 1 = IN. Anything else is forwarded without local rules.
    if question.qclass == 1 {
        if let Some(exception) = domains::matching_exception(&domain) {
            if let Some(response) = forward(packet, &ctx) {
                push_log(
                    &ctx.log,
                    DnsLogEntry {
                        at: now_ms(),
                        domain,
                        qtype: qtype_name(question.qtype),
                        action: "exception".to_string(),
                        rule: Some(exception.to_string()),
                        answer: Some("upstream".to_string()),
                        client: client_text,
                    },
                );
                return Some(response);
            }

            push_log(
                &ctx.log,
                DnsLogEntry {
                    at: now_ms(),
                    domain: domain.clone(),
                    qtype: qtype_name(question.qtype),
                    action: "servfail".to_string(),
                    rule: Some(exception.to_string()),
                    answer: None,
                    client: client_text,
                },
            );
            return Some(build_response(packet, &question, 0, 2, None, ctx.ttl));
        }

        if let Some(rule) = domains::matching_rule(&domain) {
            // Mirror nanoDNS: A/ANY get the redirect address, every other
            // record type gets NOERROR/NODATA so clients fall back to IPv4.
            if question.qtype == 1 || question.qtype == 255 {
                let response = build_response(
                    packet,
                    &question,
                    1,
                    0,
                    Some(ctx.target),
                    ctx.ttl,
                );
                push_log(
                    &ctx.log,
                    DnsLogEntry {
                        at: now_ms(),
                        domain,
                        qtype: qtype_name(question.qtype),
                        action: "redirect".to_string(),
                        rule: Some(rule.to_string()),
                        answer: Some(ctx.target.to_string()),
                        client: client_text,
                    },
                );
                return Some(response);
            }

            push_log(
                &ctx.log,
                DnsLogEntry {
                    at: now_ms(),
                    domain,
                    qtype: qtype_name(question.qtype),
                    action: "nodata".to_string(),
                    rule: Some(rule.to_string()),
                    answer: None,
                    client: client_text,
                },
            );
            return Some(build_response(packet, &question, 0, 0, None, ctx.ttl));
        }
    }

    if let Some(response) = forward(packet, &ctx) {
        push_log(
            &ctx.log,
            DnsLogEntry {
                at: now_ms(),
                domain,
                qtype: qtype_name(question.qtype),
                action: "forward".to_string(),
                rule: None,
                answer: Some("upstream".to_string()),
                client: client_text,
            },
        );
        return Some(response);
    }

    push_log(
        &ctx.log,
        DnsLogEntry {
            at: now_ms(),
            domain,
            qtype: qtype_name(question.qtype),
            action: "servfail".to_string(),
            rule: None,
            answer: None,
            client: client_text,
        },
    );
    Some(build_response(packet, &question, 0, 2, None, ctx.ttl))
}

fn parse_question(packet: &[u8]) -> Option<Question> {
    if packet.len() < 12 {
        return None;
    }
    let qdcount = read_u16(packet, 4)?;
    if qdcount != 1 {
        return None;
    }

    let (qname, mut offset) = read_name(packet, 12)?;
    if offset + 4 > packet.len() {
        return None;
    }
    let qtype = read_u16(packet, offset)?;
    let qclass = read_u16(packet, offset + 2)?;
    offset += 4;

    Some(Question {
        qname: domains::normalize_domain(&qname),
        qtype,
        qclass,
        end: offset,
    })
}

fn read_name(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut offset = start;
    let mut end = start;
    let mut jumped = false;
    let mut jumps = 0usize;

    loop {
        if offset >= packet.len() {
            return None;
        }
        let len = packet[offset];

        if len & 0xc0 == 0xc0 {
            if offset + 1 >= packet.len() {
                return None;
            }
            let ptr = (((len & 0x3f) as usize) << 8) | packet[offset + 1] as usize;
            if !jumped {
                end = offset + 2;
            }
            offset = ptr;
            jumped = true;
            jumps += 1;
            if jumps > 16 {
                return None;
            }
            continue;
        }

        if len & 0xc0 != 0 {
            return None;
        }

        offset += 1;
        if len == 0 {
            if !jumped {
                end = offset;
            }
            break;
        }

        let length = len as usize;
        if offset + length > packet.len() {
            return None;
        }
        let label = String::from_utf8_lossy(&packet[offset..offset + length]).into_owned();
        labels.push(label);
        offset += length;

        if labels.iter().map(|l| l.len() + 1).sum::<usize>() > 254 {
            return None;
        }
    }

    Some((labels.join("."), end))
}

fn build_response(
    request: &[u8],
    question: &Question,
    ancount: u16,
    rcode: u8,
    target: Option<Ipv4Addr>,
    ttl: u32,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(question.end + 16);
    out.extend_from_slice(&request[..question.end]);

    // QR | preserve opcode | preserve RD | RA | rcode
    let request_high = *request.get(2).unwrap_or(&0) as u16;
    let flags = 0x8000 | (request_high & 0x78) << 8 | (request_high & 0x01) << 8 | 0x0080 | (rcode as u16 & 0x0f);
    out[2..4].copy_from_slice(&flags.to_be_bytes());
    out[4..6].copy_from_slice(&1u16.to_be_bytes());
    out[6..8].copy_from_slice(&ancount.to_be_bytes());
    out[8..10].copy_from_slice(&0u16.to_be_bytes());
    out[10..12].copy_from_slice(&0u16.to_be_bytes());

    if ancount == 1 {
        if let Some(ip) = target {
            out.extend_from_slice(&[0xc0, 0x0c]); // pointer to the question name
            out.extend_from_slice(&1u16.to_be_bytes()); // TYPE A
            out.extend_from_slice(&1u16.to_be_bytes()); // CLASS IN
            out.extend_from_slice(&ttl.to_be_bytes());
            out.extend_from_slice(&4u16.to_be_bytes());
            out.extend_from_slice(&ip.octets());
        }
    }

    out
}

fn forward(packet: &[u8], ctx: &DnsContext) -> Option<Vec<u8>> {
    if ctx.upstreams.is_empty() {
        return None;
    }

    let id = read_u16(packet, 0)?;
    let deadline = Instant::now() + Duration::from_millis(ctx.timeout_ms);

    for upstream in &ctx.upstreams {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }

        let addr: SocketAddr = match format!("{}:53", upstream.trim()).parse() {
            Ok(addr) => addr,
            Err(_) => continue,
        };

        let socket = match UdpSocket::bind(("0.0.0.0", 0)) {
            Ok(socket) => socket,
            Err(_) => continue,
        };

        if socket.send_to(packet, addr).is_err() {
            continue;
        }

        let mut buf = [0u8; 4096];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            if socket
                .set_read_timeout(Some(remaining.min(Duration::from_millis(1500))))
                .is_err()
            {
                break;
            }
            match socket.recv_from(&mut buf) {
                Ok((len, _)) if len >= 12 => {
                    if read_u16(&buf[..len], 0) == Some(id) {
                        return Some(buf[..len].to_vec());
                    }
                }
                Ok(_) => continue,
                Err(_) => break,
            }
        }
    }

    None
}

fn push_log(log: &Arc<Mutex<VecDeque<DnsLogEntry>>>, entry: DnsLogEntry) {
    if let Ok(mut log) = log.lock() {
        log.push_front(entry);
        log.truncate(MAX_LOG);
    }
}

fn read_u16(packet: &[u8], offset: usize) -> Option<u16> {
    let bytes = packet.get(offset..offset + 2)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn qtype_name(qtype: u16) -> String {
    match qtype {
        1 => "A",
        2 => "NS",
        5 => "CNAME",
        6 => "SOA",
        12 => "PTR",
        15 => "MX",
        16 => "TXT",
        28 => "AAAA",
        33 => "SRV",
        41 => "OPT",
        255 => "ANY",
        other => return format!("TYPE{other}"),
    }
    .to_string()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn format_ips(ips: &[Ipv4Addr], port: u16) -> String {
    ips.iter()
        .map(|ip| format!("{ip}:{port}"))
        .collect::<Vec<_>>()
        .join(", ")
}
