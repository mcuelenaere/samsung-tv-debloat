use crate::{is_tv_page, local, row};
use std::io::{self, BufReader, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use tv_mitm::http::{self, Head, Script, Site};
use tv_mitm::proxy::{self, connect, IDLE};
use tv_tizen::tls;
use tv_tweak::log;

/// Opened and rewritten; every other host is a plain tunnel.
const MITM_HOSTS: &[&str] = &["www.youtube.com", "youtube.com"];

const SITE: Site = Site {
    script_path: "/tv-suite/tizentube.js",
    is_page: is_tv_page,
    first: false,
    csp: Some(CSP),
};

/// Cobalt closes a page without a CSP header, so YouTube's is replaced by
/// one that allows the injected script (as Vetro does).
const CSP: &str = "default-src * data: blob: 'unsafe-inline' 'unsafe-eval'; \
    img-src * data: blob:; media-src * data: blob:; \
    script-src * data: blob: 'unsafe-inline' 'unsafe-eval'; \
    style-src * data: blob: 'unsafe-inline'; connect-src *; font-src * data:";

/// What the proxy threads read.
pub struct Shared {
    /// Our www.youtube.com certificate; `None` = tunnel only.
    pub server: RwLock<Option<Arc<tls::Context>>>,
    pub script: RwLock<Option<Arc<Script>>>,
    client: tls::Context,
    pub connections: Arc<AtomicUsize>,
    pub tunnels: AtomicUsize,
    pub opened: AtomicUsize,
    pub pages: AtomicUsize,
    /// Plain HTTP requests relayed to the TV's own web server (DIAL).
    pub relayed: AtomicUsize,
}

/// Starts the proxy, which only tunnels until there is a certificate and a
/// script.
pub fn start() -> io::Result<Arc<Shared>> {
    let shared = Arc::new(Shared {
        server: RwLock::new(None),
        script: RwLock::new(None),
        client: proxy::client()?,
        connections: Arc::default(),
        tunnels: AtomicUsize::new(0),
        opened: AtomicUsize::new(0),
        pages: AtomicUsize::new(0),
        relayed: AtomicUsize::new(0),
    });
    let proxied = shared.clone();
    thread::spawn(move || {
        proxy::serve(row::PROXY, proxied.connections.clone(), move |stream| {
            handle(&proxied, stream)
        })
    });
    Ok(shared)
}

/// One proxy connection: a plain request to the TV's own web server, which is
/// relayed, or `CONNECT host:port`, then a tunnel — or our TLS and
/// [`proxy::relay`] for www.youtube.com.
fn handle(shared: &Shared, mut stream: TcpStream) -> io::Result<()> {
    stream.set_read_timeout(Some(IDLE))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let Some(head) = http::read_head(&mut reader)? else {
        return Ok(());
    };
    // While patched, Cobalt sends plain HTTP to the TV's own web server — the
    // DIAL `dial_data` POST at the start of casting. A CONNECT-only proxy
    // refused those, and phones then listed the TV twice. Relay exactly
    // loopback:8080; every other plain request is refused below, and https is
    // never reachable this way.
    if let Some(request) = local::request(&head.line) {
        return relay_local(shared, &mut stream, &head, request, &mut reader);
    }
    let target = head
        .line
        .strip_prefix("CONNECT ")
        .and_then(|rest| {
            rest.strip_suffix(" HTTP/1.1")
                .or(rest.strip_suffix(" HTTP/1.0"))
        })
        .and_then(|target| target.rsplit_once(':'))
        .and_then(|(host, port)| Some((host.to_ascii_lowercase(), port.parse::<u16>().ok()?)))
        .filter(|(host, _)| {
            !host.is_empty()
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        });
    let Some((host, port)) = target else {
        stream.write_all(
            b"HTTP/1.1 405 Method Not Allowed\r\nconnection: close\r\ncontent-length: 0\r\n\r\n",
        )?;
        return Ok(());
    };
    let leftover = reader.buffer().to_vec();
    drop(reader);

    let server = shared.server.read().unwrap().clone();
    let script = shared.script.read().unwrap().clone();
    if let (Some(server), Some(script), true, true) = (
        server,
        script,
        port == 443 && MITM_HOSTS.contains(&host.as_str()),
        leftover.is_empty(),
    ) {
        shared.opened.fetch_add(1, Ordering::Relaxed);
        stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
        return proxy::relay(
            &SITE,
            &host,
            &server,
            stream,
            || proxy::secure(&shared.client, connect(&host, 443)?, &host),
            &script,
            || {
                shared.pages.fetch_add(1, Ordering::Relaxed);
                log("YouTube TV page: TizenTube added");
            },
        );
    }

    shared.tunnels.fetch_add(1, Ordering::Relaxed);
    let mut upstream = match connect(&host, port) {
        Ok(upstream) => upstream,
        Err(error) => {
            stream.write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nconnection: close\r\ncontent-length: 0\r\n\r\n",
            )?;
            return Err(error);
        }
    };
    stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
    upstream.write_all(&leftover)?;
    // Media streams can idle in one direction for long; a tunnel ends when
    // either side closes.
    stream.set_read_timeout(None)?;
    let (mut down_from, mut down_to) = (upstream.try_clone()?, stream.try_clone()?);
    let downstream = thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let _ = io::copy(&mut down_from, &mut down_to);
            let _ = down_from.shutdown(Shutdown::Both);
            let _ = down_to.shutdown(Shutdown::Both);
        })?;
    let _ = io::copy(&mut stream, &mut upstream);
    let _ = stream.shutdown(Shutdown::Both);
    let _ = upstream.shutdown(Shutdown::Both);
    let _ = downstream.join();
    Ok(())
}

