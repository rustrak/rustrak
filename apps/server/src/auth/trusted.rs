//! `RUSTRAK_AUTH_TRUSTED_NETWORKS` (#732): a request whose socket comes from
//! one of these networks acts as the owner, with no sign-in. For deployments
//! whose access is controlled outside Rustrak (an SSH tunnel, a private
//! cluster network, loopback in development). Off unless set.
//!
//! The peer is the socket's address, never `X-Forwarded-For`, which the
//! client writes. And since the operator's own browser connects from a
//! trusted address, nothing a web page can make that browser send is trusted:
//! a request from another origin (CORS lets any origin read the API) or
//! naming a host that is not this server (DNS rebinding) must sign in. Nor is
//! a request this server itself sent for a user, such as an uptime check.

use actix_web::{HttpRequest, web};
use std::net::IpAddr;
use std::str::FromStr;

use crate::auth::extractors::{foreign_origin, pool};
use crate::config::Config;
use crate::error::AppResult;
use crate::models::User;
use crate::services::{UsersService, egress};

/// An address and prefix length, like `10.0.0.0/8`. A bare address is
/// itself alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrustedNetwork {
    addr: IpAddr,
    prefix: u8,
}

impl FromStr for TrustedNetwork {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || format!("{s:?} is not an IP address or CIDR network");
        let (addr, prefix) = match s.trim().split_once('/') {
            Some((addr, prefix)) => (addr, Some(prefix.parse::<u8>().map_err(|_| bad())?)),
            None => (s.trim(), None),
        };
        let parsed: IpAddr = addr.parse().map_err(|_| bad())?;
        let max = if parsed.is_ipv4() { 32 } else { 128 };
        let prefix = prefix.unwrap_or(max);
        if prefix > max {
            return Err(bad());
        }
        // `::ffff:a.b.c.d/n` is the IPv4 network `a.b.c.d/(n - 96)`, the
        // form `contains` compares in.
        let addr = parsed.to_canonical();
        let prefix = match (parsed, addr) {
            (IpAddr::V6(_), IpAddr::V4(_)) => prefix.checked_sub(96).ok_or_else(bad)?,
            _ => prefix,
        };
        Ok(Self { addr, prefix })
    }
}

impl std::fmt::Display for TrustedNetwork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix)
    }
}

impl TrustedNetwork {
    pub fn contains(&self, ip: IpAddr) -> bool {
        // A dual-stack socket reports IPv4 peers as `::ffff:a.b.c.d`.
        let bits = |ip: IpAddr| match ip.to_canonical() {
            IpAddr::V4(v4) => (u32::from(v4) as u128, 32),
            IpAddr::V6(v6) => (u128::from(v6), 128),
        };
        let ((net, net_len), (peer, peer_len)) = (bits(self.addr), bits(ip));
        let shift = net_len - u32::from(self.prefix);
        net_len == peer_len && (shift == 128 || net >> shift == peer >> shift)
    }
}

/// The owner, when `req` comes from a trusted network and from this server's
/// own page or a non-browser client; `None` means sign in as usual.
pub async fn trusted_owner(req: &HttpRequest) -> AppResult<Option<User>> {
    let Some(config) = req.app_data::<web::Data<Config>>() else {
        return Ok(None);
    };
    let trusted = req.peer_addr().is_some_and(|peer| {
        config
            .auth_trusted_networks
            .iter()
            .any(|n| n.contains(peer.ip()))
    });
    // A monitor, an alert or a plugin pointed at this server comes from a
    // trusted address too, sent by whoever may configure one.
    let own = req.headers().contains_key(egress::OUTBOUND_HEADER);
    if !trusted || own || foreign_origin(req) || !own_host(req, config) {
        return Ok(None);
    }
    let pool = pool(req)?;
    let Some(id) = UsersService::primary_user_id(pool.get_ref()).await? else {
        return Ok(None);
    };
    let owner = UsersService::get_by_id(pool.get_ref(), id).await?;
    Ok(owner.filter(|u| u.ensure_active().is_ok()))
}

/// `Host` names this server: an IP address, `localhost`, or the host of
/// `PUBLIC_URL`/`DASHBOARD_URL`. A rebound domain names its own.
fn own_host(req: &HttpRequest, config: &Config) -> bool {
    let host_of = |authority: &str| {
        let url = if authority.contains("://") {
            authority.to_string()
        } else {
            format!("http://{authority}")
        };
        url::Url::parse(&url).ok()?.host().map(|h| h.to_owned())
    };
    // The `Host` the client sent (the URI's authority under HTTP/2), never
    // `connection_info().host()`, which prefers `Forwarded` and
    // `X-Forwarded-Host`: a rebound page sets those on a same-origin fetch.
    let raw = req
        .headers()
        .get(actix_web::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .or_else(|| req.uri().authority().map(|a| a.as_str()));
    match raw.and_then(host_of) {
        Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => true,
        Some(url::Host::Domain(name)) => {
            name.eq_ignore_ascii_case("localhost")
                || [
                    config.public_url.as_deref(),
                    config.dashboard.url.as_deref(),
                ]
                .into_iter()
                .flatten()
                .any(|url| host_of(url) == Some(url::Host::Domain(name.clone())))
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(s: &str) -> TrustedNetwork {
        s.parse().unwrap()
    }

    #[test]
    fn contains_follows_the_prefix() {
        assert!(net("10.0.0.0/8").contains("10.255.1.2".parse().unwrap()));
        assert!(!net("10.0.0.0/8").contains("11.0.0.1".parse().unwrap()));
        assert!(net("0.0.0.0/0").contains("8.8.8.8".parse().unwrap()));
        assert!(!net("0.0.0.0/0").contains("::1".parse().unwrap()));
        assert!(net("::1").contains("::1".parse().unwrap()));
        assert!(!net("::1").contains("::2".parse().unwrap()));
        assert!(net("fd00::/8").contains("fd12::1".parse().unwrap()));
        assert!(net("127.0.0.1").contains("::ffff:127.0.0.1".parse().unwrap()));
    }
}
