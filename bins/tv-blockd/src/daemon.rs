use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::io::{self, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tv_blockd::policy::{self, Config, HOSTS_MARKER, HOST_GROUPS};
use tv_blockd::record::{Changes, Freed};
use tv_blockd::sysinfo;
use tv_blockd::update;

const CONFIG: &str = "/opt/tv-suite/etc/blockd.json";
const LIST_CACHE: &str = "/opt/tv-suite/var/lists";
const CHANGES: &str = "/opt/tv-suite/var/changes.json";
const RUN_DIR: &str = "/run/tv-suite";
const HOSTS_FILE: &str = "/run/tv-suite/hosts";
/// Names tv-patchd answers itself; it writes this file, and systemd removes it
/// when tv-patchd stops.
const HOSTS_REDIRECT: &str = "/run/tv-suite/hosts.redirect";
const HOSTS_ORIGINAL: &str = "/run/tv-suite/hosts.original";
const SOCKET: &str = "/run/tv-suite/blockd.sock";
const LOG: &str = "/run/tv-suite/blockd.log";
const MAX_LOG_BYTES: u64 = 256 * 1024;

const TICK: Duration = Duration::from_secs(60);
const LIST_REFRESH: Duration = Duration::from_secs(24 * 3600);
const MAX_LIST_BYTES: usize = 16 << 20;

const UI_LABEL: &str = "User::Pkg::org.tvauth.ui";
const UI_UID: u32 = 5001;
const USERS_GID: u32 = 100;

/// webappservice (YouTube, Prime Video, Apple TV, ...) and pvodservice
/// (Netflix) skip their boot and power-on preloads while this is "false".
/// Samsung's app-list sync writes it back about a minute after boot and
/// webappservice picks its preload list in the same instant, so pinning the
/// value is not enough: its buxton write privilege is set to one no app
/// holds (`LOCK_PRIVILEGE`; root still writes). A reboot resets the privilege
/// but not the value, so tv-blockd sets it again when it starts.
const PRELOAD_KEY: &str = "db/was/preload_by_country";
const LOCK_PRIVILEGE: &str = "http://tizen.org/privilege/internal/tvsuite.locked";
/// How often the redirects file is looked at.
const REDIRECT_TICK: Duration = Duration::from_secs(2);
/// How often preloaded apps are looked for. Reading every process's label
/// takes about 14 ms on tv-bureau.
const SCAN_TICK: Duration = Duration::from_secs(5);
/// (package, app) that those two preload on tv-living (2026-11-29). Closed
/// when `app_preload` is switched on, and whenever one is preloaded anyway
/// and sits in the background without having been on screen.
const PRELOADED: &[(&str, &str)] = &[
    ("com.samsung.tv.cobalt", "com.samsung.tv.cobalt-yt"),
    ("org.tizen.netflix-app", "org.tizen.netflix-app"),
    ("org.tizen.primevideo", "org.tizen.primevideo"),
    ("com.samsung.tv.aria-video", "com.samsung.tv.aria-video"),
];
/// The argv entry of an app launched with `launch_mode=backgroundAtStartup`
/// (an encoded bundle entry, identical for every app).
const BACKGROUND_AT_STARTUP: &[u8] = b"UwAAAAEEAAAvAAAAaHR0cDovL3NhbXN1bmcuY29tL2FwcGNvbnRyb2wvZGF0YS9sYXVuY2hfbW9kZQAUAAAAYmFja2dyb3VuZEF0U3RhcnR1cAA=";
/// `/usr/bin/launch_root_app.sh` starts `get_root_app`'s answer in the
/// background at every boot: `db/appfw/home_appid` (Samsung Home), or
/// nothing ("NULL") while this is 0. Root writes it; nothing on the TV
/// wrote it back over a reboot (tested 2026-11-29). `home_preload` keeps it at 0.
const ROOT_COLD_BOOT_KEY: &str = "db/appfw/is_root_cold_boot";
/// Samsung Home and its pages (package = app id). The pages start at boot
/// even without Home (art-app starts the Art page, a root helper the
/// sidebar; Home also starts the Media page). `home_preload`
/// closes them once none has been on screen for `HOME_GRACE`; nothing
/// starts them again until Home is opened, which starts its pages too.
const HOME_APPS: &[&str] = &[
    "com.samsung.tv.csfs",
    "com.samsung.tv.home.sidebar",
    "com.samsung.tv.home.media",
    "com.samsung.tv.home.art",
];
const HOME_GRACE: Duration = Duration::from_secs(60);
/// Samsung services an option stops, for as long as it is on: their units
/// are runtime-masked (gone at the next boot) and stopped, their processes
/// killed and their apps closed. Switching the option off unmasks the units
/// and starts the ones it stopped. Units and apps that do not exist on a TV
/// are harmless: the lists cover several models.
struct Services {
    /// The option in [`Config`] and the key in the report.
    key: &'static str,
    units: &'static [&'static str],
    processes: &'static [&'static str],
    /// Closed when the option is switched on (and once after each start of
    /// tv-blockd); they are not restarted, their services start them again.
    apps: &'static [&'static str],
    /// `ConditionPathExists=!` files under /tmp (gone at reboot) that keep
    /// units from starting.
    brakes: &'static [&'static str],
}

const SERVICES: &[Services] = &[
    Services {
        // The firmware update stack (`update::UNITS`); the vconf switches
        // and the tmpfs markers the lock also holds are in
        // `reconcile_update_vconf` / `reconcile_update_lock`. `otn_lock` was
        // a vconf-only option before, and masking its units through this
        // table is what makes every unit reversible: off unmasks them and
        // starts what was stopped. Samsung's preview updater runs as an
        // amd-launched app rather than through its unit (tv-living,
        // 2026-11-29), so it is closed here as well.
        key: "otn_lock",
        units: update::UNITS,
        processes: &[],
        apps: &["com.samsung.tv.preview-updater"],
        brakes: &[],
    },
    Services {
        key: "telemetry",
        units: &[
            "canalysis.service",
            "canalysis-service.service",
            "adagent-service.service",
            "dlog_logger.service",
            "ep-agent.service",
            "faultmgr.service",
            "smart_deadlock.service",
            "trace_manager.service",
            "pisa-service.service",
            "pisa-service.path",
            "vision-data-recognition-service.service",
            "elt-daemon.service",
            "emergency-log-transmitter.service",
            "contents-recognition-service.service",
            "contents-ui-detector-service.service",
            "mirroring-recognition-manager.service",
            "kpi-logging.service",
            "devicetracker.service",
            // Hardware early-warning and KPI events; other programs only
            // write its `db/sp-kpi/*` counters, nothing calls it.
            "org.tizen.tv.sp-kpi.service",
            // Collects dumps and logs and uploads them; abnormal_user_behavior
            // (Requires= it) records "unusual use" sessions for it.
            "abnormal_user_behavior.service",
            "issue_report_agent.service",
            // Viewing history (SmartDB.db), its agent (Adaptive Volume and
            // picture-mode learning, idle with AI features off) and
            // activity guessing (presence/segment modes from DLF data).
            // Their bus names have no D-Bus activation file, so callers
            // (CloudServerAgent, sp-kpi, Home's ContextAware binding) get
            // ServiceUnknown at once (tested on tv-living, 2026-11-30).
            "com.samsung.tv.context-aware-service.service",
            "com.samsung.tv.context-aware-agent.service",
            "com.samsung.tv.activity-inference-service.service",
            // Starts the menu detector ACR uses (contents-ui-detector, above)
            // and, on request, ai-cc-position-service (moves subtitles away
            // from on-screen text).
            "screen-analysis-service-manager.service",
            // Starts the promotions app at boot (`app_launcher -s`).
            "org.tizen.dseal.service",
            // DLF (`org.tizen.tv.logger`, `org.tizen.tv.dataservice`): the
            // event-log hub behind libCLogger, which deviced, screend, the
            // players and ~100 more link, and tvs-ht
            // (`com.samsung.ht.IControl`), Samsung's diagnostic dump
            // service, which starts hitcomp. Their names are D-Bus
            // activatable: systemd's generated `.busname` units hold them
            // and queue calls for the service, so with only the service
            // masked every call waits out the 25 s D-Bus timeout. With the
            // `.busname` units stopped too, callers get ServiceUnknown in
            // ~25 ms (tested on tv-living, 2026-11-30).
            "data-service.service",
            "org.tizen.tv.logger.busname",
            "org.tizen.tv.dataservice.busname",
            "tvs-ht.service",
            "com.samsung.ht.IControl.busname",
        ],
        processes: &["EdgeScraper", "contents-ott-detector"],
        // Promotions (broadcast RCT links, streaming-trial offers) and the
        // dlog recorder tvs-ht starts; amd restarts neither.
        apps: &["org.tizen.dseal", "com.samsung.hitcomp"],
        brakes: &["/tmp/eltlaunch.cond"],
    },
    Services {
        key: "airplay",
        units: &[
            "com.samsung.tv.airplay-service.service",
            "com.samsung.tv.airplay-service.path",
            "com.samsung.tv.airplay-service-2.service",
            "com.samsung.tv.airplay-service-2.path",
        ],
        processes: &[],
        apps: &["com.samsung.tv.airplay-app", "com.samsung.tv.airplay-app-2"],
        brakes: &[],
    },
    Services {
        key: "multiview_preload",
        units: &["com.samsung.tv.multiscreen.service"],
        processes: &[],
        apps: &["com.samsung.tv.multiscreen"],
        brakes: &[],
    },
];

