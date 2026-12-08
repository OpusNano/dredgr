//! Who a request comes from: whether it counts as local under
//! `authenticationRequired: disabledForLocalAddresses` ([`counts_as_local`]), and the client a
//! failed login is counted against ([`client`], `auth::failures`).
//!
//! Local is Prowlarr's rule for the address: an IPv4-mapped IPv6 address is read as
//! IPv4 first; loopback, the private ranges, link-local and the IPv6 unique-local and old
//! site-local ranges are local, `100.64.0.0/10` (carrier-grade NAT) only when trusted. dredgr
//! adds two conditions: no proxy header (a proxy on this machine makes every client look
//! local; dredgr trusts none) and a `Host` that is an IP address, `localhost` or one of
//! `allowedHosts`, so a page of another site whose name was pointed at this machine (DNS
//! rebinding) is never local.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use hyper::header::{HOST, HeaderMap};

/// The headers a reverse proxy names its client with. A request carrying one is never local.
const PROXY_HEADERS: [&str; 3] = ["x-forwarded-for", "forwarded", "x-real-ip"];

/// Whether `ip` is a local address by Prowlarr's rule; `100.64.0.0/10` only with `cgnat`.
/// [`crate::tls::is_local`]'s ranges (the certificate setting's) and, as Prowlarr's login rule
/// reads, the old IPv6 site-local `fec0::/10`.
pub fn is_local(ip: IpAddr, cgnat: bool) -> bool {
    crate::tls::is_local(ip)
        || match ip.to_canonical() {
            IpAddr::V4(v4) => cgnat && v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]),
            IpAddr::V6(v6) => v6.segments()[0] & 0xffc0 == 0xfec0,
        }
}

/// Whether the request's `Host` (its port aside) is an IP address, `localhost` or one of
/// `allowed` (lower case, as the setting keeps them). No `Host`, or one sent twice, is none.
pub fn host_ok(headers: &HeaderMap, allowed: &[String]) -> bool {
    let mut all = headers.get_all(HOST).iter();
    let (Some(host), None) = (all.next(), all.next()) else { return false };
    let Ok(host) = host.to_str() else { return false };
    let name = match host.strip_prefix('[') {
        // `[v6]` or `[v6]:port`.
        Some(rest) => match rest.split_once(']') {
            Some((v6, port))
                if port.is_empty()
                    || port
                        .strip_prefix(':')
                        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) =>
            {
                return v6.parse::<Ipv6Addr>().is_ok();
            }
            _ => return false,
        },
        None => match host.rsplit_once(':') {
            Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => name,
            Some(_) => return false,
            None => host,
        },
    };
    let name = name.to_ascii_lowercase();
    name.parse::<Ipv4Addr>().is_ok() || name == "localhost" || allowed.contains(&name)
}

/// Whether a request from `peer` with `headers` counts as local: a local address, no proxy
/// header, and a `Host` of [`host_ok`]. An unknown peer never does.
pub fn counts_as_local(peer: Option<IpAddr>, headers: &HeaderMap, allowed: &[String], cgnat: bool) -> bool {
    peer.is_some_and(|ip| is_local(ip, cgnat))
        && PROXY_HEADERS.iter().all(|h| !headers.contains_key(*h))
        && host_ok(headers, allowed)
}

/// The client failed logins are counted against: the peer (an IPv6 address by its /64, which
/// one machine or one home is given), or, from a proxy on this machine (a loopback peer), the
/// address it names last (`X-Forwarded-For`'s last entry, else `Forwarded`'s last `for=`):
/// the one it saw, which its client cannot forge. `None` when the peer is unknown.
pub fn client(peer: Option<IpAddr>, headers: &HeaderMap) -> Option<IpAddr> {
    let peer = peer?.to_canonical();
    let named = || {
        let last = |name: &str| {
            headers
                .get_all(name)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(','))
                .next_back()
                .map(str::trim)
        };
        let forwarded = || {
            let last = last("forwarded")?;
            let v = last
                .split(';')
                .filter_map(|p| p.trim().split_once('='))
                .find(|(k, _)| k.trim().eq_ignore_ascii_case("for"))?
                .1;
            Some(v.trim().trim_matches('"'))
        };
        let text = last("x-forwarded-for").or_else(forwarded)?;
        read_address(text)
    };
    let ip = if peer.is_loopback() { named().map_or(peer, |ip| ip.to_canonical()) } else { peer };
    Some(match ip {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
        v4 => v4,
    })
}

