use crate::cobalt;
use crate::proxy::{self, Shared};
use crate::row::{self, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tv_mitm::http::Script;
use tv_tizen::{tls, was};
use tv_tweak::{load_json, log, save_json, Status, Tweak, STATE};

const SCRIPT_INFO: &str = "/opt/tv-suite/var/patchd/script.json";
const LEAF_CERT: &str = "/opt/tv-suite/var/patchd/leaf.crt";
const LEAF_KEY: &str = "/opt/tv-suite/var/patchd/leaf.key";
const COBALT_APP: &str = "com.samsung.tv.cobalt-yt";
const APP_LAUNCHER: &str = "/usr/bin/app_launcher";
/// The TV's owner user, the one apps run as.
const OWNER_UID: &str = "5001";
/// Restarts in a row that still leave YouTube unpatched before tv-patchd
/// leaves it alone until it closes, so a launch that keeps failing cannot
/// loop.
const RELAUNCH_MAX: usize = 2;
/// How long the old YouTube gets to exit: `app_launcher -s` is refused while
/// it is still stopping.
const STOP_WAIT: Duration = Duration::from_secs(5);
/// Tries of `app_launcher -s`, a second apart.
const START_TRIES: usize = 3;
/// Certificates and the content copy are rechecked this often.
const SETUP_EVERY: Duration = Duration::from_secs(6 * 3600);

/// The release pinned by this build (the one Vetro's plugin pins).
const PINNED_VERSION: &str = "1.15.2";
const PINNED_SHA256: &str = "7a092351e0e348507ef9c97da8833d5f6717de628517f5299053b3c2073f1d69";
const REGISTRY_LATEST: &str = "https://registry.npmjs.org/@foxreis/tizentube/latest";
const MAX_SCRIPT: usize = 3 << 20;

fn script_url(version: &str) -> String {
    format!("https://cdn.jsdelivr.net/npm/@foxreis/tizentube@{version}/dist/userScript.js")
}

fn script_file(version: &str) -> String {
    format!("{STATE}/tizentube-{version}.js")
}

/// Makes the CA (root-only key), the www.youtube.com certificate, and the
/// copy of Cobalt's content folder that trusts the CA. Prints `ready` or
/// `nocobalt`. The share folder is world-writable, so the copy is made in a
/// fresh directory (`mkdir` fails on anything planted there) and moved with
/// `mv -T`.
const SETUP: &str = r#"set -e
umask 022
D=/opt/tv-suite/var/patchd
C=/opt/usr/home/owner/share/tvs
SRC=/usr/apps/com.samsung.tv.cobalt/content/app/cobalt/content
LIB=/usr/apps/com.samsung.tv.cobalt/content/app/cobalt/lib/libcobalt.so
[ -d "$SRC/ssl/certs" ] || { echo nocobalt; exit 0; }
mkdir -p "$D"; chmod 700 "$D"; cd "$D"
if [ ! -f ca.key ] || ! openssl x509 -in ca.crt -noout -checkend 2592000 >/dev/null 2>&1; then
  rm -f ca.key ca.crt ca.srl leaf.key leaf.crt leaf.csr content.stamp
  printf '%s\n' '[req]' 'distinguished_name=dn' 'x509_extensions=v3' 'prompt=no' '[dn]' 'CN=tv-suite YouTube CA' '[v3]' 'basicConstraints=critical,CA:TRUE' 'keyUsage=critical,keyCertSign,cRLSign' 'subjectKeyIdentifier=hash' > ca.cnf
  openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.crt -days 3650 -sha256 -config ca.cnf >/dev/null 2>&1
fi
if [ ! -f leaf.crt ] || ! openssl x509 -in leaf.crt -noout -checkend 2592000 >/dev/null 2>&1 || ! openssl verify -CAfile ca.crt leaf.crt >/dev/null 2>&1; then
  openssl req -new -newkey rsa:2048 -nodes -keyout leaf.key -subj /CN=www.youtube.com -out leaf.csr >/dev/null 2>&1
  printf '%s\n' 'subjectAltName=DNS:www.youtube.com,DNS:youtube.com' 'basicConstraints=CA:FALSE' 'keyUsage=digitalSignature,keyEncipherment' 'extendedKeyUsage=serverAuth' > leaf.ext
  openssl x509 -req -in leaf.csr -CA ca.crt -CAkey ca.key -CAcreateserial -out leaf.crt -days 397 -sha256 -extfile leaf.ext >/dev/null 2>&1
fi
chmod 600 ca.key leaf.key
STAMP="$(stat -c %Y "$LIB" 2>/dev/null)-$(openssl x509 -in ca.crt -noout -fingerprint -sha256)"
if [ -L "$C" ] || [ ! -d "$C" ] || [ ! -O "$C" ] || [ "$(cat content.stamp 2>/dev/null)" != "$STAMP" ]; then
  rm -rf "$C.new"; mkdir "$C.new"
  cp -R "$SRC/." "$C.new/"
  cp ca.crt "$C.new/ssl/certs/$(openssl x509 -in ca.crt -noout -subject_hash).0"
  cp ca.crt "$C.new/ssl/certs/$(openssl x509 -in ca.crt -noout -subject_hash_old).0"
  rm -rf "$C"; mv -T "$C.new" "$C"
  echo "$STAMP" > content.stamp
fi
echo ready
"#;

/// The TizenTube release in use.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ScriptInfo {
    version: String,
    sha256: String,
}

