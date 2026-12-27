//! The one plain HTTP request the proxy relays: Cobalt asking the TV's own
//! web server.
//!
//! While patched, Cobalt sends its DIAL traffic through the proxy as plain
//! HTTP — notably the `dial_data` POST at `/ws/apps/YouTube/dial_data` when a
//! phone starts casting. The proxy is a `CONNECT` proxy, so those requests
//! were refused and phones listed the TV twice while casting; Vetro's plugin
//! 0.4.2 relays exactly that one destination. Only the TV's own web server on
//! loopback is relayed: no other host, no other port, and plain HTTP is never
//! a way to reach a `CONNECT` host.

/// The TV's web server, as Cobalt addresses it.
pub const PORT: u16 = 8080;

/// An absolute-form request for the TV's own web server, rewritten to origin
/// form. `None` for anything else, which the proxy refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request<'a> {
    pub method: &'a str,
    /// Path and query, e.g. `/ws/apps/YouTube/dial_data`.
    pub path: &'a str,
}

/// The request line `METHOD http://<host>:<port><path> HTTP/1.x` aimed at
/// the TV's own web server, or `None`.
pub fn request(line: &str) -> Option<Request<'_>> {
    let mut words = line.split(' ');
    let method = words.next()?;
    let target = words.next()?;
    let version = words.next()?;
    if words.next().is_some() || !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return None;
    }
    // The methods a DIAL client uses; anything else is not ours to relay.
    if !matches!(
        method,
        "GET" | "POST" | "PUT" | "DELETE" | "HEAD" | "OPTIONS" | "PATCH"
    ) {
        return None;
    }
    let rest = target.strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, "/"),
    };
    // Exact authority: `localhost`/`127.0.0.1` on [`PORT`]. A name that merely
    // ends in one of these, another port, credentials in the URL or a
    // bracketed IPv6 literal do not match.
    let (host, port) = authority.rsplit_once(':')?;
    if !matches!(host, "localhost" | "127.0.0.1") || port.parse::<u16>() != Ok(PORT) {
        return None;
    }
    Some(Request { method, path })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relays_the_dial_post() {
        assert_eq!(
            request("POST http://localhost:8080/ws/apps/YouTube/dial_data HTTP/1.1"),
            Some(Request {
                method: "POST",
                path: "/ws/apps/YouTube/dial_data",
            })
        );
        assert_eq!(
            request("GET http://127.0.0.1:8080/ws/apps/YouTube/dial_data?x=1 HTTP/1.0"),
            Some(Request {
                method: "GET",
                path: "/ws/apps/YouTube/dial_data?x=1",
            })
        );
        // No path at all means the root.
        assert_eq!(
            request("GET http://localhost:8080 HTTP/1.1").map(|request| request.path),
            Some("/")
        );
    }

    #[test]
    fn refuses_everything_else() {
        // Another port.
        assert_eq!(request("GET http://localhost:8081/ HTTP/1.1"), None);
        // Another host, including names that look like loopback.
        assert_eq!(request("GET http://example.com:8080/ HTTP/1.1"), None);
        assert_eq!(request("GET http://127.0.0.2:8080/ HTTP/1.1"), None);
        assert_eq!(request("GET http://localhost.example:8080/ HTTP/1.1"), None);
        assert_eq!(
            request("GET http://localhost:8080@example.com/ HTTP/1.1"),
            None
        );
        // IPv6 loopback is not the address Cobalt uses; keep it out.
        assert_eq!(request("GET http://[::1]:8080/ HTTP/1.1"), None);
        // https and other schemes.
        assert_eq!(request("GET https://localhost:8080/ HTTP/1.1"), None);
        // Origin form: a plain request is never tunnelled.
        assert_eq!(request("GET /ws/apps/YouTube/dial_data HTTP/1.1"), None);
        // Not a request we relay.
        assert_eq!(request("CONNECT http://localhost:8080/ HTTP/1.1"), None);
        assert_eq!(request("TRACE http://localhost:8080/ HTTP/1.1"), None);
        assert_eq!(request("PRI * HTTP/1.1"), None);
        // Truncated or padded lines.
        assert_eq!(request("GET http://localhost:8080/"), None);
        assert_eq!(request("GET http://localhost:8080/ HTTP/1.1 extra"), None);
        assert_eq!(request(""), None);
    }
}
