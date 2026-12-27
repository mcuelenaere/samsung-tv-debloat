//! What a tweak is to tv-patchd, which runs them: something with one switch
//! that changes how an app or the TV behaves. Each lives in a crate of its
//! own under `tweaks/`; tv-patchd only names them in its list.

mod switches;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub use switches::Switches;

/// Root-only folder for what tweaks keep, made before they start.
pub const STATE: &str = "/opt/tv-suite/var/patchd";
const LOG: &str = "/run/tv-suite/patchd.log";
const MAX_LOG_BYTES: u64 = 256 * 1024;

pub trait Tweak {
    /// Its key in `patchd.json`: never change one that was released.
    fn id(&self) -> &'static str;

    /// Bring the TV in line with `on`; returns what went wrong. Runs at
    /// start, after every change and once a minute, so it does nothing when
    /// all is well. Off puts everything back.
    fn reconcile(&mut self, on: bool) -> Vec<String>;

    /// The user flipped the switch and [`Self::reconcile`] ran. Returns what
    /// to tell them.
    fn switched(&mut self, on: bool) -> &'static str;

    fn status(&self, on: bool) -> Status;

    /// Fetch the newest release of what it uses, if that is a thing; returns
    /// what to tell the user.
    fn update(&mut self) -> Option<Result<String, String>> {
        None
    }
}

/// How the TV suite app shows a tweak on its Tweaks page.
#[derive(Debug, Default, Serialize)]
pub struct Status {
    /// The heading it goes under; tweaks can share one.
    pub section: &'static str,
    pub title: &'static str,
    pub subtitle: String,
    /// The line under its Update button; `None` = no button.
    pub update: Option<String>,
    /// A tile at the top of the page: value, then what it is.
    pub tile: Option<(String, &'static str)>,
    /// Not shown: the app it changes is not on this TV.
    pub hidden: bool,
    /// For `tv-patchd status` only.
    pub details: Value,
}

pub fn log(message: &str) {
    log_to(LOG, message);
}

/// Adds a line to the log at `path`, which starts anew past 256 KiB.
pub fn log_to(path: &str, message: &str) {
    let path = Path::new(path);
    if fs::metadata(path).is_ok_and(|metadata| metadata.len() > MAX_LOG_BYTES) {
        let _ = fs::rename(path, path.with_extension("log.1"));
    }
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
    {
        // One write, so that threads cannot mix their lines.
        let _ = file.write_all(format!("{} {message}\n", unix_now()).as_bytes());
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Runs `command`; its stderr when it fails.
pub fn run(command: &mut Command) -> Result<(), String> {
    let output = command.output().map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
}

pub fn save_json(path: &str, value: &impl Serialize) -> io::Result<()> {
    let temporary = format!("{path}.tmp");
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    fs::write(&temporary, bytes)?;
    fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
    fs::rename(temporary, path)
}

pub fn load_json<T: for<'de> Deserialize<'de> + Default>(path: &str) -> T {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}