impl Default for ScriptInfo {
    fn default() -> Self {
        Self {
            version: PINNED_VERSION.into(),
            sha256: PINNED_SHA256.into(),
        }
    }
}

pub struct Youtube {
    script: ScriptInfo,
    shared: Arc<Shared>,
    /// Certificates, content copy and script ready, proxy patching.
    ready: bool,
    /// What the YouTube button's row holds ([`Row::name`]), or why not.
    row: &'static str,
    setup_at: Option<Instant>,
    /// Restarts in a row of a YouTube that is still unpatched; back to 0 once
    /// a pass finds none.
    relaunched: usize,
}

impl Tweak for Youtube {
    fn id(&self) -> &'static str {
        "tizentube"
    }

    fn reconcile(&mut self, on: bool) -> Vec<String> {
        let mut errors = Vec::new();
        let before = (self.ready, self.row);
        if on {
            self.ready = self.prepare(&mut errors);
        } else {
            self.ready = false;
            *self.shared.server.write().unwrap() = None;
            self.setup_at = None;
        }
        self.row = reconcile_row(self.ready, &mut errors);
        if self.ready && self.row == Row::Ours.name() {
            // A YouTube that started before the row was patched keeps
            // Samsung's flags until it is closed. One pass, one `/proc` scan;
            // a Cobalt that already has our flags is never touched.
            self.relaunch_unpatched(&mut errors);
        }
        if !on {
            remove_content(&mut errors);
        }
        if before != (self.ready, self.row) {
            log(&format!("YouTube: ready={} row={}", self.ready, self.row));
        }
        errors
    }

    fn switched(&mut self, on: bool) -> &'static str {
        // A running YouTube keeps its old flags until it restarts.
        let _ = Command::new(APP_LAUNCHER).args(["-t", COBALT_APP]).output();
        if on {
            "TizenTube is on. Open YouTube to use it."
        } else {
            "TizenTube is off; YouTube is back to normal."
        }
    }

    fn status(&self, on: bool) -> Status {
        let version = &self.script.version;
        let state = if on && self.ready {
            "on; its options are in YouTube's settings"
        } else if on {
            "starting"
        } else {
            "off; Samsung's YouTube as it was"
        };
        let shared = &self.shared;
        Status {
            section: "YouTube",
            title: "TizenTube",
            subtitle: format!(
                "Ad blocking and SponsorBlock in Samsung's YouTube \u{00b7} {version} \u{00b7} {state}"
            ),
            update: Some(format!(
                "Newest release from npm (this build pins {PINNED_VERSION})"
            )),
            tile: None,
            hidden: false,
            details: json!({
                "ready": self.ready,
                "row": self.row,
                "script": self.script,
                "pinned": PINNED_VERSION,
                "proxy": {
                    "address": row::PROXY,
                    "connections": shared.connections.load(Ordering::Relaxed),
                    "tunnels": shared.tunnels.load(Ordering::Relaxed),
                    "opened": shared.opened.load(Ordering::Relaxed),
                    "pages": shared.pages.load(Ordering::Relaxed),
                    "relayed": shared.relayed.load(Ordering::Relaxed),
                },
            }),
        }
    }

    fn update(&mut self) -> Option<Result<String, String>> {
        Some(self.update_script())
    }
}

impl Youtube {
    /// Starts the proxy; YouTube itself is left alone until the first
    /// [`Tweak::reconcile`].
    pub fn start() -> io::Result<Self> {
        Ok(Self {
            script: load_json(SCRIPT_INFO),
            shared: proxy::start()?,
            ready: false,
            row: "",
            setup_at: None,
            relaunched: 0,
        })
    }

