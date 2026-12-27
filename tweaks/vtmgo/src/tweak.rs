use crate::is_html_path;
use serde_json::json;
use std::fs;
use std::io;
use std::net::TcpStream;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant};
use tv_mitm::http::{Script, Site};
use tv_mitm::proxy::{self, Redirected, IDLE};
use tv_mitm::redirect;
use tv_mitm::trust::Trust;
use tv_tizen::{pkgdb, tls};
use tv_tweak::{log, run, Status, Tweak};

const APP: &str = "P32gyYud3Y.VTMGO";
const HOST: &str = "samsung.vtmgo.be";
/// Our samsung.vtmgo.be; an app's https goes to port 443.
const ADDRESS: &str = "127.0.0.2";
const LISTEN: &str = "127.0.0.2:443";
const CERT: &str = "/opt/tv-suite/var/patchd/vtmgo.crt";
const KEY: &str = "/opt/tv-suite/var/patchd/vtmgo.key";
const CA: &str = "/opt/tv-suite/var/patchd/vtmgo-ca.der";
/// The certificate is rechecked this often.
const SETUP_EVERY: Duration = Duration::from_secs(6 * 3600);

const SITE: Site = Site {
    script_path: "/tv-suite/vtmgo.js",
    is_page: is_html_path,
    first: true,
    csp: None,
};

/// Makes samsung.vtmgo.be's certificate and the CA that signs it. Every web
/// app trusts that CA, so it is constrained to this one name and its key is
/// deleted once it has signed: nothing can be issued from it afterwards.
const SETUP: &str = r#"set -e
umask 077
cd /opt/tv-suite/var/patchd
trap 'rm -f vtmgo-ca.key vtmgo-ca.srl vtmgo.csr vtmgo.cnf' EXIT
if [ ! -s vtmgo.key ] || [ ! -s vtmgo-ca.der ] || ! openssl x509 -in vtmgo.crt -noout -checkend 2592000 >/dev/null 2>&1; then
  rm -f vtmgo.crt vtmgo.key vtmgo-ca.der
  printf '%s\n' '[req]' 'distinguished_name=dn' 'prompt=no' '[dn]' 'CN=tv-suite VTM GO CA' \
    '[ca]' 'basicConstraints=critical,CA:TRUE,pathlen:0' 'keyUsage=critical,keyCertSign' 'subjectKeyIdentifier=hash' \
    'nameConstraints=critical,permitted;DNS:samsung.vtmgo.be' \
    '[leaf]' 'subjectAltName=DNS:samsung.vtmgo.be' 'basicConstraints=CA:FALSE' \
    'keyUsage=digitalSignature,keyEncipherment' 'extendedKeyUsage=serverAuth' > vtmgo.cnf
  openssl req -x509 -newkey rsa:2048 -nodes -keyout vtmgo-ca.key -out vtmgo-ca.crt -days 397 -sha256 -config vtmgo.cnf -extensions ca
  openssl req -new -newkey rsa:2048 -nodes -keyout vtmgo.key -subj /CN=samsung.vtmgo.be -out vtmgo.csr -config vtmgo.cnf
  openssl x509 -req -in vtmgo.csr -CA vtmgo-ca.crt -CAkey vtmgo-ca.key -CAcreateserial -out vtmgo.crt -days 397 -sha256 -extfile vtmgo.cnf -extensions leaf
  openssl x509 -in vtmgo-ca.crt -outform DER -out vtmgo-ca.der
  rm -f vtmgo-ca.crt
fi
"#;

/// What the listener's threads read.
struct Shared {
    /// Our samsung.vtmgo.be certificate; `None` = hang up.
    server: RwLock<Option<Arc<tls::Context>>>,
    client: tls::Context,
    script: Script,
    real: Redirected,
    connections: Arc<AtomicUsize>,
    pages: AtomicUsize,
}

pub struct VtmGo {
    shared: Arc<Shared>,
    trust: Trust,
    setup_at: Option<Instant>,
    /// `on`, `off`, `absent` (not installed), `waiting` (for tv-blockd) or
    /// `error`.
    state: &'static str,
}