/// A plain HTTP request for the TV's own web server: rewrite the absolute
/// form to origin form, drop the hop-by-hop headers, ask for one reply and
/// close, then copy both directions until close. Only loopback:8080 reaches
/// this (see [`local::request`]); no other host, no other port, and never a
/// TLS host.
fn relay_local(
    shared: &Shared,
    stream: &mut TcpStream,
    head: &Head,
    request: local::Request<'_>,
    reader: &mut BufReader<TcpStream>,
) -> io::Result<()> {
    let mut forwarded = head.clone();
    forwarded.line = format!("{} {} HTTP/1.1", request.method, request.path);
    for name in ["proxy-connection", "connection", "keep-alive"] {
        forwarded.remove(name);
    }
    forwarded.set("Connection", "close");
    // The rest of the body may still be on its way; the head's read took
    // what had arrived.
    let leftover = reader.buffer().to_vec();

    let mut upstream = match connect("127.0.0.1", local::PORT) {
        Ok(upstream) => upstream,
        Err(error) => {
            stream.write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nconnection: close\r\ncontent-length: 0\r\n\r\n",
            )?;
            return Err(error);
        }
    };
    upstream.set_read_timeout(Some(IDLE))?;
    forwarded.write_to(&mut upstream)?;
    upstream.write_all(&leftover)?;
    upstream.flush()?;
    if shared.relayed.fetch_add(1, Ordering::Relaxed) == 0 {
        log(&format!(
            "TV web server: relaying {} {}",
            request.method, request.path
        ));
    }
    // `Connection: close`: the reply ends when the TV closes, which also
    // ends the copy from the client, as in the tunnel. `IDLE` bounds a TV
    // that never answers.
    let (mut down_from, mut down_to) = (upstream.try_clone()?, stream.try_clone()?);
    let downstream = thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let _ = io::copy(&mut down_from, &mut down_to);
            let _ = down_from.shutdown(Shutdown::Both);
            let _ = down_to.shutdown(Shutdown::Both);
        })?;
    let _ = io::copy(stream, &mut upstream);
    let _ = stream.shutdown(Shutdown::Both);
    let _ = upstream.shutdown(Shutdown::Both);
    let _ = downstream.join();
    Ok(())
}