/// Permanent options: service apps that amd restarts, disabled in pkgmgr's
/// database with `pkgcmd -D --global`. That outlives a reboot and tv-blockd,
/// so `Changes::disabled` records each app tv-blockd disabled; switching the
/// option off enables exactly those and runs `start`. Apps missing on a TV
/// are skipped.
struct Disable {
    key: &'static str,
    apps: &'static [&'static str],
    /// Closed once after the disable (nothing starts them again).
    close: &'static [&'static str],
    /// Commands that start the apps again after they are enabled, the way
    /// the TV starts them at boot.
    start: &'static [&'static [&'static str]],
}

const APP_LAUNCHER: &str = "/usr/bin/app_launcher";

const DISABLES: &[Disable] = &[
    Disable {
        // hbbtv-service relaunches the HbbTV app at boot and on source changes.
        key: "disable_hbbtv",
        apps: &["org.tizen.hbbtv-service"],
        close: &["org.tizen.hbbtv"],
        start: &[&[APP_LAUNCHER, "-s", "org.tizen.hbbtv-service"]],
    },
    Disable {
        // cis (ACRInfoCollector, CheckProgramChangeOfTuner) and its API app
        // are amd on-boot, auto-restart service apps; the API's clients are
        // DLF's broadcast collector, sp-acs and the web apps' contentsinfo
        // plugin, which then get no programme info.
        key: "disable_acr",
        apps: &[
            "com.samsung.tv.acr",
            "com.samsung.tv.cis",
            "com.samsung.tv.cis-api-service-app",
        ],
        close: &[],
        start: &[
            &[APP_LAUNCHER, "-s", "com.samsung.tv.acr"],
            &[APP_LAUNCHER, "-s", "com.samsung.tv.cis"],
            &[APP_LAUNCHER, "-s", "com.samsung.tv.cis-api-service-app"],
        ],
    },
    Disable {
        key: "disable_ads",
        apps: &["com.samsung.tv.targeted-ad-service"],
        close: &[],
        start: &[&[APP_LAUNCHER, "-s", "com.samsung.tv.targeted-ad-service"]],
    },
    Disable {
        // Closing these does not hold: amd restarts the auto-restart ones,
        // starts the on-boot ones at every boot, and tvctx-manager relaunches
        // voice-app the moment it stops ("voice-app.recovery" in
        // /etc/tvctx-manager/appctx-config.json). A disabled app is refused
        // by amd, whoever asks. Text to speech (Voice Guide) stays.
        key: "disable_voice",
        apps: &[
            "org.tizen.voice-app",
            "org.tizen.voice-client",
            "com.samsung.tv.vif",
            "org.tizen.multi-assistant-service",
            "com.samsung.tv.bixbycapsuleviewer",
            "com.samsung.tv.bixby-prov",
            "com.samsung.tv.farfieldvoice",
            "com.samsung.tv.ondevice-voice",
            "com.samsung.tv.action-planner-service",
        ],
        close: &[],
        // The on-boot ones, then voice-app's preload and the far-field
        // service through their units (whose conditions skip TVs without a
        // far-field microphone). voice-client and the Bixby viewer are
        // started on demand.
        start: &[
            &[APP_LAUNCHER, "-s", "com.samsung.tv.vif"],
            &[APP_LAUNCHER, "-s", "org.tizen.multi-assistant-service"],
            &[APP_LAUNCHER, "-s", "com.samsung.tv.action-planner-service"],
            &[APP_LAUNCHER, "-s", "com.samsung.tv.bixby-prov"],
            &[APP_LAUNCHER, "-s", "com.samsung.tv.ondevice-voice"],
            &[
                "/usr/bin/systemctl",
                "restart",
                "--no-block",
                "org.tizen.voice-app.service",
                "com.samsung.tv.farfieldvoice.service",
            ],
        ],
    },
];

const PKGMGR_DB: &str = "/opt/dbspace/.pkgmgr_parser.db";

/// Mali's load over its last 20 ms DVFS window; one read is mostly 0.
const GPU_USAGE: &str = "/sys/class/misc/mali0/device/dvfs_usage";
/// Sum and count of GPU readings since the last `system` call, and until
/// when (unix seconds) the sampler runs: only while the System tab asks.
static GPU_SUM: AtomicU64 = AtomicU64::new(0);
static GPU_COUNT: AtomicU64 = AtomicU64::new(0);
static GPU_UNTIL: AtomicU64 = AtomicU64::new(0);

/// The NPU's cores (Trinity `triv2` devices) and what each request has run
/// on them, or `None` without one.
fn npu_requests() -> Option<(usize, BTreeMap<String, u64>)> {
    let mut cores = 0;
    let mut requests = BTreeMap::new();
    for entry in fs::read_dir("/sys/bus/platform/drivers/triv2")
        .ok()?
        .flatten()
    {
        let Ok(text) = fs::read_to_string(entry.path().join("stat/app_status_kernel")) else {
            continue;
        };
        cores += 1;
        let core = entry.file_name().to_string_lossy().into_owned();
        for (key, us) in sysinfo::npu_requests(&text) {
            requests.insert(format!("{core}/{key}"), us);
        }
    }
    (cores > 0).then_some((cores, requests))
}

fn gpu_sampler() {
    loop {
        if unix_now() > GPU_UNTIL.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        if let Some(value) = fs::read_to_string(GPU_USAGE)
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
        {
            GPU_SUM.fetch_add(value, Ordering::Relaxed);
            GPU_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Brake files older builds made under /opt, where they outlived a reboot;
/// removed once (`Changes::created` records which were tv-blockd's).
const PERSISTENT_PREFIX: &str = "/opt/";

fn log(message: &str) {
    let path = Path::new(LOG);
    if fs::metadata(path).is_ok_and(|metadata| metadata.len() > MAX_LOG_BYTES) {
        let _ = fs::rename(path, path.with_extension("log.1"));
    }
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
    {
        let _ = writeln!(file, "{} {message}", unix_now());
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// The last reconcile pass, for `status`.
#[derive(Debug, Default, Serialize)]
struct Report {
    at: u64,
    blocked_hosts: usize,
    hosts_applied: bool,
    namespaces: usize,
    namespaces_mounted: usize,
    /// Namespaces without `/run/tv-suite/hosts` or `/etc/hosts` to mount on.
    namespaces_skipped: usize,
    namespaces_failed: usize,
    otn_autoupdate: Option<i32>,
    preload_by_country: Option<String>,
    /// The update lock (`otn_lock`) beyond the menu value.
    update: UpdateReport,
    telemetry_active: Vec<String>,
    /// Running units of every service option, on or off.
    services: BTreeMap<String, Vec<String>>,
    /// Disabled apps of every permanent option, on or off.
    disabled: BTreeMap<String, Vec<String>>,
    /// Permanent options none of whose apps this TV has.
    missing: Vec<String>,
    lists: Vec<ListReport>,
    errors: Vec<String>,
}

/// The firmware update lock as the last pass found it.
#[derive(Debug, Default, Serialize)]
struct UpdateReport {
    /// Every unit of the lock is runtime-masked, so none of them can start
    /// until the next boot (masks live in `/run`).
    units_locked: bool,
    /// The vconf switches the lock holds (`update::switches()`), with
    /// their current values; `null` for one this TV cannot read.
    vconf: BTreeMap<String, Option<i32>>,
    /// The menu value and every extra switch that could be read are 0.
    vconf_locked: bool,
    /// Samsung's tmpfs update markers (`update::MARKERS`) removed this pass.
    markers_removed: usize,
}

#[derive(Debug, Clone, Serialize)]
struct ListReport {
    url: String,
    hosts: usize,
    fetched_at: u64,
    error: Option<String>,
}

/// The change record, migrated and with the `stopped` units of a previous
/// boot dropped (a reboot already restarted them, and dropped the runtime
/// masks).
fn load_changes() -> Changes {
    let mut changes: Changes = fs::read(CHANGES)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let boot_id = fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .unwrap_or_default()
        .trim()
        .to_owned();
    if changes.boot_id != boot_id {
        changes.stopped.clear();
        changes.boot_id = boot_id;
    }
    if changes.migrate() {
        save_changes(&changes);
    }
    changes
}

fn save_changes(changes: &Changes) {
    if let Err(error) = save_json(CHANGES, changes) {
        log(&format!("{CHANGES}: {error}"));
    }
}

struct Daemon {
    config: Config,
    report: Report,
    changes: Changes,
    written_hosts: Option<String>,
    /// [`HOSTS_REDIRECT`] as last applied.
    redirects: String,
    /// Service options whose units this process has masked (and whose apps
    /// it has closed).
    masked: std::collections::BTreeSet<&'static str>,
    /// Service options restored since they were last switched off.
    restored: std::collections::BTreeSet<&'static str>,
    list_fetched: BTreeMap<String, Instant>,
    /// Namespaces already reported as failing, so each is logged once.
    reported_failures: std::collections::BTreeSet<String>,
    /// The System tab's previous reading, for rates.
    sampled: Option<Sample>,
    /// Preloaded app processes seen on screen (or already running when the
    /// watch began): never closed.
    shown: std::collections::BTreeSet<i32>,
    watching: bool,
    /// When Samsung Home (or a page) was last on screen, started or closed.
    home_seen: Option<Instant>,
    /// Home's processes at the last look, to notice new ones.
    home_pids: std::collections::BTreeSet<i32>,
}

pub fn main() {
    if let Err(error) = run() {
        // Client commands report to stderr; only the daemon's own failure
        // belongs in its log.
        if std::env::args().len() == 1 {
            log(&format!("fatal: {error}"));
        }
        eprintln!("tv-blockd: {error}");
        std::process::exit(1);
    }
}

fn run() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => {}
        ["status"] => return client(json!({"method": "status"})),
        ["undo"] => return client(json!({"method": "undo"})),
        ["system"] => return client(json!({"method": "system"})),
        ["unit", unit] => return client(json!({"method": "unit", "unit": unit})),
        ["set", config] => {
            let config: Value = serde_json::from_str(config)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            return client(json!({"method": "set", "config": config}));
        }
        _ => {
            println!(
                "usage: tv-blockd            run the daemon\n\
                 \x20      tv-blockd status     print config and last reconcile\n\
                 \x20      tv-blockd set JSON   replace the whole config\n\
                 \x20      tv-blockd undo       switch everything off and restore what it changed\n\
                 \x20      tv-blockd system     print the System tab's snapshot\n\
                 \x20      tv-blockd unit NAME  print one service's details\n\
                 config: {CONFIG}; control socket: {SOCKET}"
            );
            return Ok(());
        }
    }
    fs::create_dir_all(RUN_DIR)?;
    fs::create_dir_all(Path::new(CONFIG).parent().unwrap())?;
    fs::create_dir_all(LIST_CACHE)?;
    let config = match fs::read(CONFIG) {
        Ok(bytes) => serde_json::from_slice::<Config>(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let config = Config::default();
            save_json(CONFIG, &config)?;
            config
        }
        Err(error) => return Err(error),
    };
    if let Err(error) = config.validate() {
        log(&format!("config invalid ({error}); using defaults"));
    }
    let mut daemon = Daemon {
        config: if config.validate().is_ok() {
            config
        } else {
            Config::default()
        },
        report: Report::default(),
        changes: load_changes(),
        written_hosts: None,
        redirects: String::new(),
        masked: Default::default(),
        restored: Default::default(),
        list_fetched: BTreeMap::new(),
        reported_failures: std::collections::BTreeSet::new(),
        sampled: None,
        shown: Default::default(),
        watching: false,
        home_seen: None,
        home_pids: Default::default(),
    };

    let _ = fs::remove_file(SOCKET);
    let listener = UnixListener::bind(SOCKET)?;
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o660))?;
    let path = CString::new(SOCKET).unwrap();
    unsafe { libc::chown(path.as_ptr(), 0, USERS_GID) };
    log("started");
    if Path::new(GPU_USAGE).exists() {
        std::thread::spawn(gpu_sampler);
    }

    daemon.reconcile();
    let mut next = Instant::now() + TICK;
    let mut next_scan = Instant::now();
    loop {
        if Instant::now() >= next_scan {
            if daemon.config.app_preload {
                daemon.close_preloads();
            } else {
                daemon.watching = false;
            }
            if daemon.config.home_preload {
                daemon.close_home();
            }
            next_scan = Instant::now() + SCAN_TICK;
        }
        let timeout = next
            .min(next_scan)
            .saturating_duration_since(Instant::now())
            .min(REDIRECT_TICK);
        if wait_readable(&listener, timeout) {
            if let Ok((stream, _)) = listener.accept() {
                if let Err(error) = daemon.serve(stream) {
                    log(&format!("client: {error}"));
                }
            }
        }
        if Instant::now() >= next || read_redirects() != daemon.redirects {
            daemon.reconcile();
            next = Instant::now() + TICK;
        }
    }
}

/// Client mode: one request over the control socket, response to stdout.
fn client(request: Value) -> io::Result<()> {
    let response = tv_proto::call(SOCKET, &request)?;
    let value: Value = serde_json::from_slice(&response)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&value).unwrap_or_default()
    );
    if value["status"] == "ok" {
        Ok(())
    } else {
        Err(io::Error::other(
            value["error"].as_str().unwrap_or("failed").to_owned(),
        ))
    }
}

