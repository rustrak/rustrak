//! `rustrak healthcheck`: the probe the image's `HEALTHCHECK` runs.
//!
//! The runtime image is distroless, with no shell, curl or wget, so the binary
//! probes itself: a plain HTTP/1.0 GET on `/health` at its own `HOST`. Exit code 0
//! when the server answers 200, 1 otherwise.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// True when the server at `addr` answers `GET /health` with a 200.
pub fn probe(addr: SocketAddr) -> bool {
    let timeout = Duration::from_secs(3);
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    if stream
        .write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut status = [0u8; 12];
    stream.read_exact(&mut status).is_ok() && status.ends_with(b" 200")
}

/// The address the server listens on, from `HOST` and `PORT` as the server
/// reads them (defaults `0.0.0.0` and 8080).
pub fn local_addr() -> SocketAddr {
    let host = std::env::var("HOST").unwrap_or_else(|_| "0.0.0.0".into());
    let port = std::env::var("PORT")
        .ok()
        .and_then(|p| p.trim().parse().ok())
        .unwrap_or(8080);
    target(&host, port)
}

/// Where to reach a server bound to `host`: a wildcard bind (`0.0.0.0`, `::`)
/// is reached on loopback, any other address on itself.
fn target(host: &str, port: u16) -> SocketAddr {
    let ip = match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) if ip.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
        Ok(IpAddr::V6(ip)) if ip.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        Ok(ip) => ip,
        // A hostname such as `localhost`: resolve it as the bind did.
        Err(_) => match (host, port)
            .to_socket_addrs()
            .ok()
            .and_then(|mut a| a.next())
        {
            Some(addr) => return addr,
            None => Ipv4Addr::LOCALHOST.into(),
        },
    };
    SocketAddr::new(ip, port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn serve_once(response: &'static [u8]) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 256];
            let _ = stream.read(&mut buf);
            stream.write_all(response).unwrap();
        });
        addr
    }

    #[test]
    fn healthy_on_200() {
        let addr = serve_once(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n");
        assert!(probe(addr));
    }

    #[test]
    fn unhealthy_on_non_200() {
        let addr = serve_once(b"HTTP/1.1 503 Service Unavailable\r\n\r\n");
        assert!(!probe(addr));
    }

    #[test]
    fn target_follows_host() {
        assert_eq!(target("0.0.0.0", 8080), "127.0.0.1:8080".parse().unwrap());
        assert_eq!(target("::", 8080), "[::1]:8080".parse().unwrap());
        assert_eq!(target("10.0.0.5", 9000), "10.0.0.5:9000".parse().unwrap());
        assert_eq!(target("localhost", 8080).port(), 8080);
        assert!(target("localhost", 8080).ip().is_loopback());
    }

    #[test]
    fn unhealthy_when_nothing_listens() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        assert!(!probe(addr));
    }
}
