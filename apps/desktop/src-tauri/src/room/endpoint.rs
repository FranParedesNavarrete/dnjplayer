//! The iroh endpoint (spec §2.2, API notes from the S0.1 spike).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use iroh::endpoint::{presets, Connection};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};

use super::protocol::ALPN_ROOM;

/// How long `room_create` waits for a home relay before handing out a ticket
/// with direct addresses only (offline, or the relay is slow). Two instances on
/// the same machine still find each other through the direct addresses.
const ONLINE_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetMode {
    /// n0 public relays + DNS address lookup (production).
    N0,
    /// No relay, no address lookup, loopback only. Hermetic tests.
    #[cfg_attr(not(test), allow(dead_code))]
    LocalOnly,
}

/// Bind a fresh endpoint with an ephemeral key (one per room session).
pub async fn bind(mode: NetMode, accept_room: bool) -> Result<Endpoint, String> {
    let alpns = if accept_room { vec![ALPN_ROOM.to_vec()] } else { vec![] };
    let builder = match mode {
        NetMode::N0 => Endpoint::builder(presets::N0),
        NetMode::LocalOnly => Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .bind_addr("127.0.0.1:0")
            .map_err(|e| format!("bind: {e}"))?,
    };
    builder
        .alpns(alpns)
        .secret_key(SecretKey::generate())
        .bind()
        .await
        .map_err(|e| format!("bind: {e}"))
}

/// The address to put in the invite. Waits (bounded) for the endpoint to be
/// online so the ticket carries the home relay, then makes sure it carries at
/// least one IP address: if address discovery has not produced any yet, the
/// bound sockets on loopback are added, which is all two instances on the
/// same machine need.
pub async fn ticket_addr(ep: &Endpoint, mode: NetMode) -> EndpointAddr {
    if mode == NetMode::N0 && tokio::time::timeout(ONLINE_TIMEOUT, ep.online()).await.is_err() {
        log::warn!("[room] no relay connection after {ONLINE_TIMEOUT:?}; the invite carries direct addresses only");
    }
    let mut addr = ep.addr();
    if addr.ip_addrs().next().is_none() {
        for s in ep.bound_sockets() {
            let ip = match s.ip() {
                IpAddr::V4(v) if v.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
                IpAddr::V6(v) if v.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
                ip => ip,
            };
            addr = addr.with_ip_addr(SocketAddr::new(ip, s.port()));
        }
    }
    addr
}

/// Owned snapshot of the selected path (a `Path` borrows the connection, so it
/// must never be held across an await).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathInfo {
    pub direct: bool,
    pub rtt_ms: f64,
}

pub fn selected_path(conn: &Connection) -> Option<PathInfo> {
    conn.paths().iter().find(|p| p.is_selected()).map(|p| PathInfo {
        direct: !p.is_relay(),
        rtt_ms: (p.rtt().as_secs_f64() * 1e4).round() / 10.0,
    })
}

/// Close an endpoint without letting a wedged close stall the caller.
pub async fn close_bounded(ep: &Endpoint, limit: Duration) {
    if tokio::time::timeout(limit, ep.close()).await.is_err() {
        log::debug!("[room] endpoint close exceeded {limit:?}; abandoning it");
    }
}