fn wait_readable(listener: &UnixListener, timeout: Duration) -> bool {
    let mut poll = libc::pollfd {
        fd: listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
    unsafe { libc::poll(&mut poll, 1, millis) > 0 }
}

fn save_json(path: &str, value: &impl Serialize) -> io::Result<()> {
    let temporary = format!("{path}.tmp");
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    fs::write(&temporary, bytes)?;
    fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
    fs::rename(temporary, path)
}

impl Daemon {
    fn serve(&mut self, stream: UnixStream) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let (uid, label) = tv_tizen::peer::credentials(&stream)?;
        let mut writer = stream.try_clone()?;
        if !(uid == 0 || (uid == UI_UID && label == UI_LABEL)) {
            log(&format!("refused uid={uid} label={label}"));
            return tv_proto::write_json(&mut writer, &json!({"status": "denied"}));
        }
        let line = tv_proto::read_message(&mut BufReader::new(stream), 64 * 1024)?;
        let request: Value = serde_json::from_slice(&line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let response = match request["method"].as_str() {
            Some("status") => self.status(),
            Some("system") => self.system(),
            Some("unit") => unit(request["unit"].as_str().unwrap_or_default()),
            Some("set") => match serde_json::from_value::<Config>(request["config"].clone()) {
                Ok(config) => match config.validate() {
                    Ok(()) => {
                        log(&format!("config set by uid={uid} label={label}"));
                        self.apply(config)
                    }
                    Err(error) => json!({"status": "error", "error": error}),
                },
                Err(error) => json!({"status": "error", "error": error.to_string()}),
            },
            Some("undo") => {
                log(&format!("undo by uid={uid} label={label}"));
                let config = Config {
                    hosts: false,
                    otn_lock: false,
                    telemetry: false,
                    airplay: false,
                    multiview_preload: false,
                    app_preload: false,
                    home_preload: false,
                    disable_hbbtv: false,
                    disable_acr: false,
                    disable_ads: false,
                    disable_voice: false,
                    ..self.config.clone()
                };
                self.apply(config)
            }
            _ => json!({"status": "error", "error": "unknown method"}),
        };
        tv_proto::write_json(&mut writer, &response)
    }

    fn apply(&mut self, config: Config) -> Value {
        // Only on an explicit switch-on (the manager is in front then), never
        // at a daemon restart, which could close the app being watched.
        let close_preloaded = config.app_preload && !self.config.app_preload;
        self.config = config;
        if close_preloaded {
            self.measure("app_preload");
            for (_, app) in PRELOADED {
                close_app(app);
            }
            log("app_preload: closed preloaded apps");
        }
        if let Err(error) = save_json(CONFIG, &self.config) {
            log(&format!("config save: {error}"));
        }
        self.reconcile();
        self.status()
    }

    fn status(&self) -> Value {
        let groups: Vec<Value> = HOST_GROUPS
            .iter()
            .map(|group| {
                json!({"id": group.id, "label": group.label, "evidence": group.evidence,
                       "note": group.note, "optional": group.optional, "hosts": group.hosts})
            })
            .collect();
        json!({"status": "ok", "config": self.config, "report": self.report,
               "changes": self.changes, "groups": groups})
    }

    fn reconcile(&mut self) {
        let started = Instant::now();
        let mut report = Report {
            at: unix_now(),
            ..Report::default()
        };
        let remote = self.remote_hosts(&mut report);
        self.reconcile_hosts(&remote, &mut report);
        // The update lock's vconf switches first: a restore must land before
        // its units start below (`fw-update-service` exits at once while
        // `service_onoff` is 0), and setting them to 0 first is harmless.
        self.reconcile_update_vconf(&mut report);
        self.reconcile_preload(&mut report);
        self.lock_preload(&mut report);
        self.reconcile_root_boot(&mut report);
        self.reconcile_services(&mut report);
        self.reconcile_update_lock(&mut report);
        self.reconcile_disables(&mut report);
        for error in &report.errors {
            log(error);
        }
        log(&format!(
            "reconciled blocked={} namespaces={} mounted={} skipped={} failed={} otn={:?} update_units={} update_vconf={} markers_removed={} telemetry_active={} in {} ms",
            report.blocked_hosts,
            report.namespaces,
            report.namespaces_mounted,
            report.namespaces_skipped,
            report.namespaces_failed,
            report.otn_autoupdate,
            report.update.units_locked,
            report.update.vconf_locked,
            report.update.markers_removed,
            report.telemetry_active.len(),
            started.elapsed().as_millis()
        ));
        self.report = report;
    }

    // --- hosts ---------------------------------------------------------

    fn remote_hosts(&mut self, report: &mut Report) -> Vec<String> {
        let mut hosts = Vec::new();
        for url in self.config.lists.clone() {
            let cache = Path::new(LIST_CACHE).join(format!("{:016x}.txt", fnv(&url)));
            let stale = self
                .list_fetched
                .get(&url)
                .is_none_or(|at| at.elapsed() >= LIST_REFRESH);
            let mut error = None;
            if stale {
                match tv_tizen::http::get(&url, MAX_LIST_BYTES, 60) {
                    Ok(body) => {
                        let _ = fs::write(&cache, body);
                        self.list_fetched.insert(url.clone(), Instant::now());
                    }
                    Err(failure) => error = Some(failure),
                }
            }
            let text = fs::read_to_string(&cache).unwrap_or_default();
            let parsed = policy::parse_list(&text);
            report.lists.push(ListReport {
                url: url.clone(),
                hosts: parsed.len(),
                fetched_at: fs::metadata(&cache)
                    .and_then(|metadata| metadata.modified())
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |age| age.as_secs()),
                error,
            });
            hosts.extend(parsed);
        }
        hosts
    }

    fn reconcile_hosts(&mut self, remote: &[String], report: &mut Report) {
        let namespaces = mount_namespaces();
        report.namespaces = namespaces.len();
        self.redirects = read_redirects();
        let redirects = policy::redirects(&self.redirects);
        if !self.config.hosts && redirects.is_empty() {
            if self.written_hosts.take().is_some() || any_marked(&namespaces) {
                for pid in namespaces.values() {
                    if let Err(error) = unmount_hosts_in(*pid) {
                        report.namespaces_failed += 1;
                        report.errors.push(format!("unmount in pid {pid}: {error}"));
                    }
                }
            }
            return;
        }
        let blocked = if self.config.hosts {
            self.config.blocked_hosts(remote.iter().map(String::as_str))
        } else {
            Vec::new()
        };
        report.blocked_hosts = blocked.len();
        let content = policy::hosts_file(&original_hosts(), &redirects, &blocked);
        if self.written_hosts.as_deref() != Some(content.as_str()) {
            // Rewrite in place: existing bind mounts follow the same inode.
            let written = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o644)
                .open(HOSTS_FILE)
                .and_then(|mut file| file.write_all(content.as_bytes()));
            if let Err(error) = written {
                report.errors.push(format!("write {HOSTS_FILE}: {error}"));
                return;
            }
            let _ = fs::set_permissions(HOSTS_FILE, fs::Permissions::from_mode(0o644));
            self.written_hosts = Some(content);
        }
        for ((_, namespace), pid) in &namespaces {
            match mount_hosts_in(*pid) {
                Ok(Mounted::Now) => report.namespaces_mounted += 1,
                Ok(Mounted::Already) => {}
                Ok(Mounted::NoTarget) => report.namespaces_skipped += 1,
                Err(error) => {
                    report.namespaces_failed += 1;
                    if self.reported_failures.insert(namespace.clone()) {
                        report.errors.push(format!(
                            "mount in {namespace} (pid {pid} {}): {error}",
                            fs::read_to_string(format!("/proc/{pid}/comm"))
                                .unwrap_or_default()
                                .trim()
                        ));
                    }
                }
            }
        }
        report.hosts_applied = self.config.hosts && report.namespaces_failed == 0;
    }

    // --- update lock, telemetry -----------------------------------

    /// The update lock's vconf switches: set them to 0 (recording what they
    /// were) while the lock is on, or put the recorded values back when it is
    /// off. Runs before [`Self::reconcile_services`] so that a restore lands
    /// before its units start (`fw-update-service` exits at once while
    /// `service_onoff` is 0).
    fn reconcile_update_vconf(&mut self, report: &mut Report) {
        for switch in update::switches() {
            self.reconcile_update_switch(switch, report);
        }
        report.otn_autoupdate = report
            .update
            .vconf
            .get(update::AUTOUPDATE.key)
            .copied()
            .flatten();
    }

    /// What the lock is doing beyond its vconf switches: whether every unit
    /// is runtime-masked (checked after [`Self::reconcile_services`] applied
    /// the masks in this same pass) and Samsung's tmpfs markers.
    fn reconcile_update_lock(&mut self, report: &mut Report) {
        if !self.config.otn_lock {
            return;
        }
        let read_switches_are_zero = report
            .update
            .vconf
            .values()
            .flatten()
            .all(|value| *value == 0);
        report.update.vconf_locked = report.otn_autoupdate == Some(0) && read_switches_are_zero;
        report.update.units_locked = update::UNITS.iter().all(|unit| runtime_masked(unit));
        for marker in update::MARKERS {
            match fs::remove_file(marker) {
                Ok(()) => {
                    report.update.markers_removed += 1;
                    log(&format!("update lock: removed {marker}"));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => report.errors.push(format!("remove {marker}: {error}")),
            }
        }
    }

    /// One vconf switch of the update lock: reads it, sets it to 0 while the
    /// lock is on (recording what it found) or puts the recorded value back
    /// when the lock is off. A switch this TV cannot read is left alone: the
    /// lock writes nothing it cannot see, and a recorded value stays until
    /// the switch is readable again.
    fn reconcile_update_switch(&mut self, switch: update::Switch, report: &mut Report) {
        let key = switch.key;
        let found = match get_switch(switch) {
            Ok(value) => value,
            Err(error) => {
                report.update.vconf.insert(key.to_owned(), None);
                // The menu value is what the lock is for, so failing to read
                // it is an error; an extra switch a TV lacks is not.
                if key == update::AUTOUPDATE.key {
                    report.errors.push(error);
                }
                return;
            }
        };
        report.update.vconf.insert(key.to_owned(), Some(found));
        if !self.config.otn_lock {
            self.restore_update_switch(switch, report);
        } else if found != 0 {
            if !self.changes.otn_vconf.contains_key(key) {
                self.changes.otn_vconf.insert(key.to_owned(), found);
                save_changes(&self.changes);
            }
            match set_switch(switch, 0) {
                Ok(()) => {
                    report.update.vconf.insert(key.to_owned(), Some(0));
                    log(&format!("update lock: {key} set to 0 (was {found})"));
                }
                Err(error) => report.errors.push(error),
            }
        }
    }

    /// Puts back one switch the lock set to 0. A value the lock could not
    /// read was never written, so nothing is recorded for it.
    fn restore_update_switch(&mut self, switch: update::Switch, report: &mut Report) {
        let key = switch.key;
        let Some(original) = self.changes.otn_vconf.get(key).copied() else {
            return;
        };
        match set_switch(switch, original) {
            Ok(()) => {
                report.update.vconf.insert(key.to_owned(), Some(original));
                self.changes.otn_vconf.remove(key);
                save_changes(&self.changes);
                log(&format!("update lock: {key} restored to {original}"));
            }
            Err(error) => report.errors.push(error),
        }
    }

    /// Keeps `db/was/preload_by_country` at "false" while `app_preload` is
    /// on; otherwise puts back the value tv-blockd found.
    fn reconcile_preload(&mut self, report: &mut Report) {
        if !self.config.app_preload {
            // Older versions recorded "" on Tizen 9, where vconf misread the
            // key. Samsung's sync writes its own value once the lock is off.
            let original = self.changes.preload_by_country.take();
            let Some(original) = original.filter(|value| !value.is_empty()) else {
                return;
            };
            match tv_tizen::vconf::set_str(PRELOAD_KEY, &original) {
                Ok(()) => {
                    save_changes(&self.changes);
                    log(&format!("app preload restored to {original}"));
                }
                Err(error) => {
                    self.changes.preload_by_country = Some(original);
                    report.errors.push(error);
                }
            }
            return;
        }
        match buxton_str(PRELOAD_KEY) {
            Ok(value) if value == "false" => report.preload_by_country = Some(value),
            Ok(value) => {
                if self.changes.preload_by_country.is_none() {
                    self.changes.preload_by_country = Some(value.clone());
                    save_changes(&self.changes);
                }
                match tv_tizen::vconf::set_str(PRELOAD_KEY, "false") {
                    Ok(()) => {
                        report.preload_by_country = Some("false".into());
                        log(&format!(
                            "app preload: {PRELOAD_KEY} was {value}, set to false"
                        ));
                    }
                    Err(error) => report.errors.push(error),
                }
            }
            Err(error) => report.errors.push(error),
        }
    }

    /// Locks `db/was/preload_by_country` against Samsung's writes while
    /// `app_preload` is on; otherwise puts back the privilege it found.
    fn lock_preload(&mut self, report: &mut Report) {
        let current = match write_privilege(PRELOAD_KEY) {
            Ok(current) => current,
            Err(error) => return report.errors.push(error),
        };
        let target = if self.config.app_preload {
            if current != LOCK_PRIVILEGE && self.changes.preload_write_privilege.is_none() {
                self.changes.preload_write_privilege = Some(current.clone());
                save_changes(&self.changes);
            }
            LOCK_PRIVILEGE.to_owned()
        } else {
            match self.changes.preload_write_privilege.clone() {
                Some(original) => original,
                None => return,
            }
        };
        if current != target {
            if let Err(error) = set_write_privilege(PRELOAD_KEY, &target) {
                return report.errors.push(error);
            }
            log(&format!(
                "app preload: write privilege {current} -> {target}"
            ));
        }
        if !self.config.app_preload {
            self.changes.preload_write_privilege = None;
            save_changes(&self.changes);
        }
    }

    /// Closes the `PRELOADED` apps Samsung launched in the background that
    /// are still there and were never on screen. Processes already running
    /// when the watch begins are left alone, so a daemon restart never
    /// closes an app the user opened.
    fn close_preloads(&mut self) {
        let mut live = std::collections::BTreeSet::new();
        for (pid, app) in preloaded_processes() {
            live.insert(pid);
            if !self.watching {
                self.shown.insert(pid);
                continue;
            }
            if self.shown.contains(&pid) {
                continue;
            }
            match tv_tizen::app::status(pid) {
                tv_tizen::app::STATUS_FOCUS | tv_tizen::app::STATUS_VISIBLE => {
                    self.shown.insert(pid);
                }
                tv_tizen::app::STATUS_BG => {
                    self.measure("app_preload");
                    close_app(app);
                    log(&format!("app_preload: closed preloaded {app} (pid {pid})"));
                }
                _ => {}
            }
        }
        self.shown.retain(|pid| live.contains(pid));
        self.watching = true;
    }

    /// Keeps `db/appfw/is_root_cold_boot` at 0 while `home_preload` is on;
    /// otherwise puts back the value tv-blockd found.
    fn reconcile_root_boot(&mut self, report: &mut Report) {
        if !self.config.home_preload {
            let Some(original) = self.changes.root_cold_boot.take() else {
                return;
            };
            match tv_tizen::vconf::set_int(ROOT_COLD_BOOT_KEY, original) {
                Ok(()) => {
                    save_changes(&self.changes);
                    log(&format!(
                        "home preload: {ROOT_COLD_BOOT_KEY} restored to {original}"
                    ));
                }
                Err(error) => {
                    self.changes.root_cold_boot = Some(original);
                    report.errors.push(error);
                }
            }
            return;
        }
        match tv_tizen::vconf::get_int(ROOT_COLD_BOOT_KEY) {
            Ok(0) => {}
            Ok(value) => {
                if self.changes.root_cold_boot.is_none() {
                    self.changes.root_cold_boot = Some(value);
                    save_changes(&self.changes);
                }
                match tv_tizen::vconf::set_int(ROOT_COLD_BOOT_KEY, 0) {
                    Ok(()) => log(&format!(
                        "home preload: {ROOT_COLD_BOOT_KEY} was {value}, set to 0"
                    )),
                    Err(error) => report.errors.push(error),
                }
            }
            Err(error) => report.errors.push(error),
        }
    }

    /// Closes Home and its pages once none has been on screen or started
    /// for `HOME_GRACE`. A launch counts as use: Home is not on screen yet
    /// while it starts.
    fn close_home(&mut self) {
        let running = package_processes(|package| HOME_APPS.contains(&package));
        let pids: std::collections::BTreeSet<i32> = running.iter().map(|(pid, _)| *pid).collect();
        let started = !pids.is_subset(&self.home_pids);
        self.home_pids = pids;
        let on_screen = running.iter().any(|(pid, _)| {
            matches!(
                tv_tizen::app::status(*pid),
                tv_tizen::app::STATUS_FOCUS | tv_tizen::app::STATUS_VISIBLE
            )
        });
        if started || on_screen {
            self.home_seen = Some(Instant::now());
            return;
        }
        if self.home_seen.is_some_and(|at| at.elapsed() < HOME_GRACE) {
            return;
        }
        let apps: std::collections::BTreeSet<&str> = running
            .iter()
            .map(|(_, package)| package.as_str())
            .collect();
        if apps.is_empty() {
            return;
        }
        self.measure("home_preload");
        for app in apps {
            close_app(app);
            log(&format!("home_preload: closed {app}"));
        }
        // They take a moment to exit: don't close (and measure) them twice.
        self.home_seen = Some(Instant::now());
    }

    /// Removes the brake files tv-blockd made under `prefix`, newest first;
    /// directories go only if empty.
    fn remove_created(&mut self, prefix: &str) {
        let (ours, keep): (Vec<String>, Vec<String>) = self
            .changes
            .created
            .drain(..)
            .partition(|path| path.starts_with(prefix));
        self.changes.created = keep;
        for path in ours.iter().rev() {
            let _ = fs::remove_file(path).or_else(|_| fs::remove_dir(path));
        }
        if !ours.is_empty() {
            save_changes(&self.changes);
            log(&format!(
                "removed {} brake files and directories under {prefix}",
                ours.len()
            ));
        }
    }

    /// Unmasks a service option's units and starts the ones tv-blockd
    /// stopped. Processes it killed come back at the next boot.
    fn restore_services(&mut self, services: &Services) {
        let units: Vec<String> = services.units.iter().map(|unit| unit.to_string()).collect();
        for brake in services.brakes {
            if let Some(position) = self.changes.created.iter().position(|path| path == brake) {
                let _ = fs::remove_file(brake);
                self.changes.created.remove(position);
            }
        }
        let _ = systemctl(&["unmask", "--runtime"], &units);
        let (start, keep): (Vec<String>, Vec<String>) = self
            .changes
            .stopped
            .drain(..)
            .partition(|unit| units.contains(unit));
        self.changes.stopped = keep;
        if !start.is_empty() {
            let _ = systemctl(&["start", "--no-block"], &start);
        }
        save_changes(&self.changes);
        self.masked.remove(services.key);
        log(&format!("{} restored", services.key));
    }

    fn reconcile_services(&mut self, report: &mut Report) {
        // Older builds braked telemetry with files under /opt, which outlived
        // a reboot without tv-blockd; runtime masks do the job now.
        self.remove_created(PERSISTENT_PREFIX);
        for services in SERVICES {
            let units: Vec<String> = services.units.iter().map(|unit| unit.to_string()).collect();
            if !self.config.service(services.key) {
                if self.restored.insert(services.key) {
                    self.restore_services(services);
                }
                report
                    .services
                    .insert(services.key.to_owned(), active_units(&units));
                continue;
            }
            self.restored.remove(services.key);
            for brake in services.brakes {
                if !Path::new(brake).exists() {
                    match fs::write(brake, b"") {
                        Ok(()) => {
                            self.changes.created.push(brake.to_string());
                            save_changes(&self.changes);
                        }
                        Err(error) => report.errors.push(format!("brake {brake}: {error}")),
                    }
                }
            }
            // Before closing apps: closing an app can end its unit too, and
            // the unit must still be recorded to be started again on restore.
            let active = active_units(&units);
            if self.masked.insert(services.key) {
                self.measure(services.key);
                // Runtime masks live in /run: re-applied after every boot.
                if let Err(error) = systemctl(&["mask", "--runtime"], &units) {
                    report
                        .errors
                        .push(format!("mask {}: {error}", services.key));
                }
                for app in services.apps {
                    let _ = Command::new("/usr/bin/app_launcher")
                        .args(["-t", app])
                        .output();
                }
            }
            if !active.is_empty() {
                let _ = systemctl(&["stop", "--no-block"], &active);
                for unit in &active {
                    if !self.changes.stopped.contains(unit) {
                        self.changes.stopped.push(unit.clone());
                    }
                }
                save_changes(&self.changes);
                log(&format!("{}: stopped {}", services.key, active.join(" ")));
            }
            for pid in processes_named(services.processes) {
                unsafe { libc::kill(pid, libc::SIGKILL) };
                log(&format!("{}: killed process {pid}", services.key));
            }
            report.services.insert(services.key.to_owned(), active);
        }
        report.telemetry_active = report
            .services
            .get("telemetry")
            .cloned()
            .unwrap_or_default();
    }
}

