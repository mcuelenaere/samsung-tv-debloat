use crate::http::{self, Script, Site};
use std::io;
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tv_tizen::tls;
use tv_tweak::log;

const CA_BUNDLE: &str = "/etc/ssl/ca-bundle.pem";
const MAX_CONNECTIONS: usize = 256;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a connection may be silent.
pub const IDLE: Duration = Duration::from_secs(300);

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
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for address in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(last)
}

/// Our TLS (`server`) towards the app on `stream`, the real `host` behind it
/// (`client`), and `script` added in between; `on_page` runs for each page
/// that got it.
pub fn relay(
    site: &Site,
    host: &str,
    server: &tls::Context,
    client: &tls::Context,
    stream: TcpStream,
    script: &Script,
    on_page: impl FnMut(),
) -> io::Result<()> {
    let app = server.accept(stream).map_err(io::Error::other)?;
    let result = http::relay(
        site,
        app,
        || {
            let socket = connect(host, 443)?;
            socket.set_read_timeout(Some(IDLE))?;
            client.connect(socket, host).map_err(io::Error::other)
        },
        Some(script),
        on_page,
    );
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