    /// Certificates, content copy, script and TLS server; whether all are
    /// ready.
    fn prepare(&mut self, errors: &mut Vec<String>) -> bool {
        if self.setup_at.is_none_or(|at| at.elapsed() >= SETUP_EVERY) {
            match Command::new("/bin/sh").args(["-c", SETUP]).output() {
                Ok(output) if output.stdout.starts_with(b"ready") => {
                    self.setup_at = Some(Instant::now());
                    *self.shared.server.write().unwrap() = None; // reload the leaf
                }
                Ok(output) if output.stdout.starts_with(b"nocobalt") => {
                    errors.push("Samsung's YouTube (Cobalt) is not installed".into());
                    return false;
                }
                Ok(output) => {
                    errors.push(format!(
                        "setup failed: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    ));
                    return false;
                }
                Err(error) => {
                    errors.push(format!("setup: {error}"));
                    return false;
                }
            }
        }
        if self.shared.server.read().unwrap().is_none() {
            match tls::Context::server(LEAF_CERT, LEAF_KEY) {
                Ok(context) => *self.shared.server.write().unwrap() = Some(Arc::new(context)),
                Err(error) => {
                    errors.push(format!("certificate: {error}"));
                    return false;
                }
            }
        }
        let loaded = self
            .shared
            .script
            .read()
            .unwrap()
            .as_ref()
            .is_some_and(|script| script.version == self.script.version);
        if !loaded {
            match ensure_script(&self.script) {
                Ok(body) => {
                    *self.shared.script.write().unwrap() = Some(Arc::new(Script {
                        version: self.script.version.clone(),
                        body,
                    }))
                }
                Err(error) => {
                    errors.push(format!("TizenTube {}: {error}", self.script.version));
                    return false;
                }
            }
        }
        true
    }

    /// Restart a YouTube that started unpatched: Samsung removes the wrapper
    /// from the app list at every boot, so the row cannot be patched for a
    /// while and a start in that window (the remote's key, voice) runs with
    /// Samsung's flags alone. The flags are built here from the manifest and
    /// Cobalt is started directly, as Vetro launches it — not through the
    /// wrapper, which is the app that is missing at boot.
    ///
    /// Runs in the pass itself, so two restarts cannot overlap. After
    /// [`RELAUNCH_MAX`] restarts in a row that still leave YouTube unpatched,
    /// it is left alone until a pass finds none. Only while `tizentube` is
    /// on, the proxy is ready and the row is patched (the caller checks that).
    fn relaunch_unpatched(&mut self, errors: &mut Vec<String>) {
        let Some(pid) = unpatched_cobalt() else {
            self.relaunched = 0;
            return;
        };
        if self.relaunched >= RELAUNCH_MAX {
            if self.relaunched == RELAUNCH_MAX {
                self.relaunched += 1; // logged once
                log(&format!(
                    "YouTube runs unpatched (pid {pid}) after {RELAUNCH_MAX} restarts; \
                     leaving it until it closes"
                ));
            }
            return;
        }
        let value = fs::read_to_string(row::MANIFEST)
            .ok()
            .and_then(|xml| row::manifest_userdata(&xml))
            .and_then(|stock| row::patched(&stock));
        let Some(value) = value else {
            errors.push("restart YouTube: the manifest has no usable value".into());
            return;
        };
        log(&format!(
            "YouTube runs unpatched (pid {pid}); restarting it"
        ));
        self.relaunched += 1;
        let _ = Command::new(APP_LAUNCHER)
            .args(["-t", COBALT_APP, "-u", OWNER_UID])
            .output();
        // `-s` is refused while the old YouTube is still stopping, and a
        // Cobalt that `-t` does not end (another app's) must not get a second
        // one next to it.
        let deadline = Instant::now() + STOP_WAIT;
        while Path::new(&format!("/proc/{pid}")).exists() {
            if Instant::now() >= deadline {
                errors.push(format!(
                    "restart YouTube: pid {pid} still runs {}s after closing it",
                    STOP_WAIT.as_secs()
                ));
                return;
            }
            thread::sleep(Duration::from_millis(200));
        }
        let mut failure = String::new();
        for _ in 0..START_TRIES {
            // The value starts with a space: without it `app_launcher` reads
            // `--base_url` as one of its own options (Vetro's launch).
            match Command::new(APP_LAUNCHER)
                .args(["-s", COBALT_APP, "-u", OWNER_UID, "USERDATA"])
                .arg(format!(" {value}"))
                .output()
            {
                Ok(output) if output.status.success() => return,
                Ok(output) => failure = String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                Err(error) => failure = error.to_string(),
            }
            thread::sleep(Duration::from_secs(1));
        }
        errors.push(format!("restart YouTube: {failure}"));
    }

    /// Install the latest TizenTube release from npm.
    fn update_script(&mut self) -> Result<String, String> {
        let latest: Value =
            serde_json::from_slice(&tv_tizen::http::get(REGISTRY_LATEST, 1 << 20, 30)?)
                .map_err(|error| format!("npm registry: {error}"))?;
        let version = latest["version"].as_str().unwrap_or_default().to_owned();
        if version.is_empty()
            || version.len() > 32
            || !version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        {
            return Err(format!("unexpected version {version:?}"));
        }
        if version == self.script.version {
            return Ok(format!("TizenTube {version} is the latest release."));
        }
        // ponytail: trust on download (TLS to jsdelivr); npm only publishes a
        // hash of the package tarball, not of this file.
        let body = tv_tizen::http::get(&script_url(&version), MAX_SCRIPT, 60)?;
        let info = ScriptInfo {
            version: version.clone(),
            sha256: sha256_hex(&body),
        };
        fs::write(script_file(&version), &body).map_err(|error| error.to_string())?;
        save_json(SCRIPT_INFO, &info).map_err(|error| error.to_string())?;
        let old = std::mem::replace(&mut self.script, info);
        if old.version != version {
            let _ = fs::remove_file(script_file(&old.version));
        }
        log(&format!("TizenTube {} -> {version}", old.version));
        Ok(format!(
            "TizenTube updated to {version}. Restart YouTube to use it."
        ))
    }
}

/// Point Samsung's YouTube button at the proxy when `on`, at Samsung's
/// own flags otherwise. Only our value, Samsung's, or Samsung's with
/// another proxy (Vetro's leftover) are ever replaced.
fn reconcile_row(on: bool, errors: &mut Vec<String>) -> &'static str {
    let Some(stock) = fs::read_to_string(row::MANIFEST)
        .ok()
        .and_then(|xml| row::manifest_userdata(&xml))
    else {
        return "no-manifest";
    };
    let current = match tv_tizen::pkgdb::query_text(was::DATABASE, row::SELECT, &[row::WRAPPER]) {
        Ok(rows) if rows.len() == 1 => rows.into_iter().next().unwrap(),
        Ok(rows) if rows.is_empty() => return "absent",
        Ok(_) => return "duplicate",
        Err(error) => {
            errors.push(format!("read row: {error}"));
            return "error";
        }
    };
    let state = row::classify(&current, &stock);
    let target = match (on, state) {
        (true, Row::Stock | Row::OtherProxy) => row::patched(&stock),
        (false, Row::Ours) => Some(stock.clone()),
        _ => None,
    };
    let Some(target) = target else {
        if on && state == Row::Stock {
            errors.push("YouTube's flags leave no room for the proxy".into());
        }
        return state.name();
    };
    match write_row(&current, &target) {
        Ok(()) => {
            log(&format!("YouTube flags: {target}"));
            row::classify(&target, &stock).name()
        }
        Err(error) => {
            errors.push(format!("write row: {error}"));
            state.name()
        }
    }
}

fn sha256_hex(body: &[u8]) -> String {
    Sha256::digest(body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The script's bytes, downloaded once and checked against its SHA-256 on
/// every load.
fn ensure_script(info: &ScriptInfo) -> Result<Vec<u8>, String> {
    let path = script_file(&info.version);
    let matches = |body: &[u8]| sha256_hex(body) == info.sha256;
    if let Ok(body) = fs::read(&path) {
        if matches(&body) {
            return Ok(body);
        }
    }
    let body = tv_tizen::http::get(&script_url(&info.version), MAX_SCRIPT, 60)?;
    if !matches(&body) {
        return Err("downloaded file does not match its SHA-256; not used".into());
    }
    fs::write(&path, &body).map_err(|error| error.to_string())?;
    Ok(body)
}

/// The first Cobalt launcher that started without our flags, if any. One
/// `/proc` scan per pass; `cmdline` is NUL-separated, and readable because
/// the daemon is root. A process that exits between the listing and the read
/// has no command line, which is routine.
fn unpatched_cobalt() -> Option<u32> {
    for entry in fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(cmdline) = fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        if cobalt::unpatched(&cmdline) {
            return Some(pid);
        }
    }
    None
}

/// Compare-and-swap the YouTube row.
fn write_row(from: &str, to: &str) -> Result<(), String> {
    match was::write(row::UPDATE, &[to, row::WRAPPER, from])? {
        1 => Ok(()),
        _ => Err("the row changed while it was being written".into()),
    }
}

/// Our copy of Cobalt's content folder, once nothing points at it.
fn remove_content(errors: &mut Vec<String>) {
    match fs::symlink_metadata(row::CONTENT) {
        Ok(metadata) if metadata.is_dir() && metadata.uid() == 0 => {
            match fs::remove_dir_all(row::CONTENT) {
                Ok(()) => log("content copy removed"),
                Err(error) => errors.push(format!("remove {}: {error}", row::CONTENT)),
            }
        }
        _ => {}
    }
}