impl Daemon {
    fn reconcile_disables(&mut self, report: &mut Report) {
        let mut states = app_disabled(DISABLES.iter().flat_map(|disable| disable.apps));
        for disable in DISABLES {
            let present: Vec<&str> = disable
                .apps
                .iter()
                .copied()
                .filter(|app| states.contains_key(*app))
                .collect();
            if present.is_empty() {
                report.missing.push(disable.key.to_owned());
                continue;
            }
            let wanted = self.config.service(disable.key);
            let mut closed = false;
            let mut enabled = false;
            for app in present {
                let disabled = states[app];
                let ours = self.changes.disabled.iter().any(|known| known == app);
                if wanted && !disabled {
                    if !closed {
                        self.measure(disable.key);
                    }
                    match pkgcmd("-D", app) {
                        Ok(()) => {
                            states.insert(app.to_owned(), true);
                            self.changes.disabled.push(app.to_owned());
                            save_changes(&self.changes);
                            log(&format!("{}: disabled {app} (permanent)", disable.key));
                            closed = true;
                        }
                        Err(error) => report.errors.push(error.to_string()),
                    }
                } else if !wanted && disabled && ours {
                    match pkgcmd("-A", app) {
                        Ok(()) => {
                            states.insert(app.to_owned(), false);
                            self.changes.disabled.retain(|known| known != app);
                            save_changes(&self.changes);
                            log(&format!("{}: enabled {app}", disable.key));
                            enabled = true;
                        }
                        Err(error) => report.errors.push(error.to_string()),
                    }
                }
            }
            if enabled {
                for command in disable.start {
                    let _ = Command::new(command[0]).args(&command[1..]).output();
                }
                log(&format!("{}: started its apps again", disable.key));
            }
            if closed {
                for app in disable.apps.iter().chain(disable.close) {
                    let _ = Command::new("/usr/bin/app_launcher")
                        .args(["-t", app])
                        .output();
                }
            }
            let disabled = disable
                .apps
                .iter()
                .filter(|app| states.get(**app) == Some(&true))
                .map(|app| app.to_string())
                .collect();
            report.disabled.insert(disable.key.to_owned(), disabled);
        }
    }
}

