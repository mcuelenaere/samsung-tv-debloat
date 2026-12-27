//! A tweak for an app that is only a page on the web: the page's name is
//! redirected to a listener of ours, which adds a script to it. A
//! [`WebApp`] says what differs per app (see the README).

use crate::http::{is_html_path, Script, Site};
use crate::proxy::{self, Redirected, IDLE};
use crate::redirect;
use crate::trust::Trust;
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
use tv_tizen::{pkgdb, tls};
use tv_tweak::{log, run, Status, Tweak, STATE};

/// The certificate is rechecked this often.
const SETUP_EVERY: Duration = Duration::from_secs(6 * 3600);

/// Has an app trust the CA in this file, or no longer (`None`). Runs on every
/// pass; while it fails there is no redirect.
pub type AlsoTrust = fn(Option<&str>) -> Result<(), String>;

/// What differs per app.
pub struct WebApp {
    /// [`Tweak::id`], also the name of its files.
    pub id: &'static str,
    pub name: &'static str,
    pub app: &'static str,
    /// Where its page is.
    pub host: &'static str,
    /// Our `host`, at port 443: a loopback address no other tweak uses.
    pub address: &'static str,
    /// CA nickname and subject.
    pub ca: &'static str,
    /// For an app that does not use the web engine's CAs.
    pub also_trust: Option<AlsoTrust>,
    pub site: Site,
    /// See also [`Patched::set_script`].
    pub script: &'static [u8],
    pub title: &'static str,
    pub subtitle: &'static str,
    /// What to tell the user after switching it on, and off.
    pub switched: [&'static str; 2],
}

/// For an app whose page takes any script.
pub const SITE: Site = Site {
    script_path: "/tv-suite/tweak.js",
    is_page: is_html_path,
    first: true,
    csp: None,
};

/// Makes the certificate of `$host` and the CA that signs it. Every web app
/// trusts that CA, so it is constrained to this one name and its key is
/// deleted once it has signed: nothing can be issued from it afterwards.
const SETUP: &str = r#"set -e
umask 077
cd "$state"
trap 'rm -f $id-ca.key $id-ca.srl $id.csr $id.cnf' EXIT
if [ ! -s $id.key ] || [ ! -s $id-ca.der ] || ! openssl x509 -in $id.crt -noout -checkend 2592000 >/dev/null 2>&1; then
  rm -f $id.crt $id.key $id-ca.der
  printf '%s\n' '[req]' 'distinguished_name=dn' 'prompt=no' '[dn]' "CN=$ca" \
    '[ca]' 'basicConstraints=critical,CA:TRUE,pathlen:0' 'keyUsage=critical,keyCertSign' 'subjectKeyIdentifier=hash' \
    "nameConstraints=critical,permitted;DNS:$host" \
    '[leaf]' "subjectAltName=DNS:$host" 'basicConstraints=CA:FALSE' \
    'keyUsage=digitalSignature,keyEncipherment' 'extendedKeyUsage=serverAuth' > $id.cnf
  openssl req -x509 -newkey rsa:2048 -nodes -keyout $id-ca.key -out $id-ca.crt -days 397 -sha256 -config $id.cnf -extensions ca
  openssl req -new -newkey rsa:2048 -nodes -keyout $id.key -subj "/CN=$host" -out $id.csr -config $id.cnf
  openssl x509 -req -in $id.csr -CA $id-ca.crt -CAkey $id-ca.key -CAcreateserial -out $id.crt -days 397 -sha256 -extfile $id.cnf -extensions leaf
  openssl x509 -in $id-ca.crt -outform DER -out $id-ca.der
  rm -f $id-ca.crt
fi
"#;

/// What the listener's threads read.
struct Shared {
    app: &'static WebApp,
    /// Our certificate of the app's host; `None` = hang up.
    server: RwLock<Option<Arc<tls::Context>>>,
    client: tls::Context,
    script: RwLock<Arc<Script>>,
    real: Redirected,
    connections: Arc<AtomicUsize>,
    pages: AtomicUsize,
}

pub struct Patched {
    app: &'static WebApp,
    shared: Arc<Shared>,
    trust: Trust,
    setup_at: Option<Instant>,
    /// `on`, `off`, `absent` (not installed), `waiting` (for tv-blockd) or
    /// `error`.
    state: &'static str,
}

impl Tweak for Patched {
    fn id(&self) -> &'static str {
        self.app.id
    }

    /// The redirect is the last thing to appear and the first to go: with it
    /// in place, the app only opens if everything else works.
    fn reconcile(&mut self, on: bool) -> Vec<String> {
        let installed = pkgdb::installed(self.app.app);
        let name = self.app.name;
        let result = if on && installed {
            self.start_redirect()
        } else {
            let state = if installed { "off" } else { "absent" };
            self.stop_redirect().map(|()| state)
        };
        let (state, errors) = match result {
            Ok("waiting") => (
                "waiting",
                vec![format!("{name}: tv-blockd has not redirected it yet")],
            ),
            Ok(state) => (state, Vec::new()),
            Err(error) => ("error", vec![format!("{name}: {error}")]),
        };
        if state != self.state {
            log(&format!("{name}: {state}"));
        }
        self.state = state;
        errors
    }

