//! Which address a request really came from.
//!
//! Behind Cloudflare's tunnel every connection comes from the tunnel, and the
//! visitor's address is in the `CF-Connecting-IP` header. Anyone who reaches
//! the server directly can send that header too, so it only counts when the
//! connection comes from a proxy in `LINGO_TRUSTED_PROXIES`.

use crate::error::AppError;
use crate::state::AppState;
use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{Extensions, HeaderMap};
use ipnet::IpNet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Once;

/// The client's address, as an extractor.
pub struct ClientIp(pub IpAddr);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        of(&parts.headers, &parts.extensions, &state.cfg.trusted_proxies)
            .map(ClientIp)
            .ok_or_else(|| anyhow::anyhow!("the connection's address is unknown").into())
    }
}

/// The client's address, or None if even the connection's isn't known.
pub fn of(headers: &HeaderMap, extensions: &Extensions, trusted: &[IpNet]) -> Option<IpAddr> {
    let peer = extensions.get::<ConnectInfo<SocketAddr>>()?.0.ip().to_canonical();
    let Some(header) = headers.get("cf-connecting-ip") else {
        return Some(peer);
    };
    if !trusted.iter().any(|net| net.contains(&peer)) {
        static WARN: Once = Once::new();
        WARN.call_once(|| {
            tracing::warn!("ignoring CF-Connecting-IP from {peer}, which isn't in LINGO_TRUSTED_PROXIES");
        });
        return Some(peer);
    }
    let client = header.to_str().ok().and_then(|v| v.trim().parse::<IpAddr>().ok());
    Some(client.map_or(peer, |ip| ip.to_canonical()))
}

/// A comma-separated list of addresses and networks (`10.0.0.0/8`). The word
/// `gateway` stands for this machine's default gateway: in a container, that
/// is where connections from a proxy on the Docker host come from.
pub fn parse_proxies(list: &str) -> Vec<IpNet> {
    let items = list.split(',').map(str::trim).filter(|s| !s.is_empty());
    items
        .filter_map(|item| {
            let net = match item {
                "gateway" => default_gateway().map(IpNet::from),
                _ => item
                    .parse()
                    .ok()
                    .or_else(|| item.parse::<IpAddr>().ok().map(IpNet::from)),
            };
            if net.is_none() {
                tracing::warn!("LINGO_TRUSTED_PROXIES: ignoring \"{item}\"");
            }
            net
        })
        .collect()
}

fn default_gateway() -> Option<IpAddr> {
    gateway_in(&std::fs::read_to_string("/proc/net/route").ok()?)
}

/// The gateway of the default route in the format of `/proc/net/route`, where
/// addresses are hexadecimal numbers in the machine's own byte order.
fn gateway_in(routes: &str) -> Option<IpAddr> {
    routes.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace().skip(1);
        let (destination, gateway) = (fields.next()?, fields.next()?);
        let gateway = u32::from_str_radix(gateway, 16).ok()?;
        (destination == "00000000" && gateway != 0).then(|| Ipv4Addr::from(gateway.to_ne_bytes()).into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(peer: &str, header: Option<&str>, trusted: &str) -> String {
        let mut headers = HeaderMap::new();
        if let Some(h) = header {
            headers.insert("cf-connecting-ip", h.parse().unwrap());
        }
        let mut extensions = Extensions::new();
        extensions.insert(ConnectInfo(SocketAddr::new(peer.parse().unwrap(), 1234)));
        of(&headers, &extensions, &parse_proxies(trusted)).unwrap().to_string()
    }

    #[test]
    fn only_trusted_proxies_say_who_the_client_is() {
        let trusted = "127.0.0.1, ::1, 172.22.0.0/16, nonsense";
        let visitor = Some("203.0.113.7");
        assert_eq!(client("127.0.0.1", visitor, trusted), "203.0.113.7");
        assert_eq!(client("::1", visitor, trusted), "203.0.113.7");
        assert_eq!(client("172.22.0.1", visitor, trusted), "203.0.113.7");
        assert_eq!(client("::ffff:172.22.0.1", visitor, trusted), "203.0.113.7");
        assert_eq!(client("192.168.1.5", visitor, trusted), "192.168.1.5");
        assert_eq!(client("127.0.0.1", visitor, ""), "127.0.0.1");
        assert_eq!(client("127.0.0.1", None, trusted), "127.0.0.1");
        assert_eq!(client("127.0.0.1", Some("not an address"), trusted), "127.0.0.1");
        assert_eq!(client("127.0.0.1", Some("2001:db8::7"), trusted), "2001:db8::7");
    }

    #[test]
    #[cfg(target_endian = "little")]
    fn finds_the_gateway() {
        let header = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n";
        let local = "eth0\t000016AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0\n";
        let default = "eth0\t00000000\t010016AC\t0003\t0\t0\t0\t00000000\t0\t0\t0\n";
        assert_eq!(
            gateway_in(&format!("{header}{local}{default}")),
            Some("172.22.0.1".parse().unwrap())
        );
        assert_eq!(gateway_in(&format!("{header}{local}")), None);
    }
}