/// One reading of the counters behind the System tab.
struct Sample {
    at: Instant,
    /// `/proc/stat`: all, then each core ([`sysinfo::cpu_times`]).
    cpu: Vec<[u64; 3]>,
    ticks: BTreeMap<i32, u64>,
    /// Sectors read and written.
    disk: (u64, u64),
    /// Pages swapped in and out.
    swap: (u64, u64),
    /// NPU (Trinity) cores, and the time each request has run on them.
    npu: Option<(usize, BTreeMap<String, u64>)>,
}

struct Process {
    pid: i32,
    comm: String,
    state: char,
    ppid: i32,
    ticks: u64,
    threads: u64,
    /// Clock ticks after boot when it started.
    started: u64,
    rss_kb: u64,
    swap_kb: u64,
    /// Its systemd service, from its cgroup.
    service: Option<String>,
    /// Its package, from a `User::Pkg::` SMACK label.
    package: Option<String>,
}

fn processes() -> Vec<Process> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<i32>().ok()?;
            let path = entry.path();
            let stat = sysinfo::process_stat(&fs::read_to_string(path.join("stat")).ok()?)?;
            let status = fs::read_to_string(path.join("status")).unwrap_or_default();
            let cgroup = fs::read_to_string(path.join("cgroup")).unwrap_or_default();
            let label = fs::read_to_string(path.join("attr/current")).unwrap_or_default();
            Some(Process {
                pid,
                comm: stat.comm,
                state: stat.state,
                ppid: stat.ppid,
                ticks: stat.ticks,
                threads: stat.threads,
                started: stat.started,
                rss_kb: sysinfo::kb(&status, "VmRSS"),
                swap_kb: sysinfo::kb(&status, "VmSwap"),
                service: sysinfo::cgroup_service(&cgroup).map(str::to_owned),
                package: label
                    .trim_end_matches(['\0', '\n'])
                    .strip_prefix("User::Pkg::")
                    .map(str::to_owned),
            })
        })
        .collect()
}

