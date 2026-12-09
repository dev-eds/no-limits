use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

/// Detect the IPv4 address of the interface used for the default route.
///
/// Connecting a UDP socket does not send packets; it only asks the routing
/// table which source address would be used. This picks the LAN address
/// (for example `192.168.1.100`) instead of a WSL/Hyper-V/virtual adapter.
pub fn detect_lan_ipv4() -> Option<Ipv4Addr> {
    for probe in ["8.8.8.8:53", "1.1.1.1:53", "77.88.8.8:53"] {
        let addr: SocketAddr = match probe.parse() {
            Ok(addr) => addr,
            Err(_) => continue,
        };

        let socket = match UdpSocket::bind(("0.0.0.0", 0)) {
            Ok(socket) => socket,
            Err(_) => continue,
        };

        if socket.connect(addr).is_err() {
            continue;
        }

        if let Ok(local) = socket.local_addr() {
            if let IpAddr::V4(ip) = local.ip() {
                if !ip.is_loopback() && !ip.is_unspecified() {
                    return Some(ip);
                }
            }
        }
    }

    None
}

/// Resolve the DNS answer address.
///
/// `auto` (or an empty value) means "the LAN address of this computer". An
/// explicit IPv4 address is honoured, and `localhost` opts back into loopback.
pub fn resolve_target(raw: &str) -> Ipv4Addr {
    let value = raw.trim();

    if value.is_empty() || value.eq_ignore_ascii_case("auto") {
        detect_lan_ipv4().unwrap_or(Ipv4Addr::LOCALHOST)
    } else if value.eq_ignore_ascii_case("localhost") {
        Ipv4Addr::LOCALHOST
    } else {
        value
            .parse()
            .unwrap_or_else(|_| detect_lan_ipv4().unwrap_or(Ipv4Addr::LOCALHOST))
    }
}

/// Resolve the DNS listener addresses.
///
/// `auto` listens on loopback and the detected LAN address, so the app works
/// locally and other devices can query it. A specific address is used as-is;
/// `0.0.0.0` binds the wildcard address.
pub fn listen_ips(raw: &str) -> Vec<Ipv4Addr> {
    let value = raw.trim();

    if value.is_empty() || value.eq_ignore_ascii_case("auto") {
        let mut ips = vec![Ipv4Addr::LOCALHOST];
        if let Some(lan) = detect_lan_ipv4() {
            if lan != Ipv4Addr::LOCALHOST && !ips.contains(&lan) {
                ips.push(lan);
            }
        }
        ips
    } else if let Ok(ip) = value.parse::<Ipv4Addr>() {
        vec![ip]
    } else {
        vec![Ipv4Addr::LOCALHOST]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_targets_are_honoured() {
        assert_eq!(resolve_target("127.0.0.1"), Ipv4Addr::LOCALHOST);
        assert_eq!(
            resolve_target("192.168.1.100"),
            Ipv4Addr::new(192, 168, 1, 100)
        );
        assert_eq!(
            resolve_target("localhost"),
            Ipv4Addr::LOCALHOST
        );
    }

    #[test]
    fn explicit_listen_address_is_used() {
        assert_eq!(
            listen_ips("192.168.1.100"),
            vec![Ipv4Addr::new(192, 168, 1, 100)]
        );
        assert_eq!(
            listen_ips("0.0.0.0"),
            vec![Ipv4Addr::UNSPECIFIED]
        );
    }
}