impl Tweak for VtmGo {
    fn id(&self) -> &'static str {
        "vtmgo"
    }

    /// The redirect is the last thing to appear and the first to go: with it
    /// in place, VTM GO only opens if everything else works.
    fn reconcile(&mut self, on: bool) -> Vec<String> {
        let installed = pkgdb::installed(APP);
        let result = if on && installed {
            self.start_redirect()
        } else {
            let state = if installed { "off" } else { "absent" };
            self.stop_redirect().map(|()| state)
        };
        let (state, errors) = match result {
            Ok("waiting") => (
                "waiting",
                vec!["VTM GO: tv-blockd has not redirected it yet".into()],
            ),
            Ok(state) => (state, Vec::new()),
            Err(error) => ("error", vec![format!("VTM GO: {error}")]),
        };
        if state != self.state {
            log(&format!("VTM GO: {state}"));
        }
        self.state = state;
        errors
    }

    fn switched(&mut self, on: bool) -> &'static str {
        // A running VTM GO keeps the page it has.
        let _ = Command::new("/usr/bin/app_launcher")
            .args(["-t", APP, "-u", "5001"])
            .output();
        if on {
            "VTM GO now skips ads. Open it to use it."
        } else {
            "VTM GO is back to normal."
        }
    }

    fn status(&self, on: bool) -> Status {
        let state = match (on, self.state) {
            (false, _) => "off",
            (true, "on") => "on",
            (true, _) => "on, but not working yet",
        };
        Status {
            section: "VTM GO",
            title: "Skip ads",
            subtitle: format!(
                "No ad breaks or pause ads in the VTM GO app, except on live TV \u{00b7} {state}"
            ),
            update: None,
            tile: None,
            hidden: self.state == "absent",
            details: json!({
                "state": self.state,
                "address": LISTEN,
                "connections": self.shared.connections.load(Ordering::Relaxed),
                "pages": self.shared.pages.load(Ordering::Relaxed),
            }),
        }
    }
}

impl VtmGo {
    /// Starts the listener, which hangs up until there is a certificate.
    pub fn start() -> io::Result<Self> {
        let shared = Arc::new(Shared {
            server: RwLock::new(None),
            client: proxy::client()?,
            script: Script {
                // Never cached, so nothing depends on it.
                version: env!("CARGO_PKG_VERSION").into(),
                body: include_bytes!("vtmgo.js").to_vec(),
            },
            real: Redirected::new(HOST),
            connections: Arc::default(),
            pages: AtomicUsize::new(0),
        });
        let served = shared.clone();
        thread::spawn(move || {
            proxy::serve(LISTEN, served.connections.clone(), move |stream| {
                handle(&served, stream)
            })
        });
        Ok(Self {
            shared,
            trust: Trust::new("tv-suite VTM GO CA"),
            setup_at: None,
            state: "",
        })
    }

    /// `on` or `waiting`.
    fn start_redirect(&mut self) -> Result<&'static str, String> {
        let redirected = self.prepare().and_then(|()| {
            redirect::add(ADDRESS, HOST).map_err(|error| format!("redirect: {error}"))
        });
        match redirected {
            Ok(true) => Ok("on"),
            Ok(false) => Ok("waiting"),
            Err(error) => {
                let _ = redirect::withdraw(ADDRESS, HOST);
                Err(error)
            }
        }
    }

    /// Certificate, trust and TLS server.
    fn prepare(&mut self) -> Result<(), String> {
        let fresh = self.setup_at.is_none_or(|at| at.elapsed() >= SETUP_EVERY);
        if fresh {
            run(Command::new("/bin/sh").args(["-c", SETUP]))?;
        }
        self.trust.add(CA, fresh)?;
        if fresh {
            let server = tls::Context::server(CERT, KEY)?;
            *self.shared.server.write().unwrap() = Some(Arc::new(server));
            self.setup_at = Some(Instant::now());
        }
        Ok(())
    }

    /// Undo [`Self::prepare`] and the redirect; nothing to do when they were
    /// never made.
    fn stop_redirect(&mut self) -> Result<(), String> {
        if !redirect::remove(ADDRESS, HOST).map_err(|error| format!("redirect: {error}"))? {
            // Keep answering: VTM GO still comes here.
            return Err("tv-blockd has not removed its redirect yet".into());
        }
        if Path::new(CA).exists() {
            self.trust.remove()?;
            for path in [CERT, KEY, CA] {
                let _ = fs::remove_file(path);
            }
        }
        *self.shared.server.write().unwrap() = None;
        self.setup_at = None;
        Ok(())
    }
}

/// One connection of VTM GO's to samsung.vtmgo.be.
fn handle(shared: &Shared, stream: TcpStream) -> io::Result<()> {
    let Some(server) = shared.server.read().unwrap().clone() else {
        return Ok(());
    };
    stream.set_read_timeout(Some(IDLE))?;
    proxy::relay(
        &SITE,
        HOST,
        &server,
        stream,
        || proxy::secure(&shared.client, shared.real.connect()?, HOST),
        &shared.script,
        || {
            shared.pages.fetch_add(1, Ordering::Relaxed);
            log("VTM GO page: ad skipping added");
        },
    )
}
