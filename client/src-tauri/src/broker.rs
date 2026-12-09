//! Privileged-port broker for Linux and macOS.
//!
//! A console always queries DNS on port 53 and opens the hub on port 80 (and
//! 443), but Unix does not let an unprivileged process bind ports below 1024.
//! Windows has no such restriction, and Android is handled by the port
//! fallbacks (a non-root app cannot bind them there either).
//!
//! When the app needs a privileged port it starts a copy of itself through the
//! desktop authentication agent (`pkexec` on Linux, `osascript` on macOS). That
//! helper binds the requested sockets, hands the file descriptors back over a
//! Unix socket, and exits immediately. The app then accepts connections on
//! those descriptors, so the connection's real peer address is preserved and
//! no privileged process keeps running.

use std::net::{TcpListener, UdpSocket};

/// Command line flag that turns the binary into the short-lived helper.
pub const ARG: &str = "--bind-privileged-ports";

/// Sockets handed over by the helper.
#[derive(Default)]
pub struct Privileged {
    pub dns_udp: Option<UdpSocket>,
    pub dns_tcp: Option<TcpListener>,
    pub http: Option<TcpListener>,
    pub https: Option<TcpListener>,
    /// Ports the helper could not open, with the reason.
    pub failures: Vec<String>,
}

#[cfg(all(
    unix,
    not(any(target_os = "android", target_os = "ios", target_os = "emscripten"))
))]
mod imp {
    use std::fs;
    use std::io;
    use std::mem;
    use std::net::{TcpListener, UdpSocket};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::io::{AsRawFd, FromRawFd, RawFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use super::{Privileged, ARG};

    const CONNECT_TIMEOUT: Duration = Duration::from_secs(120);

    /// True when binding `host:port` fails only because of missing privilege.
    /// A port that is already taken is not something elevation can fix.
    pub fn needs_privilege(host: &str, port: u16, udp: bool) -> bool {
        if std::env::var_os("PS5HUB_NO_ELEVATE").is_some() {
            return false;
        }
        let result = if udp {
            UdpSocket::bind((host, port)).map(|_| ())
        } else {
            TcpListener::bind((host, port)).map(|_| ())
        };
        match result {
            Ok(()) => false,
            Err(err) => err.kind() == io::ErrorKind::PermissionDenied,
        }
    }

    /// Ask for elevation and collect the sockets the helper bound.
    /// `ports` may contain 53 (UDP + TCP), 80 and 443 (TCP).
    pub fn request(
        http_host: &str,
        dns_host: &str,
        ports: &[u16],
    ) -> Result<Privileged, String> {
        if ports.is_empty() {
            return Ok(Privileged::default());
        }

        let path = socket_path();
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path)
            .map_err(|err| format!("could not create {}: {err}", path.display()))?;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        listener
            .set_nonblocking(true)
            .map_err(|err| format!("could not configure {}: {err}", path.display()))?;

        let uid = unsafe { libc::getuid() };
        let mut child = match launch(&path, uid, http_host, dns_host, ports) {
            Ok(child) => child,
            Err(err) => {
                let _ = fs::remove_file(&path);
                return Err(err);
            }
        };

        let deadline = Instant::now() + CONNECT_TIMEOUT;
        let result = loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    // Only root may hand over privileged sockets.
                    if peer_uid(&stream) != Some(0) {
                        continue;
                    }
                    match recv_fds(&stream) {
                        Ok((statuses, fds)) => break assemble(&statuses, fds, ports),
                        Err(err) => break Err(format!("the helper handshake failed: {err}")),
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    if let Ok(Some(status)) = child.try_wait() {
                        break Err(format!(
                            "the administrator prompt was cancelled or failed ({status})"
                        ));
                    }
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        break Err("timed out waiting for the administrator prompt".to_string());
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(err) => break Err(format!("could not receive the privileged sockets: {err}")),
            }
        };