fn running_apps() -> Vec<(String, i32)> {
    Command::new("/usr/bin/app_launcher")
        .arg("-S")
        .output()
        .map(|output| sysinfo::running_apps(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_default()
}

/// What makes up an option: units, apps and process names.
struct Parts {
    key: &'static str,
    units: &'static [&'static str],
    apps: Vec<&'static str>,
    names: &'static [&'static str],
}

fn option_parts() -> Vec<Parts> {
    let services = SERVICES.iter().map(|services| Parts {
        key: services.key,
        units: services.units,
        apps: services.apps.to_vec(),
        names: services.processes,
    });
    let disables = DISABLES.iter().map(|disable| Parts {
        key: disable.key,
        units: &[],
        apps: disable.apps.iter().chain(disable.close).copied().collect(),
        names: &[],
    });
    let preload = Parts {
        key: "app_preload",
        units: &[],
        apps: PRELOADED.iter().map(|(_, app)| *app).collect(),
        names: &[],
    };
    let home = Parts {
        key: "home_preload",
        units: &[],
        apps: HOME_APPS.to_vec(),
        names: &[],
    };
    services.chain(disables).chain([preload, home]).collect()
}

/// The pids of an option: its units' cgroups, its apps, its process names.
fn option_pids(
    parts: &Parts,
    running: &[(String, i32)],
    processes: &[Process],
) -> std::collections::BTreeSet<i32> {
    let mut pids = std::collections::BTreeSet::new();
    for unit in parts.units {
        let path = format!("/sys/fs/cgroup/systemd/system.slice/{unit}/cgroup.procs");
        if let Ok(text) = fs::read_to_string(path) {
            pids.extend(
                text.lines()
                    .filter_map(|line| line.trim().parse::<i32>().ok()),
            );
        }
    }
    pids.extend(
        running
            .iter()
            .filter(|(app, _)| parts.apps.contains(&app.as_str()))
            .map(|(_, pid)| *pid),
    );
    pids.extend(
        processes
            .iter()
            .filter(|process| parts.names.contains(&process.comm.as_str()))
            .map(|process| process.pid),
    );
    pids
}

impl Daemon {
    /// Records what an option's processes use, just before they are
    /// stopped; nothing running keeps the previous record.
    fn measure(&mut self, key: &str) {
        let Some(parts) = option_parts().into_iter().find(|parts| parts.key == key) else {
            return;
        };
        let processes = processes();
        let pids = option_pids(&parts, &running_apps(), &processes);
        let mine = processes
            .iter()
            .filter(|process| pids.contains(&process.pid));
        let (rss_kb, swap_kb) = mine.fold((0, 0), |(rss, swap), process| {
            (rss + process.rss_kb, swap + process.swap_kb)
        });
        if rss_kb + swap_kb == 0 {
            return;
        }
        log(&format!(
            "{key}: {} processes used {rss_kb} kB + {swap_kb} kB swap",
            pids.len()
        ));
        self.changes.freed.insert(
            key.to_owned(),
            Freed {
                processes: pids.len(),
                rss_kb,
                swap_kb,
                at: unix_now(),
            },
        );
        save_changes(&self.changes);
    }

