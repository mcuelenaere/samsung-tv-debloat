//! Custom Home: intercepts the remote's Home key (`XF86Home`, code 63) via
//! `tv-input` to open the suite's dock instead of Samsung's Home, and mirrors
//! what Samsung's Home knows (its app row and its sources) for the dock.
#![cfg(target_os = "linux")]

use serde_json::json;
use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tv_input::{Router, DOCK_APP};
use tv_tizen::was;
use tv_tweak::{log, Status, Tweak};

/// The manager, `org.tvauth.ui`'s main app.
const SUITE_APP: &str = "org.tvauth.ui";
/// Samsung Home's row and source caches. Only Home's own SMACK label may read
/// them, so while Custom Home is on they are mirrored for the dock as
/// `/run/tv-suite/home-row` and `home-sources`.
const HOME_DATA: &str = "/opt/usr/home/owner/apps_rw/com.samsung.tv.home.media/data";
const MIRRORS: &[&str] = &["/run/tv-suite/home-row", "/run/tv-suite/home-sources"];
const SHARED_LABEL: &str = "User::App::Shared";
static MIRROR_LOCK: Mutex<()> = Mutex::new(());
/// How long the thread waits after its watch failed.
const RETRY: Duration = Duration::from_secs(60);

pub struct CustomHome {
    /// The switch, for the mirror thread.
    mirroring: Arc<AtomicBool>,
    /// Shared evdev/uinput router that intercepts `XF86Home`.
    router: Router,
    /// Whether the Home key is currently routed to the dock.
    active: bool,
    /// Firmware's current `operation/main` app (for status / migration).
    home: String,
}

impl Tweak for CustomHome {
    fn id(&self) -> &'static str {
        "custom_home"
    }

    fn reconcile(&mut self, on: bool) -> Vec<String> {
        let mut errors = Vec::new();
        self.mirroring.store(on, Ordering::Relaxed);
        if let Err(error) = mirror_home(on) {
            errors.push(format!("mirror Home's caches: {error}"));
        }
        if let Err(error) = repair_suite_row() {
            errors.push(format!("TV suite's webappservice row: {error}"));
        }
        // Migrate away from older builds that pointed `.appsvc.db`'s
        // `operation/main` at `org.tvauth.home`: evdev interception now owns
        // the Home key, so keep the firmware's DB at its stock default.
        let home = reset_legacy_home_app(&mut errors);
        let active = if on {
            if tv_tizen::pkgdb::installed(DOCK_APP) {
                true
            } else {
                errors.push(format!("{DOCK_APP} is not installed"));
                false
            }
        } else {
            false
        };
        self.router.set_home_dock(active);
        if active != self.active {
            log(if active {
                "Home key opens org.tvauth.home (evdev)"
            } else {
                "Home key opens Samsung Home"
            });
        }
        self.active = active;
        self.home = home;
        errors
    }

    fn switched(&mut self, on: bool) -> &'static str {
        if on {
            "Custom Home is on; press Home for the dock."
        } else {
            "Custom Home is off; the Home key opens Samsung's Home."
        }
    }

    fn status(&self, _on: bool) -> Status {
        let opens = if self.active {
            "Dock"
        } else {
            match self.home.as_str() {
                "com.samsung.tv.csfs" | "" => "Samsung",
                other => other,
            }
        };
        let router_status = self.router.status();
        Status {
            section: "Home",
            title: "Custom Home",
            subtitle: "The Home key opens the dock over what is playing: apps, Up for inputs, \
                       Down for Settings"
                .into(),
            update: None,
            tile: Some((opens.into(), "Home key")),
            hidden: false,
            details: json!({
                "home": if self.active { DOCK_APP } else { self.home.as_str() },
                "mode": "evdev",
                "grabbed": router_status.grabbed,
            }),
        }
    }
}

impl CustomHome {
    /// Starts watching Samsung Home's caches and the suite's own row.
    pub fn start(router: Router) -> Self {
        let mirroring = Arc::new(AtomicBool::new(false));
        let watching = mirroring.clone();
        thread::spawn(move || mirror_changes(&watching));
        Self {
            mirroring,
            router,
            active: false,
            home: String::new(),
        }
    }
}

