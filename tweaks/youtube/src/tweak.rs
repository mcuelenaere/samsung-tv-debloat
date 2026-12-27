use crate::{cobalt, flags, is_tv_page};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use tv_mitm::http::{Script, Site};
use tv_mitm::webapp::{Patched, WebApp};
use tv_tweak::{load_json, log, save_json, Status, Tweak, STATE};

static APP: WebApp = WebApp {
    id: "tizentube",
    name: "YouTube",
    // Not the wrapper of the YouTube button: that comes and goes at boot.
    app: cobalt::APP,
    host: "www.youtube.com",
    address: "127.0.0.4",
    ca: cobalt::CA,
    also_trust: Some(cobalt::trust),
    site: Site {
        script_path: "/tv-suite/tizentube.js",
        is_page: is_tv_page,
        first: false,
        csp: Some(CSP),
    },
    script: b"", // see `load`
    title: "TizenTube",
    subtitle: "Ad blocking and SponsorBlock in Samsung's YouTube",
    switched: [
        "TizenTube is on. Open YouTube to use it; its options are in YouTube's settings.",
        "TizenTube is off; YouTube is back to normal.",
    ],
};

/// Cobalt closes a page without a CSP header, so YouTube's is replaced by
/// one that allows the injected script (as Vetro does).
const CSP: &str = "default-src * data: blob: 'unsafe-inline' 'unsafe-eval'; \
    img-src * data: blob:; media-src * data: blob:; \
    script-src * data: blob: 'unsafe-inline' 'unsafe-eval'; \
    style-src * data: blob: 'unsafe-inline'; connect-src *; font-src * data:";

const SCRIPT_INFO: &str = "/opt/tv-suite/var/patchd/script.json";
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
    /// The version that is served.
    loaded: Option<String>,
    patched: Patched,
}

impl Tweak for Youtube {
    fn id(&self) -> &'static str {
        self.patched.id()
    }

    fn reconcile(&mut self, on: bool) -> Vec<String> {
        let ready = if on { self.load() } else { Ok(()) };
        let mut errors = self.patched.reconcile(on && ready.is_ok());
        errors.extend(ready.err().map(|error| format!("YouTube: {error}")));
        errors
    }

    fn switched(&mut self, on: bool) -> &'static str {
        self.patched.switched(on)
    }

    fn status(&self, on: bool) -> Status {
        let mut status = self.patched.status(on);
        status.subtitle += &format!(" \u{00b7} {}", self.script.version);
        status.update = Some(format!(
            "Newest release from npm (this build pins {PINNED_VERSION})"
        ));
        status.details["script"] = json!(self.script);
        status.details["pinned"] = json!(PINNED_VERSION);
        status
    }

    fn update(&mut self) -> Option<Result<String, String>> {
        Some(self.update_script())
    }
}

impl Youtube {
    pub fn start() -> io::Result<Self> {
        Ok(Self {
            script: load_json(SCRIPT_INFO),
            loaded: None,
            patched: Patched::start(&APP)?,
        })
    }

    /// What has to be there before YouTube comes to us.
    fn load(&mut self) -> Result<(), String> {
        flags::reset()?;
        let version = &self.script.version;
        if self.loaded.as_ref() != Some(version) {
            let body = ensure_script(&self.script)
                .map_err(|error| format!("TizenTube {version}: {error}"))?;
            self.patched.set_script(Script {
                version: version.clone(),
                body,
            });
            self.loaded = Some(version.clone());
        }
        Ok(())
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