    /// The System tab's snapshot: CPU (each core too), memory, GPU and IO,
    /// every process with its owner (systemd service, app, `kernel` or
    /// `other`), the service units, and what each option's processes use
    /// now (or freed when stopped). Rates are since the previous call, or
    /// over half a second when that is stale.
    fn system(&mut self) -> Value {
        let take = |processes: &[Process]| {
            let read = |path: &str| fs::read_to_string(path).unwrap_or_default();
            let vmstat = read("/proc/vmstat");
            Sample {
                at: Instant::now(),
                cpu: sysinfo::cpu_times(&read("/proc/stat")),
                ticks: processes.iter().map(|p| (p.pid, p.ticks)).collect(),
                disk: sysinfo::disk_sectors(&read("/proc/diskstats")),
                swap: (
                    sysinfo::vmstat(&vmstat, "pswpin"),
                    sysinfo::vmstat(&vmstat, "pswpout"),
                ),
                npu: npu_requests(),
            }
        };
        GPU_UNTIL.store(unix_now() + 10, Ordering::Relaxed);
        let before = match self.sampled.take() {
            Some(sample) if sample.at.elapsed() < Duration::from_secs(30) => sample,
            _ => {
                let sample = take(&processes());
                std::thread::sleep(Duration::from_millis(500));
                sample
            }
        };
        let processes = processes();
        let now = take(&processes);
        let seconds = now.at.duration_since(before.at).as_secs_f64().max(0.1);
        // Busy and system shares (percent) of the whole CPU, then each core.
        let cores: Vec<(f64, f64)> = now
            .cpu
            .iter()
            .zip(&before.cpu)
            .map(|(now, was)| {
                let delta = |index: usize| now[index].saturating_sub(was[index]) as f64;
                let all = delta(0).max(1.0);
                let tenth = |value: f64| (1000.0 * value / all).round() / 10.0;
                (tenth(all - delta(1)), tenth(delta(2)))
            })
            .collect();
        let total =
            now.cpu
                .first()
                .zip(before.cpu.first())
                .map_or(1, |(now, was)| now[0].saturating_sub(was[0]).max(1)) as f64;
        let share = |process: &Process| {
            let was = before
                .ticks
                .get(&process.pid)
                .copied()
                .unwrap_or(process.ticks);
            100.0 * process.ticks.saturating_sub(was) as f64 / total
        };
        let rate = |now: u64, was: u64, kb_per_unit: f64| {
            (now.saturating_sub(was) as f64 * kb_per_unit / seconds).round()
        };
        let running = running_apps();
        let names: BTreeMap<i32, &str> = running
            .iter()
            .map(|(app, pid)| (*pid, app.as_str()))
            .collect();
        let nodes: Vec<sysinfo::Node> = processes
            .iter()
            .map(|process| sysinfo::Node {
                pid: process.pid,
                ppid: process.ppid,
                service: process.service.as_deref(),
                app: names
                    .get(&process.pid)
                    .copied()
                    .or(process.package.as_deref()),
            })
            .collect();
        let owners = sysinfo::owners(&nodes);
        // `/proc` counts in clock ticks: 250 a second on tv-living, not
        // the usual 100.
        // SAFETY: sysconf only reads a constant.
        let hertz = match unsafe { libc::sysconf(libc::_SC_CLK_TCK) } {
            ticks if ticks > 0 => ticks as u64,
            _ => 100,
        };
        let list: Vec<Value> = processes
            .iter()
            .map(|process| {
                json!({"pid": process.pid, "ppid": process.ppid,
                       "name": names.get(&process.pid).copied().unwrap_or(&process.comm),
                       "state": process.state.to_string(),
                       "threads": process.threads,
                       "cpu": (share(process) * 10.0).round() / 10.0,
                       // Seconds of CPU since it started.
                       "time": process.ticks as f64 / hertz as f64,
                       "started_s": process.started / hertz,
                       "rss_kb": process.rss_kb, "swap_kb": process.swap_kb,
                       "owner": owners.get(&process.pid)})
            })
            .collect();
        let listed = sysinfo::units(&systemctl_output(&[
            "list-units",
            "--type=service",
            "--all",
            "--plain",
            "--no-legend",
            "--no-pager",
        ]));
        // Why the failed ones failed: one `systemctl show` for just those
        // (all units at once takes seconds).
        let failed: Vec<&str> = listed
            .iter()
            .filter(|(unit, active, ..)| active == "failed" && sysinfo::unit_name_ok(unit))
            .map(|(unit, ..)| unit.as_str())
            .collect();
        let reasons: BTreeMap<String, BTreeMap<String, String>> = if failed.is_empty() {
            BTreeMap::new()
        } else {
            let mut args = vec![
                "show",
                "-p",
                "Id,Result,NRestarts,ExecMainStatus,ExecMainCode",
                "--",
            ];
            args.extend(&failed);
            sysinfo::show_properties(&systemctl_output(&args))
                .into_iter()
                .filter_map(|properties| Some((properties.get("Id")?.clone(), properties)))
                .collect()
        };
        // The units an option that is on keeps stopped.
        let stopped_by: BTreeMap<&str, &str> = SERVICES
            .iter()
            .filter(|services| self.config.service(services.key))
            .flat_map(|services| services.units.iter().map(|unit| (*unit, services.key)))
            .collect();
        let units: Vec<Value> = listed
            .iter()
            .map(|(unit, active, sub, description)| {
                let reason = |key: &str| reasons.get(unit).and_then(|reason| reason.get(key));
                json!({"unit": unit, "active": active, "sub": sub, "description": description,
                       "stopped_by": stopped_by.get(unit.as_str()),
                       "result": reason("Result"),
                       "restarts": reason("NRestarts").and_then(|value| value.parse::<u64>().ok()),
                       "exit_code": reason("ExecMainCode"),
                       "exit_status": reason("ExecMainStatus")})
            })
            .collect();
        let apps: std::collections::BTreeSet<&str> = names
            .values()
            .copied()
            .chain(
                processes
                    .iter()
                    .filter_map(|process| process.package.as_deref()),
            )
            .collect();
        let options: serde_json::Map<String, Value> = option_parts()
            .iter()
            .map(|parts| {
                let pids = option_pids(parts, &running, &processes);
                let mine: Vec<&Process> = processes
                    .iter()
                    .filter(|process| pids.contains(&process.pid))
                    .collect();
                let cpu: f64 = mine.iter().map(|process| share(process)).sum();
                (
                    parts.key.to_owned(),
                    json!({"on": self.config.service(parts.key),
                           "processes": mine.len(),
                           "cpu": (cpu * 10.0).round() / 10.0,
                           "rss_kb": mine.iter().map(|p| p.rss_kb).sum::<u64>(),
                           "swap_kb": mine.iter().map(|p| p.swap_kb).sum::<u64>(),
                           "freed": self.changes.freed.get(parts.key)}),
                )
            })
            .collect();
        let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let count = GPU_COUNT.swap(0, Ordering::Relaxed);
        let sum = GPU_SUM.swap(0, Ordering::Relaxed);
        let gpu = (count > 0).then(|| (sum as f64 / count as f64).round() as u64);
        // Percent of the NPU cores' time spent running requests.
        let npu = now.npu.as_ref().map(|(cores, requests)| {
            let was = before.npu.as_ref().map(|(_, was)| was);
            let busy: u64 = requests
                .iter()
                .map(|(key, us)| {
                    us.saturating_sub(was.and_then(|was| was.get(key)).copied().unwrap_or(0))
                })
                .sum();
            (busy as f64 / (seconds * 10_000.0 * *cores as f64))
                .min(100.0)
                .round()
        });
        let system = json!({
            "cores": fs::read_to_string("/proc/cpuinfo")
                .map(|text| text.lines().filter(|line| line.starts_with("processor")).count())
                .unwrap_or(0),
            "cpu": cores.first().map_or(0.0, |core| core.0),
            "cpu_system": cores.first().map_or(0.0, |core| core.1),
            "cpus": cores.iter().skip(1)
                .map(|(busy, system)| json!({"busy": busy, "system": system}))
                .collect::<Vec<_>>(),
            "uptime_s": fs::read_to_string("/proc/uptime").ok()
                .and_then(|text| text.split_whitespace().next()?.parse::<f64>().ok())
                .map_or(0, |seconds| seconds as u64),
            "load": fs::read_to_string("/proc/loadavg")
                .map(|text| text.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
                .unwrap_or_default(),
            "mem_total_kb": sysinfo::kb(&meminfo, "MemTotal"),
            "mem_available_kb": sysinfo::kb(&meminfo, "MemAvailable"),
            "mem_free_kb": sysinfo::kb(&meminfo, "MemFree"),
            "buffers_kb": sysinfo::kb(&meminfo, "Buffers"),
            // As htop counts cache: page cache and reclaimable slab, less
            // shared memory (which cannot be dropped).
            "cached_kb": (sysinfo::kb(&meminfo, "Cached") + sysinfo::kb(&meminfo, "SReclaimable"))
                .saturating_sub(sysinfo::kb(&meminfo, "Shmem")),
            "swap_total_kb": sysinfo::kb(&meminfo, "SwapTotal"),
            "swap_free_kb": sysinfo::kb(&meminfo, "SwapFree"),
            "gpu": gpu,
            "npu": npu,
            "disk_read_kbs": rate(now.disk.0, before.disk.0, 0.5),
            "disk_write_kbs": rate(now.disk.1, before.disk.1, 0.5),
            "swap_in_kbs": rate(now.swap.0, before.swap.0, 4.0),
            "swap_out_kbs": rate(now.swap.1, before.swap.1, 4.0),
            "processes": list,
            "units": units,
            "labels": app_labels(&apps),
            "options": options,
        });
        self.sampled = Some(now);
        json!({"status": "ok", "system": system})
    }
}

fn systemctl_output(args: &[&str]) -> String {
    Command::new("/usr/bin/systemctl")
        .args(args)
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default()
}

/// The names apps show (`app_label`, no locale) by app id, read with the
/// TV's sqlite3; ids that could break the query are left out.
fn app_labels(apps: &std::collections::BTreeSet<&str>) -> BTreeMap<String, String> {
    let list: Vec<String> = apps
        .iter()
        .filter(|app| sysinfo::app_id_ok(app))
        .map(|app| format!("'{app}'"))
        .collect();
    if list.is_empty() {
        return BTreeMap::new();
    }
    let query = format!(
        "SELECT app_id, app_label FROM package_app_localized_info \
         WHERE app_locale = 'No Locale' AND app_id IN ({})",
        list.join(",")
    );
    let Ok(output) = Command::new("/usr/bin/sqlite3")
        .args(["-readonly", PKGMGR_DB, &query])
        .output()
    else {
        return BTreeMap::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_once('|'))
        .filter(|(_, label)| !label.trim().is_empty())
        .map(|(app, label)| (app.to_owned(), label.trim().to_owned()))
        .collect()
}

/// What the System tab shows of a unit, from `systemctl show`.
const UNIT_PROPERTIES: &str = "Id,Description,LoadState,ActiveState,SubState,Result,\
NRestarts,ExecMainStatus,ExecMainCode,Restart,ExecStart,FragmentPath,UnitFileState,WantedBy,\
RequiredBy,TriggeredBy,Type";

/// TV suite's daemons and their logs.
const OWN_LOGS: &[(&str, &str)] = &[
    ("tv-blockd.service", LOG),
    ("tv-patchd.service", "/run/tv-suite/patchd.log"),
    ("tv-authd.service", "/run/tv-auth/tv-authd.log"),
    ("tv-auth-popupd.service", "/tmp/tvauth-popupd.log"),
    // Dropbear's stderr (`-E`), via `StandardError=append:` in its unit.
    ("dropbear.service", "/run/dropbear.log"),
];

/// A log file one of the unit's processes has open (Samsung's services
/// that keep one write it under /tmp or /opt/var/log).
fn open_log(unit: &str) -> Option<String> {
    let procs = fs::read_to_string(format!(
        "/sys/fs/cgroup/systemd/system.slice/{unit}/cgroup.procs"
    ))
    .ok()?;
    procs.lines().find_map(|pid| {
        fs::read_dir(format!("/proc/{}/fd", pid.trim()))
            .ok()?
            .flatten()
            .filter_map(|fd| fs::read_link(fd.path()).ok())
            .filter_map(|target| target.to_str().map(str::to_owned))
            .find(|target| sysinfo::is_log_path(target))
    })
}

/// The last `lines` lines of `path`, read from its last 64 KiB.
fn tail(path: &str, lines: usize) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(64 * 1024)))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.lines().collect();
    Some(all[all.len().saturating_sub(lines)..].join("\n"))
}

/// One service's details for the System tab: what `systemctl show` and
/// `systemctl cat` say and, for TV suite's own daemons, the end of their
/// log (Samsung's services log nowhere: journald is off and their output
/// goes to /dev/null).
fn unit(name: &str) -> Value {
    if !sysinfo::unit_name_ok(name) {
        return json!({"status": "error", "error": "not a service unit name"});
    }
    let mut properties = sysinfo::show_properties(&systemctl_output(&[
        "show",
        "-p",
        UNIT_PROPERTIES,
        "--",
        name,
    ]))
    .into_iter()
    .next()
    .unwrap_or_default();
    if let Some(argv) = properties
        .get("ExecStart")
        .and_then(|exec| sysinfo::exec_argv(exec))
        .map(str::to_owned)
    {
        properties.insert("ExecStart".into(), argv);
    }
    let mut file = systemctl_output(&["cat", "--", name]);
    if let Some((end, _)) = file.char_indices().nth(16 * 1024) {
        file.truncate(end);
    }
    let log_path = OWN_LOGS
        .iter()
        .find(|(unit, _)| *unit == name)
        .map(|(_, path)| (*path).to_owned())
        .or_else(|| open_log(name));
    let log = log_path
        .as_deref()
        .map(|path| tail(path, 30).unwrap_or_default());
    json!({"status": "ok",
           "unit": {"properties": properties, "file": file, "log": log, "log_path": log_path}})
}

/// `app_disable` of each of `apps` that pkgmgr knows, read with the TV's
/// sqlite3 (the ids are compile-time constants).
fn app_disabled<'a>(apps: impl Iterator<Item = &'a &'a str>) -> BTreeMap<String, bool> {
    let list: Vec<String> = apps.map(|app| format!("'{app}'")).collect();
    let query = format!(
        "SELECT app_id, app_disable FROM package_app_info WHERE app_id IN ({})",
        list.join(",")
    );
    let Ok(output) = Command::new("/usr/bin/sqlite3")
        .args(["-readonly", PKGMGR_DB, &query])
        .output()
    else {
        return BTreeMap::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_once('|'))
        .map(|(app, disabled)| (app.to_owned(), disabled == "true"))
        .collect()
}

/// `pkgcmd <flag> -t app -n <app> --global`, given 20 s: the package-level
/// form hangs when run as root, so a hang must not stall the daemon.
fn pkgcmd(flag: &str, app: &str) -> io::Result<()> {
    let mut child = Command::new("/usr/bin/pkgcmd")
        .args([flag, "-t", "app", "-n", app, "--global"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    for _ in 0..200 {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("pkgcmd {flag} {app}: {status}")))
            };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(io::Error::other(format!("pkgcmd {flag} {app}: timed out")))
}

fn read_redirects() -> String {
    fs::read_to_string(HOSTS_REDIRECT).unwrap_or_default()
}

