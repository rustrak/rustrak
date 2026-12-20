//! Where the requests this server makes for its users may go, and the mark
//! they carry. A user picks the URL of an uptime monitor, an alert or a
//! forward, but the request leaves from the server's own network.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::services::oauth::{embedded_v4, is_public};

/// On every request made for a user. One that comes back in is this server
/// calling itself, so it never gets the trust its address has
/// (`RUSTRAK_AUTH_TRUSTED_NETWORKS`).
pub(crate) const OUTBOUND_HEADER: &str = "x-rustrak-outbound";

/// A client builder whose requests carry [`OUTBOUND_HEADER`]. A caller that
/// sets the header replaces its value, not its presence.
pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        OUTBOUND_HEADER,
        reqwest::header::HeaderValue::from_static("1"),
    );
    reqwest::Client::builder().default_headers(headers)
}

/// Why an address may not be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    NotPublic,
    CloudMetadata,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotPublic => "Destination not allowed: it is not on the public internet",
            Self::CloudMetadata => {
                "Destination not allowed: it is a link-local or cloud metadata address"
            }
        })
    }
}

impl std::error::Error for Refused {}

impl Refused {
    /// The refusal inside a request's error, if that is what stopped it.
    pub(crate) fn find(e: &reqwest::Error) -> Option<Self> {
        let mut source = std::error::Error::source(e);
        while let Some(err) = source {
            if let Some(refused) = err.downcast_ref::<Self>() {
                return Some(*refused);
            }
            source = err.source();
        }
        None
    }
}

/// Whether `ip` may be reached. `private` opens loopback and private
/// networks; nothing opens the cloud metadata addresses.
fn check_ip(ip: IpAddr, private: bool) -> Result<(), Refused> {
    if !private && !is_public(ip) {
        Err(Refused::NotPublic)
    } else if is_cloud_metadata(ip) {
        Err(Refused::CloudMetadata)
    } else {
        Ok(())
    }
}

/// [`check_ip`] on a URL whose host is an IP literal, which never reaches the
/// resolver. A name passes: [`Resolver`] checks what it resolves to.
pub(crate) fn check_url(url: &url::Url, private: bool) -> Result<(), Refused> {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => check_ip(ip.into(), private),
        Some(url::Host::Ipv6(ip)) => check_ip(ip.into(), private),
        _ => Ok(()),
    }
}

/// Where a cloud hands a machine its credentials and configuration: all of
/// link-local (AWS, Google Cloud, Azure and most others, at 169.254.169.254)
/// and the few addresses outside it.
fn is_cloud_metadata(ip: IpAddr) -> bool {
    const AZURE_WIRE_SERVER: Ipv4Addr = Ipv4Addr::new(168, 63, 129, 16);
    const ALIBABA: Ipv4Addr = Ipv4Addr::new(100, 100, 100, 200);
    const GOOGLE_V6: Ipv6Addr = Ipv6Addr::new(0xfd20, 0xce, 0, 0, 0, 0, 0, 0x254);
    match ip {
        IpAddr::V4(v4) => v4.is_link_local() || v4 == AZURE_WIRE_SERVER || v4 == ALIBABA,
        IpAddr::V6(v6) => {
            if let Some(v4) = embedded_v4(v6) {
                return is_cloud_metadata(v4.into());
            }
            let s = v6.segments();
            (s[0] & 0xffc0) == 0xfe80
                // AWS, fd00:ec2::/32.
                || (s[0] == 0xfd00 && s[1] == 0xec2)
                || v6 == GOOGLE_V6
                // Teredo and local-use NAT64 hide or vary where they lead.
                || (s[0] == 0x2001 && s[1] == 0)
                || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
        }
    }
}

/// Resolves a name and hands the client only the addresses it may reach;
/// the function says whether private ones are. The addresses checked are the
/// ones connected to, so a rebinding DNS answer cannot slip another in
/// between a check and the connection.
pub(crate) struct Resolver(pub fn() -> bool);

impl reqwest::dns::Resolve for Resolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let private = (self.0)();
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            Ok(Box::new(allowed(found, private)?.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// The addresses that may be reached, or why none of them may.
fn allowed(
    found: impl Iterator<Item = SocketAddr>,
    private: bool,
) -> Result<Vec<SocketAddr>, Refused> {
    let mut refused = Refused::NotPublic;
    let mut addrs = Vec::new();
    for addr in found {
        match check_ip(addr.ip(), private) {
            Ok(()) => addrs.push(addr),
            Err(e) => refused = e,
        }
    }
    if addrs.is_empty() {
        return Err(refused);
    }
    Ok(addrs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_metadata_is_refused_even_with_private_networks_allowed() {
        for ip in [
            "169.254.169.254",
            "169.254.170.2",
            "168.63.129.16",
            "100.100.100.200",
            "fe80::1",
            "fd00:ec2::254",
            "fd20:ce::254",
            // The same IPv4 address, carried by an IPv6 one.
            "::ffff:169.254.169.254",
            "::ffff:0:169.254.169.254",
            "::169.254.169.254",
            "64:ff9b::169.254.169.254",
            "2002:a9fe:a9fe::1",
            "64:ff9b:1::169.254.169.254",
        ] {
            let ip = ip.parse().unwrap();
            assert_eq!(check_ip(ip, true), Err(Refused::CloudMetadata), "{ip}");
            assert!(check_ip(ip, false).is_err(), "{ip}");
        }
    }

    #[test]
    fn private_networks_are_reached_only_when_allowed() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.17.0.1",
            "192.168.1.1",
            "100.64.0.1",
            "::1",
            "fd12:3456::1",
            "::ffff:10.0.0.1",
        ] {
            let ip = ip.parse().unwrap();
            assert_eq!(check_ip(ip, true), Ok(()), "{ip}");
            assert_eq!(check_ip(ip, false), Err(Refused::NotPublic), "{ip}");
        }
        for private in [true, false] {
            assert_eq!(check_ip("8.8.8.8".parse().unwrap(), private), Ok(()));
        }
    }

    #[test]
    fn a_name_keeps_only_the_addresses_it_may_reach() {
        let addrs = |ips: &[&str]| -> Vec<SocketAddr> {
            ips.iter()
                .map(|ip| SocketAddr::new(ip.parse().unwrap(), 0))
                .collect()
        };
        let mixed = addrs(&["169.254.169.254", "10.0.0.1"]);
        assert_eq!(allowed(mixed.into_iter(), true), Ok(addrs(&["10.0.0.1"])));
        let metadata = addrs(&["169.254.169.254"]);
        assert_eq!(
            allowed(metadata.into_iter(), true),
            Err(Refused::CloudMetadata)
        );
    }
}