        let _ = fs::remove_file(&path);
        let _ = child.try_wait();
        if result.is_err() {
            let _ = child.kill();
        }
        result
    }

    /// Runs the helper when this process was started with [`ARG`]. Returns true
    /// when this process was the helper (and exits from here).
    pub fn run_helper_from_args() -> bool {
        let args: Vec<String> = std::env::args().collect();
        if args.get(1).map(String::as_str) != Some(ARG) {
            return false;
        }

        let code = match helper(&args) {
            Ok(()) => 0,
            Err(err) => {
                eprintln!("[hub] privileged helper: {err}");
                1
            }
        };
        std::process::exit(code);
    }

    /// `<socket> <uid> <http-host> <dns-host> <port>...`
    fn helper(args: &[String]) -> Result<(), String> {
        if args.len() < 7 {
            return Err("missing helper arguments".to_string());
        }
        let path = Path::new(&args[2]);
        let uid = args[3]
            .parse::<u32>()
            .map_err(|_| "invalid owner uid".to_string())?;
        let http_host = args[4].trim();
        let dns_host = args[5].trim();
        let mut ports = Vec::new();
        for raw in &args[6..] {
            ports.push(
                raw.parse::<u16>()
                    .map_err(|_| format!("invalid port {raw}"))?,
            );
        }

        // The helper runs as root; only talk to the user who asked for it.
        // The socket lives in the sticky /tmp directory, so its own owner and
        // type are what matter (nobody else can unlink or replace it there).
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let meta = fs::symlink_metadata(path)
            .map_err(|err| format!("could not inspect {}: {err}", path.display()))?;
        if !meta.file_type().is_socket() || meta.uid() != uid {
            return Err(format!(
                "refusing to use {}: it is not a socket owned by uid {uid}",
                path.display()
            ));
        }

        let mut udp_sockets = Vec::new();
        let mut tcp_listeners = Vec::new();
        let mut fds = Vec::new();
        let mut statuses = Vec::new();
        let mut failures = Vec::new();

        for port in ports {
            let outcome: Result<(), String> = if port == 53 {
                UdpSocket::bind((dns_host, port))
                    .and_then(|udp| TcpListener::bind((dns_host, port)).map(|tcp| (udp, tcp)))
                    .map(|(udp, tcp)| {
                        fds.push(udp.as_raw_fd());
                        fds.push(tcp.as_raw_fd());
                        udp_sockets.push(udp);
                        tcp_listeners.push(tcp);
                    })
                    .map_err(|err| format!("could not open {dns_host}:{port}: {err}"))
            } else if port == 80 || port == 443 {
                TcpListener::bind((http_host, port))
                    .map(|listener| {
                        fds.push(listener.as_raw_fd());
                        tcp_listeners.push(listener);
                    })
                    .map_err(|err| format!("could not open {http_host}:{port}: {err}"))
            } else {
                Err(format!("port {port} is not supported by the helper"))
            };

            match outcome {
                Ok(()) => statuses.push(1u8),
                Err(err) => {
                    eprintln!("[hub] privileged helper: {err}");
                    statuses.push(0u8);
                    failures.push(err);
                }
            }
        }

        let stream = UnixStream::connect(path)
            .map_err(|err| format!("could not connect to the app: {err}"))?;
        send_fds(&stream, &statuses, &fds)?;

        // Closing the sockets here is fine: the app owns duplicates now.
        drop(udp_sockets);
        drop(tcp_listeners);
        Ok(())
    }

    fn socket_path() -> PathBuf {
        let name = format!("ps5-payload-hub-{}.sock", std::process::id());
        let tmp = Path::new("/tmp");
        if tmp.is_dir() {
            tmp.join(name)
        } else {
            std::env::temp_dir().join(name)
        }
    }

    #[cfg(target_os = "linux")]
    fn launch(
        path: &Path,
        uid: u32,
        http_host: &str,
        dns_host: &str,
        ports: &[u16],
    ) -> Result<Child, String> {
        let exe = std::env::current_exe()
            .map_err(|err| format!("could not locate the app binary: {err}"))?;
        let mut command = Command::new("pkexec");
        command
            .arg(&exe)
            .arg(ARG)
            .arg(path)
            .arg(uid.to_string())
            .arg(http_host)
            .arg(dns_host);
        for port in ports {
            command.arg(port.to_string());
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| {
                format!("could not start pkexec ({err}); install PolicyKit or run the app as root")
            })
    }

    #[cfg(target_os = "macos")]
    fn launch(
        path: &Path,
        uid: u32,
        http_host: &str,
        dns_host: &str,
        ports: &[u16],
    ) -> Result<Child, String> {
        let exe = std::env::current_exe()
            .map_err(|err| format!("could not locate the app binary: {err}"))?;
        let mut words = vec![
            exe.display().to_string(),
            ARG.to_string(),
            path.display().to_string(),
            uid.to_string(),
            http_host.to_string(),
            dns_host.to_string(),
        ];
        words.extend(ports.iter().map(|port| port.to_string()));
        let shell = words
            .iter()
            .map(|word| shell_quote(word))
            .collect::<Vec<_>>()
            .join(" ");
        let script = format!(
            "do shell script \"{}\" with administrator privileges",
            applescript_escape(&shell)
        );
        Command::new("osascript")
            .arg("-e")
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| format!("could not ask macOS for administrator rights: {err}"))
    }

    fn shell_quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\\''"))
    }

    fn applescript_escape(value: &str) -> String {
        value.replace('\\', "\\\\").replace('"', "\\\"")
    }

    fn assemble(statuses: &[u8], fds: Vec<RawFd>, ports: &[u16]) -> Result<Privileged, String> {
        if statuses.len() < ports.len() {
            for fd in &fds {
                unsafe { libc::close(*fd) };
            }
            return Err("the helper sent an incomplete reply".to_string());
        }

        let mut privileged = Privileged::default();
        let mut index = 0;
        for (slot, port) in ports.iter().enumerate() {
            if statuses[slot] == 0 {
                privileged.failures.push(format!(
                    "port {port} could not be opened by the privileged helper"
                ));
                continue;
            }
            match *port {
                53 => {
                    if index + 1 >= fds.len() {
                        break;
                    }
                    privileged.dns_udp = Some(unsafe { UdpSocket::from_raw_fd(fds[index]) });
                    privileged.dns_tcp = Some(unsafe { TcpListener::from_raw_fd(fds[index + 1]) });
                    index += 2;
                }
                80 => {
                    if index >= fds.len() {
                        break;
                    }
                    privileged.http = Some(unsafe { TcpListener::from_raw_fd(fds[index]) });
                    index += 1;
                }
                443 => {
                    if index >= fds.len() {
                        break;
                    }
                    privileged.https = Some(unsafe { TcpListener::from_raw_fd(fds[index]) });
                    index += 1;
                }
                _ => {}
            }
        }

        for fd in &fds[index..] {
            unsafe { libc::close(*fd) };
        }
        Ok(privileged)
    }

    fn peer_uid(stream: &UnixStream) -> Option<u32> {
        let fd = stream.as_raw_fd();
        unsafe {
            #[cfg(target_os = "linux")]
            {
                let mut cred: libc::ucred = mem::zeroed();
                let mut len = mem::size_of::<libc::ucred>() as libc::socklen_t;
                let rc = libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    &mut cred as *mut _ as *mut libc::c_void,
                    &mut len,
                );
                if rc == 0 {
                    return Some(cred.uid);
                }
            }
            #[cfg(target_os = "macos")]
            {
                let mut cred: libc::xucred = mem::zeroed();
                let mut len = mem::size_of::<libc::xucred>() as libc::socklen_t;
                let rc = libc::getsockopt(
                    fd,
                    libc::SOL_LOCAL,
                    libc::LOCAL_PEERCRED,
                    &mut cred as *mut _ as *mut libc::c_void,
                    &mut len,
                );
                if rc == 0 {
                    return Some(cred.cr_uid);
                }
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                let _ = fd;
            }
        }
        None
    }

    fn send_fds(stream: &UnixStream, payload: &[u8], fds: &[RawFd]) -> Result<(), String> {
        let mut iov = libc::iovec {
            iov_base: payload.as_ptr() as *mut libc::c_void,
            iov_len: payload.len(),
        };
        let mut control = if fds.is_empty() {
            Vec::new()
        } else {
            let bytes = fds.len() * mem::size_of::<RawFd>();
            let space = unsafe { libc::CMSG_SPACE(bytes as libc::c_uint) } as usize;
            vec![0u8; space]
        };
        let mut message: libc::msghdr = unsafe { mem::zeroed() };
        message.msg_iov = &mut iov;
        message.msg_iovlen = 1;

        if !fds.is_empty() {
            message.msg_control = control.as_mut_ptr() as *mut libc::c_void;
            message.msg_controllen = control.len() as _;
            unsafe {
                let header = libc::CMSG_FIRSTHDR(&message);
                if header.is_null() {
                    return Err("could not build the file descriptor message".to_string());
                }
                let bytes = fds.len() * mem::size_of::<RawFd>();
                (*header).cmsg_level = libc::SOL_SOCKET;
                (*header).cmsg_type = libc::SCM_RIGHTS;
                (*header).cmsg_len = libc::CMSG_LEN(bytes as libc::c_uint) as _;
                std::ptr::copy_nonoverlapping(
                    fds.as_ptr(),
                    libc::CMSG_DATA(header) as *mut RawFd,
                    fds.len(),
                );
            }
        }

        unsafe {
            if libc::sendmsg(stream.as_raw_fd(), &message, 0) < 0 {
                return Err(io::Error::last_os_error().to_string());
            }
        }
        Ok(())
    }

    fn recv_fds(stream: &UnixStream) -> io::Result<(Vec<u8>, Vec<RawFd>)> {
        let mut payload = [0u8; 16];
        let mut iov = libc::iovec {
            iov_base: payload.as_mut_ptr() as *mut libc::c_void,
            iov_len: payload.len(),
        };
        let mut control = vec![0u8; 256];
        let mut message: libc::msghdr = unsafe { mem::zeroed() };
        message.msg_iov = &mut iov;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr() as *mut libc::c_void;
        message.msg_controllen = control.len() as _;

        let mut fds = Vec::new();
        unsafe {
            let received = libc::recvmsg(stream.as_raw_fd(), &mut message, 0);
            if received < 0 {
                return Err(io::Error::last_os_error());
            }
            let statuses = payload[..received as usize].to_vec();

            let mut header = libc::CMSG_FIRSTHDR(&message);
            while !header.is_null() {
                if (*header).cmsg_level == libc::SOL_SOCKET
                    && (*header).cmsg_type == libc::SCM_RIGHTS
                {
                    let offset = libc::CMSG_LEN(0) as usize;
                    let length = (*header).cmsg_len as usize;
                    if length >= offset {
                        let count = (length - offset) / mem::size_of::<RawFd>();
                        let data = libc::CMSG_DATA(header) as *const RawFd;
                        for index in 0..count {
                            fds.push(std::ptr::read_unaligned(data.add(index)));
                        }
                    }
                }
                header = libc::CMSG_NXTHDR(&message, header);
            }
            return Ok((statuses, fds));
        }
    }
}

#[cfg(not(all(
    unix,
    not(any(target_os = "android", target_os = "ios", target_os = "emscripten"))
)))]
mod imp {
    use super::{Privileged, ARG};

    pub fn needs_privilege(_host: &str, _port: u16, _udp: bool) -> bool {
        false
    }

    pub fn request(
        _http_host: &str,
        _dns_host: &str,
        _ports: &[u16],
    ) -> Result<Privileged, String> {
        Err(format!("{ARG} is only supported on Linux and macOS"))
    }

    pub fn run_helper_from_args() -> bool {
        false
    }
}

pub use imp::{needs_privilege, request, run_helper_from_args};