/// The TV's own `/etc/hosts`, saved before the first mount.
fn original_hosts() -> String {
    if let Ok(saved) = fs::read_to_string(HOSTS_ORIGINAL) {
        return saved;
    }
    let current = fs::read_to_string("/proc/1/root/etc/hosts").unwrap_or_default();
    let original = if current.is_empty() || current.starts_with(HOSTS_MARKER) {
        "127.0.0.1 localhost\n::1 localhost\n".to_owned()
    } else {
        current
    };
    let _ = fs::write(HOSTS_ORIGINAL, &original);
    original
}

/// One pid per distinct mount namespace, PID 1's first.
fn mount_namespaces() -> BTreeMap<(bool, String), i32> {
    let mut namespaces = BTreeMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return namespaces;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<i32>().ok())
        else {
            continue;
        };
        let Ok(namespace) = fs::read_link(entry.path().join("ns/mnt")) else {
            continue;
        };
        namespaces
            .entry((pid != 1, namespace.to_string_lossy().into_owned()))
            .or_insert(pid);
    }
    // PID 1's namespace sorts first ((false, _) < (true, _)); a namespace
    // also seen with another pid keeps whichever came first, so drop
    // duplicates of PID 1's.
    let first = namespaces
        .iter()
        .find(|((other, _), _)| !other)
        .map(|((_, name), _)| name.clone());
    if let Some(first) = first {
        namespaces.retain(|(other, name), _| !*other || *name != first);
    }
    namespaces
}

fn any_marked(namespaces: &BTreeMap<(bool, String), i32>) -> bool {
    namespaces.values().any(|pid| {
        fs::read(format!("/proc/{pid}/root/etc/hosts"))
            .is_ok_and(|bytes| bytes.starts_with(HOSTS_MARKER.as_bytes()))
    })
}

enum Mounted {
    Now,
    Already,
    /// The namespace has no `/run/tv-suite/hosts` or no `/etc/hosts`.
    NoTarget,
}

/// Bind-mount `/run/tv-suite/hosts` over `/etc/hosts` in `pid`'s mount
/// namespace unless ours is already there.
///
/// A forked child does the `setns`: a multithreaded process cannot change
/// its mount namespace, and this one must stay in its own. A bind mount's
/// source has to belong to the caller's current namespace, so the source is
/// looked up by path inside the target (`/run` is the same tmpfs nearly
/// everywhere); namespaces without it are skipped.
fn mount_hosts_in(pid: i32) -> io::Result<Mounted> {
    let namespace = CString::new(format!("/proc/{pid}/ns/mnt")).unwrap();
    let source = CString::new(HOSTS_FILE).unwrap();
    let marker = HOSTS_MARKER.as_bytes();
    let code = in_child(|| unsafe {
        if !enter(&namespace) {
            return 10;
        }
        if hosts_marked(marker) {
            return 0;
        }
        if libc::access(source.as_ptr(), libc::R_OK) != 0
            || libc::access(c"/etc/hosts".as_ptr(), libc::F_OK) != 0
        {
            return 2;
        }
        if libc::mount(
            source.as_ptr(),
            c"/etc/hosts".as_ptr(),
            std::ptr::null(),
            libc::MS_BIND,
            std::ptr::null(),
        ) != 0
        {
            // Exit code 20 + errno (the errnos mount returns are small).
            return 20 + (*libc::__errno_location()).clamp(0, 200);
        }
        1
    })?;
    match code {
        0 => Ok(Mounted::Already),
        1 => Ok(Mounted::Now),
        2 => Ok(Mounted::NoTarget),
        10 => Err(io::Error::other("setns failed")),
        code => Err(io::Error::from_raw_os_error(code - 20)),
    }
}

fn unmount_hosts_in(pid: i32) -> io::Result<()> {
    let namespace = CString::new(format!("/proc/{pid}/ns/mnt")).unwrap();
    let marker = HOSTS_MARKER.as_bytes();
    let code = in_child(|| unsafe {
        if !enter(&namespace) {
            return 10;
        }
        // Propagation can stack copies; peel ours off.
        for _ in 0..4 {
            if !hosts_marked(marker) {
                return 0;
            }
            if libc::umount2(c"/etc/hosts".as_ptr(), libc::MNT_DETACH) != 0 {
                return 12;
            }
        }
        0
    })?;
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!("child exited {code}")))
    }
}

/// Run `work` in a forked child (raw syscalls only) and return its exit code.
fn in_child(work: impl FnOnce() -> i32) -> io::Result<i32> {
    match unsafe { libc::fork() } {
        -1 => Err(io::Error::last_os_error()),
        0 => unsafe { libc::_exit(work()) },
        child => {
            let mut status = 0;
            if unsafe { libc::waitpid(child, &mut status, 0) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(if libc::WIFEXITED(status) {
                libc::WEXITSTATUS(status)
            } else {
                255
            })
        }
    }
}

unsafe fn enter(namespace: &CString) -> bool {
    let fd = libc::open(namespace.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
    fd >= 0 && libc::setns(fd, libc::CLONE_NEWNS) == 0
}

unsafe fn hosts_marked(marker: &[u8]) -> bool {
    let fd = libc::open(c"/etc/hosts".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
    if fd < 0 {
        return false;
    }
    let mut buffer = [0_u8; 64];
    let read = libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len());
    libc::close(fd);
    read >= marker.len() as isize && &buffer[..marker.len()] == marker
}

fn systemctl(verb: &[&str], units: &[String]) -> io::Result<()> {
    let output = Command::new("/usr/bin/systemctl")
        .args(verb)
        .args(units)
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}

/// Reads one update switch as 0/1, in its own vconf type: the standalone
/// switch is a bool, and reading it as an int fails.
fn get_switch(switch: update::Switch) -> Result<i32, String> {
    match switch.kind {
        update::Kind::Int => tv_tizen::vconf::get_int(switch.key),
        update::Kind::Bool => tv_tizen::vconf::get_bool(switch.key).map(i32::from),
    }
}

/// Sets one update switch from 0/1, in its own vconf type.
fn set_switch(switch: update::Switch, value: i32) -> Result<(), String> {
    match switch.kind {
        update::Kind::Int => tv_tizen::vconf::set_int(switch.key, value),
        update::Kind::Bool => tv_tizen::vconf::set_bool(switch.key, value != 0),
    }
}

/// Whether systemd masks `unit` at runtime: a mask is a symlink to
/// `/dev/null` under `/run/systemd/system`, gone at the next boot.
fn runtime_masked(unit: &str) -> bool {
    fs::read_link(format!("/run/systemd/system/{unit}"))
        .is_ok_and(|target| target == Path::new("/dev/null"))
}

/// The units among `units` that are active (or activating).
fn active_units(units: &[String]) -> Vec<String> {
    let Ok(output) = Command::new("/usr/bin/systemctl")
        .arg("is-active")
        .args(units)
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .zip(units)
        .filter(|(state, _)| matches!(state.trim(), "active" | "activating" | "reloading"))
        .map(|(_, unit)| unit.clone())
        .collect()
}

fn processes_named(names: &[&str]) -> Vec<i32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<i32>().ok()?;
            let comm = fs::read_to_string(entry.path().join("comm")).ok()?;
            names.contains(&comm.trim()).then_some(pid)
        })
        .collect()
}

fn close_app(app: &str) {
    let _ = Command::new("/usr/bin/app_launcher")
        .args(["-t", app])
        .output();
}

/// (pid, package) of each app process whose package (from its SMACK label)
/// `wanted` accepts.
fn package_processes(wanted: impl Fn(&str) -> bool) -> Vec<(i32, String)> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<i32>().ok()?;
            let label = fs::read_to_string(entry.path().join("attr/current")).ok()?;
            let package = label.trim_end_matches('\0').strip_prefix("User::Pkg::")?;
            wanted(package).then(|| (pid, package.to_owned()))
        })
        .collect()
}

/// (pid, app) of each `PRELOADED` app process launched in the background
/// at startup, found by its package's SMACK label and its argv.
fn preloaded_processes() -> Vec<(i32, &'static str)> {
    package_processes(|package| PRELOADED.iter().any(|(known, _)| *known == package))
        .into_iter()
        .filter_map(|(pid, package)| {
            let (_, app) = PRELOADED.iter().find(|(known, _)| *known == package)?;
            let argv = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            argv.split(|byte| *byte == 0)
                .any(|arg| arg == BACKGROUND_AT_STARTUP)
                .then_some((pid, *app))
        })
        .collect()
}

/// A string setting. Not through `vconf_get_str`: on tv-bureau (Tizen 9) that
/// returned "" for `PRELOAD_KEY` from boot until its value really changed.
fn buxton_str(key: &str) -> Result<String, String> {
    let output = Command::new("/usr/bin/buxton2ctl")
        .args(["get", "system", key])
        .output()
        .map_err(|error| format!("buxton2ctl: {error}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    sysinfo::buxton_string(&text)
        .map(str::to_owned)
        .ok_or_else(|| format!("buxton2ctl get {key}: {}", text.trim()))
}

fn write_privilege(key: &str) -> Result<String, String> {
    let output = Command::new("/usr/bin/buxton2ctl")
        .args(["get-write-priv", "system", key])
        .output()
        .map_err(|error| format!("buxton2ctl: {error}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    sysinfo::buxton_privilege(&text)
        .map(str::to_owned)
        .ok_or_else(|| format!("buxton2ctl get-write-priv {key}: {}", text.trim()))
}

fn set_write_privilege(key: &str, privilege: &str) -> Result<(), String> {
    let output = Command::new("/usr/bin/buxton2ctl")
        .args(["set-write-priv", "system", key, privilege])
        .output()
        .map_err(|error| format!("buxton2ctl: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "buxton2ctl set-write-priv {key}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// FNV-1a, for cache file names.
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}