/// If a previous version pointed `operation/main` at `org.tvauth.home`, reset
/// it to Samsung's default so `.appsvc.db` stays stock and fail-open.
fn reset_legacy_home_app(errors: &mut Vec<String>) -> String {
    let current = match tv_tizen::app::home_app() {
        Ok(current) => current,
        Err(error) => {
            errors.push(format!("Home app: {error}"));
            return String::new();
        }
    };
    if current != DOCK_APP {
        return current;
    }
    match tv_tizen::app::reset_home_app().and_then(|()| tv_tizen::app::home_app()) {
        Ok(now) => {
            log(&format!("reset legacy operation/main home target to {now}"));
            now
        }
        Err(error) => {
            errors.push(format!("reset legacy Home app: {error}"));
            current
        }
    }
}

/// webappservice gives a multi-app TPK's row (Home's tile, and the target of
/// every launch of the package's id) to an app of its own choosing; for
/// `org.tvauth.ui` that is the hidden dock, which made the manager both
/// invisible in Samsung's Home and unlaunchable. Points it back at the
/// manager. It also marks the app as needing a network, and Samsung's launcher
/// then refuses to start it without one; the manager works offline, so clears
/// that too. Returns whether it changed anything.
fn repair_suite_row() -> Result<bool, String> {
    let wrong = tv_tizen::pkgdb::query_text(
        was::DATABASE,
        "SELECT id FROM widgetinfo WHERE id = ?1 AND \
         (tizen_id != ?1 OR is_hidden != 0 OR is_network != 0)",
        &[SUITE_APP],
    )?;
    if wrong.is_empty() {
        return Ok(false);
    }
    was::write(
        "UPDATE widgetinfo SET tizen_id = ?1, is_hidden = 0, is_network = 0 WHERE id = ?1",
        &[SUITE_APP],
    )?;
    log("repaired TV suite's webappservice row");
    Ok(true)
}

/// Copies Samsung Home's caches to [`MIRRORS`] (readable by every app label),
/// or removes the copies when `on` is false.
fn mirror_home(on: bool) -> io::Result<()> {
    let _guard = MIRROR_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if !on {
        for mirror in MIRRORS {
            let _ = fs::remove_file(mirror);
        }
        return Ok(());
    }
    // Home writes `.appLayerCache.1` and `.2` in turn; the newer is current.
    let row = [".appLayerCache.1", ".appLayerCache.2"]
        .iter()
        .map(|name| format!("{HOME_DATA}/{name}"))
        .filter_map(|path| Some((fs::metadata(&path).ok()?.modified().ok()?, path)))
        .max()
        .map(|(_, path)| path);
    let sources = format!("{HOME_DATA}/.sourceCache");
    for (from, to) in [row.as_deref(), Some(sources.as_str())]
        .into_iter()
        .zip(MIRRORS)
    {
        let Some(from) = from else { continue };
        let bytes = fs::read(from)?;
        if fs::read(to).is_ok_and(|current| current == bytes) {
            continue;
        }
        let temporary = format!("{to}.tmp");
        fs::write(&temporary, &bytes)?;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o644))?;
        let path = CString::new(temporary.as_str()).unwrap();
        unsafe {
            libc::setxattr(
                path.as_ptr(),
                c"security.SMACK64".as_ptr(),
                SHARED_LABEL.as_ptr().cast(),
                SHARED_LABEL.len(),
                0,
            )
        };
        fs::rename(&temporary, to)?;
    }
    Ok(())
}

/// Thread: mirror again whenever Home rewrites a cache, and repair the
/// suite's webappservice row whenever webappservice writes (an install of
/// the suite rewrites it).
fn mirror_changes(on: &AtomicBool) {
    let mut watch = match tv_tizen::watch::Watch::new(&[HOME_DATA, "/opt/dbspace"]) {
        Ok(watch) => Some(watch),
        Err(error) => {
            log(&format!("watch: {error}; checking once a minute only"));
            None
        }
    };
    let wanted = |name: &str| {
        name.starts_with(".appLayerCache.")
            || name == ".sourceCache"
            || name.starts_with(".webappservice.db")
    };
    loop {
        match watch.as_mut() {
            Some(watch) => {
                if let Err(error) = watch.wait(wanted, Duration::from_millis(300)) {
                    log(&format!("watch: {error}"));
                    thread::sleep(RETRY);
                }
            }
            None => thread::sleep(RETRY),
        }
        if let Err(error) = repair_suite_row() {
            log(&format!("TV suite's webappservice row: {error}"));
        }
        if on.load(Ordering::Relaxed) {
            if let Err(error) = mirror_home(true) {
                log(&format!("mirror Home's caches: {error}"));
            }
        }
    }
}