/// An address as a proxy writes it: `a.b.c.d`, `a.b.c.d:port`, `v6`, `[v6]` or `[v6]:port`.
fn read_address(text: &str) -> Option<IpAddr> {
    if let Ok(ip) = text.parse::<IpAddr>() {
        return Some(ip);
    }
    if let Some(rest) = text.strip_prefix('[') {
        return rest.split_once(']')?.0.parse::<Ipv6Addr>().ok().map(IpAddr::V6);
    }
    text.rsplit_once(':')?.0.parse::<Ipv4Addr>().ok().map(IpAddr::V4)
}

/// How a client is named in the log: an IPv6 one by its /64.
pub fn shown(client: Option<IpAddr>) -> String {
    match client {
        Some(IpAddr::V6(v6)) => format!("{v6}/64"),
        Some(v4) => v4.to_string(),
        None => "an unknown client".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("an address")
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(hyper::header::HeaderName::from_bytes(k.as_bytes()).expect("name"), v.parse().expect("value"));
        }
        h
    }

    /// Each range at its edges, both ways, and IPv4-mapped addresses read as IPv4.
    #[test]
    fn the_local_ranges_at_their_edges() {
        let local = [
            "127.0.0.0",
            "127.255.255.255",
            "10.0.0.0",
            "10.255.255.255",
            "172.16.0.0",
            "172.31.255.255",
            "192.168.0.0",
            "192.168.255.255",
            "169.254.0.0",
            "169.254.255.255",
            "::1",
            "fe80::",
            "febf:ffff::1",
            "fc00::",
            "fdff:ffff::1",
            "fec0::",
            "feff:ffff::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.2",
        ];
        let not = [
            "126.255.255.255",
            "128.0.0.0",
            "9.255.255.255",
            "11.0.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.167.255.255",
            "192.169.0.0",
            "169.253.255.255",
            "169.255.0.0",
            "0.0.0.0",
            "8.8.8.8",
            "::",
            "::2",
            "fe7f:ffff::1",
            "fbff:ffff::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:8.8.8.8",
            "::ffff:100.64.0.1",
            "100.64.0.0",
            "100.127.255.255",
        ];
        for a in local {
            assert!(is_local(ip(a), false), "{a} is local");
        }
        for a in not {
            assert!(!is_local(ip(a), false), "{a} is not local");
        }
        for a in ["100.64.0.0", "100.127.255.255", "::ffff:100.100.1.1"] {
            assert!(is_local(ip(a), true), "{a} with CGNAT trusted");
        }
        for a in ["100.63.255.255", "100.128.0.0"] {
            assert!(!is_local(ip(a), true), "{a} is not CGNAT");
        }
    }

    #[test]
    fn host_is_an_address_localhost_or_allowed() {
        let allowed = vec!["dredgr.lan".to_string()];
        for host in [
            "127.0.0.1",
            "192.168.1.5:9696",
            "[::1]",
            "[fe80::1]:9696",
            "localhost",
            "LocalHost:9696",
            "dredgr.lan",
            "DREDGR.lan:80",
        ] {
            assert!(host_ok(&headers(&[("host", host)]), &allowed), "{host}");
        }
        for host in [
            "evil.example",
            "evil.example:9696",
            "dredgr.lan.evil.example",
            "localhost.",
            "localhost:",
            "localhost:x",
            "[::1",
            "[::1]x",
            "[::1]:",
            "[evil]",
            "::1",
            "",
            "127.0.0.1.evil.example",
        ] {
            assert!(!host_ok(&headers(&[("host", host)]), &allowed), "{host}");
        }
        assert!(!host_ok(&headers(&[]), &allowed), "no Host");
        assert!(!host_ok(&headers(&[("host", "localhost"), ("host", "evil.example")]), &allowed), "two");
        assert!(!host_ok(&headers(&[("host", "dredgr.lan")]), &[]), "not allowed");
    }

    #[test]
    fn a_proxy_header_or_another_host_is_never_local() {
        let h = |extra: &[(&str, &str)]| {
            let mut all = vec![("host", "localhost:9696")];
            all.extend_from_slice(extra);
            headers(&all)
        };
        assert!(counts_as_local(Some(ip("127.0.0.1")), &h(&[]), &[], false));
        assert!(counts_as_local(Some(ip("::ffff:10.1.2.3")), &h(&[]), &[], false));
        for proxy in [
            ("x-forwarded-for", "127.0.0.1"),
            ("forwarded", "for=127.0.0.1"),
            ("x-real-ip", "127.0.0.1"),
            ("X-Forwarded-For", ""),
        ] {
            assert!(!counts_as_local(Some(ip("127.0.0.1")), &h(&[proxy]), &[], false), "{proxy:?}");
        }
        assert!(!counts_as_local(None, &h(&[]), &[], false), "an unknown peer");
        assert!(!counts_as_local(Some(ip("8.8.8.8")), &h(&[]), &[], false));
        assert!(!counts_as_local(Some(ip("100.64.0.1")), &h(&[]), &[], false));
        assert!(counts_as_local(Some(ip("100.64.0.1")), &h(&[]), &[], true));
        assert!(
            !counts_as_local(Some(ip("127.0.0.1")), &headers(&[("host", "rebound.example")]), &[], false),
            "DNS rebinding"
        );
    }

    #[test]
    fn the_client_of_a_failed_login() {
        let none = headers(&[]);
        assert_eq!(client(None, &none), None);
        assert_eq!(client(Some(ip("203.0.113.9")), &none), Some(ip("203.0.113.9")));
        assert_eq!(client(Some(ip("::ffff:203.0.113.9")), &none), Some(ip("203.0.113.9")));
        assert_eq!(client(Some(ip("2001:db8:1:2:3:4:5:6")), &none), Some(ip("2001:db8:1:2::")), "IPv6 by its /64");
        assert_eq!(
            client(Some(ip("192.168.1.1")), &headers(&[("x-forwarded-for", "203.0.113.9")])),
            Some(ip("192.168.1.1")),
            "a proxy not on this machine is the client"
        );
        for (name, value) in [
            ("x-forwarded-for", "198.51.100.1, 203.0.113.9"),
            ("x-forwarded-for", "203.0.113.9:4711"),
            ("forwarded", "for=198.51.100.1, for=203.0.113.9;proto=https"),
            ("forwarded", "proto=https;for=\"203.0.113.9:80\""),
        ] {
            assert_eq!(
                client(Some(ip("127.0.0.1")), &headers(&[(name, value)])),
                Some(ip("203.0.113.9")),
                "a loopback proxy's last address named: {value}"
            );
        }
        assert_eq!(
            client(Some(ip("::1")), &headers(&[("x-forwarded-for", "[2001:db8::7]:80")])),
            Some(ip("2001:db8::"))
        );
        assert_eq!(
            client(Some(ip("::1")), &headers(&[("forwarded", "for=\"[2001:db8:0:1::7]\"")])),
            Some(ip("2001:db8:0:1::"))
        );
        assert_eq!(
            client(Some(ip("127.0.0.1")), &headers(&[("x-forwarded-for", "unknown")])),
            Some(ip("127.0.0.1")),
            "unreadable: the proxy itself"
        );
        assert_eq!(shown(Some(ip("2001:db8:1:2::"))), "2001:db8:1:2::/64");
    }
}