    fn switched(&mut self, on: bool) -> &'static str {
        // A running app keeps the page it has.
        let _ = Command::new("/usr/bin/app_launcher")
            .args(["-t", self.app.app, "-u", "5001"])
            .output();
        self.app.switched[usize::from(!on)]
    }

    fn status(&self, on: bool) -> Status {
        let state = match (on, self.state) {
            (false, _) => "off",
            (true, "on") => "on",
            (true, _) => "on, but not working yet",
        };
        Status {
            section: self.app.name,
            title: self.app.title,
            subtitle: format!("{} \u{00b7} {state}", self.app.subtitle),
            update: None,
            tile: None,
            hidden: self.state == "absent",
            details: json!({
                "state": self.state,
                "address": self.app.address,
                "connections": self.shared.connections.load(Ordering::Relaxed),
                "pages": self.shared.pages.load(Ordering::Relaxed),
            }),
        }
    }
}

impl Patched {
    /// Starts the listener, which hangs up until there is a certificate.
    pub fn start(app: &'static WebApp) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            app,
            server: RwLock::new(None),
            client: proxy::client()?,
            script: RwLock::new(Arc::new(Script {
                // Never cached, so nothing depends on it.
                version: env!("CARGO_PKG_VERSION").into(),
                body: app.script.to_vec(),
            })),
            real: Redirected::new(app.host),
            connections: Arc::default(),
            pages: AtomicUsize::new(0),
        });
        let served = shared.clone();
        thread::spawn(move || {
            let listen = format!("{}:443", app.address);
            proxy::serve(&listen, served.connections.clone(), move |stream| {
                handle(&served, stream)
            })
        });
        Ok(Self {
            app,
            shared,
            trust: Trust::new(app.ca),
            setup_at: None,
            state: "",
        })
    }

    /// Replaces [`WebApp::script`], for one that is not part of this build.
    pub fn set_script(&self, script: Script) {
        *self.shared.script.write().unwrap() = Arc::new(script);
    }

    fn file(&self, suffix: &str) -> String {
        format!("{STATE}/{}{suffix}", self.app.id)
    }

    /// `on` or `waiting`.
    fn start_redirect(&mut self) -> Result<&'static str, String> {
        let redirected = self.prepare().and_then(|()| {
            redirect::add(self.app.address, self.app.host)
                .map_err(|error| format!("redirect: {error}"))
        });
        match redirected {
            Ok(true) => Ok("on"),
            Ok(false) => Ok("waiting"),
            Err(error) => {
                let _ = redirect::withdraw(self.app.address, self.app.host);
                Err(error)
            }
        }
    }

    /// Certificate, trust and TLS server.
    fn prepare(&mut self) -> Result<(), String> {
        let fresh = self.setup_at.is_none_or(|at| at.elapsed() >= SETUP_EVERY);
        if fresh {
            run(Command::new("/bin/sh").args(["-c", SETUP]).envs([
                ("state", STATE),
                ("id", self.app.id),
                ("host", self.app.host),
                ("ca", self.app.ca),
            ]))?;
        }
        let ca = self.file("-ca.der");
        self.trust.add(&ca, fresh)?;
        if let Some(also_trust) = self.app.also_trust {
            also_trust(Some(&ca))?;
        }
        if fresh {
            let server = tls::Context::server(&self.file(".crt"), &self.file(".key"))?;
            *self.shared.server.write().unwrap() = Some(Arc::new(server));
            self.setup_at = Some(Instant::now());
        }
        Ok(())
    }

    /// Undo [`Self::prepare`] and the redirect; nothing to do when they were
    /// never made.
    fn stop_redirect(&mut self) -> Result<(), String> {
        if !redirect::remove(self.app.address, self.app.host)
            .map_err(|error| format!("redirect: {error}"))?
        {
            // Keep answering: the app still comes here.
            return Err("tv-blockd has not removed its redirect yet".into());
        }
        if Path::new(&self.file("-ca.der")).exists() {
            if let Some(also_trust) = self.app.also_trust {
                also_trust(None)?;
            }
            self.trust.remove()?;
            for suffix in [".crt", ".key", "-ca.der"] {
                let _ = fs::remove_file(self.file(suffix));
            }
        }
        *self.shared.server.write().unwrap() = None;
        self.setup_at = None;
        Ok(())
    }
}

/// One connection of the app's to its host.
fn handle(shared: &Shared, stream: TcpStream) -> io::Result<()> {
    let Some(server) = shared.server.read().unwrap().clone() else {
        return Ok(());
    };
    let script = shared.script.read().unwrap().clone();
    let host = shared.app.host;
    stream.set_read_timeout(Some(IDLE))?;
    proxy::relay(
        &shared.app.site,
        host,
        &server,
        stream,
        || proxy::secure(&shared.client, shared.real.connect()?, host),
        &script,
        || {
            shared.pages.fetch_add(1, Ordering::Relaxed);
            log(&format!("{host}: script added to the page"));
        },
    )
}
