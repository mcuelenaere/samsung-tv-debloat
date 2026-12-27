use crate::dns;
use crate::http::{self, Script, Site};
use std::fs;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tv_tizen::tls;
use tv_tweak::log;

const CA_BUNDLE: &str = "/etc/ssl/ca-bundle.pem";
const MAX_CONNECTIONS: usize = 256;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a connection may be silent.
pub const IDLE: Duration = Duration::from_secs(300);
/// How long a looked-up address is used.
const ADDRESSES_FOR: Duration = Duration::from_secs(300);

/// TLS towards the real sites, checked against the TV's CA bundle.
pub fn client() -> io::Result<tls::Context> {
    tls::Context::client(CA_BUNDLE).map_err(io::Error::other)
}

/// Accepts on `address` for good, one thread per connection; `connections`
/// counts the open ones.
pub fn serve(
    address: &str,
    connections: Arc<AtomicUsize>,
    handle: impl Fn(TcpStream) -> io::Result<()> + Send + Sync + 'static,
) {
    let listener = loop {
        match TcpListener::bind(address) {
            Ok(listener) => break listener,
            Err(error) => {
                log(&format!("proxy bind {address}: {error}"));
                thread::sleep(Duration::from_secs(5));
            }
        }
    };
    log(&format!("proxy listening on {address}"));
    let handle = Arc::new(handle);
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if connections.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            continue; // dropped
        }
        connections.fetch_add(1, Ordering::Relaxed);
        let (open, handle) = (connections.clone(), handle.clone());
        let spawned = thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || {
                let _ = handle(stream);
                open.fetch_sub(1, Ordering::Relaxed);
            });
        if spawned.is_err() {
            connections.fetch_sub(1, Ordering::Relaxed);
            log("proxy: cannot start a thread");
        }
    }
}

pub fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    connect_any((host, port).to_socket_addrs()?)
}

fn connect_any(addresses: impl Iterator<Item = SocketAddr>) -> io::Result<TcpStream> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for address in addresses {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(last)
}

/// A site whose name points here ([`crate::redirect`]): found by asking the
/// name servers instead of `/etc/hosts`.
pub struct Redirected {
    host: &'static str,
    addresses: Mutex<Option<(Instant, Vec<Ipv4Addr>)>>,
}

impl Redirected {
    pub const fn new(host: &'static str) -> Self {
        Self {
            host,
            addresses: Mutex::new(None),
        }
    }

    /// Connects to the real site's port 443.
    pub fn connect(&self) -> io::Result<TcpStream> {
        connect_any(self.addresses()?.into_iter().map(|ip| (ip, 443).into()))
    }

    /// An old answer when the name servers give none.
    fn addresses(&self) -> io::Result<Vec<Ipv4Addr>> {
        let mut cached = self.addresses.lock().unwrap();
        if let Some((at, addresses)) = &*cached {
            if at.elapsed() < ADDRESSES_FOR {
                return Ok(addresses.clone());
            }
        }
        let servers = dns::servers(&fs::read_to_string("/etc/resolv.conf")?);
        match (dns::lookup(&servers, self.host), &*cached) {
            (Ok(addresses), _) => {
                *cached = Some((Instant::now(), addresses.clone()));
                Ok(addresses)
            }
            (Err(_), Some((_, addresses))) => Ok(addresses.clone()),
            (Err(error), None) => Err(error),
        }
    }
}

/// `client`'s TLS to the real `host` over `socket`.
pub fn secure(client: &tls::Context, socket: TcpStream, host: &str) -> io::Result<tls::Stream> {
    socket.set_read_timeout(Some(IDLE))?;
    client.connect(socket, host).map_err(io::Error::other)
}

/// Our TLS (`server`) towards the app on `stream`, the real `host` behind it
/// (`open`, see [`secure`]), and `script` added in between; `on_page` runs for
/// each page that got it.
pub fn relay(
    site: &Site,
    host: &str,
    server: &tls::Context,
    stream: TcpStream,
    open: impl FnMut() -> io::Result<tls::Stream>,
    script: &Script,
    on_page: impl FnMut(),
) -> io::Result<()> {
    let app = server.accept(stream).map_err(io::Error::other)?;
    let result = http::relay(site, app, open, Some(script), on_page);
    if let Err(error) = &result {
        // An app hanging up mid-response is routine.
        if !matches!(
            error.kind(),
            io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
        ) {
            log(&format!("{host} relay: {error}"));
        }
    }
    result
}
