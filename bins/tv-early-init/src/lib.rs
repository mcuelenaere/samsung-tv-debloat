//! Fail-open early handoff and an independent recovery watchdog.
//!
//! The handoff is deliberately limited to mask creation and exec. It never
//! contacts Samsung services, the network, vconf, or the package manager.

use std::ffi::{CString, OsString};
use std::fs;
use std::io::Write;
use std::os::raw::{c_char, c_int};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const REAL_SYSTEMD: &str = "/run/tv-suite/systemd.real";
pub const SYSTEMD_COVER: &str = "/usr/lib/systemd/systemd";
pub const POLICY: &str = "/opt/tv-suite/etc/early-policy";
pub const UNIT_DIR: &str = "/run/systemd/system";
pub const EVIDENCE: &str = "/opt/tv-suite/var/early-init.log";
pub const HANDOFF_MARKER: &str = "/run/tv-suite/early-handoff";
pub const BOOT_MARKER: &str = "/run/at-hub-boot.log";
pub const WATCHDOG_STARTED: &str = "/run/tv-suite/early-watchdog";

extern "C" {
    fn execv(path: *const c_char, argv: *const *const c_char) -> c_int;
}

#[cfg(target_os = "linux")]
extern "C" {
    fn umount2(target: *const c_char, flags: c_int) -> c_int;
    fn reboot(command: c_int) -> c_int;
    fn sync();
}

#[cfg(target_os = "linux")]
const MNT_DETACH: c_int = 2;
#[cfg(target_os = "linux")]
const RB_AUTOBOOT: c_int = 0x01234567;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Policy {
    pub masks: Vec<String>,
}

/// Parse the deliberately tiny policy language: `mask <unit>` and comments.
/// Every line is validated before any filesystem change is attempted.
pub fn parse_policy(input: &str) -> Result<Policy, String> {
    let mut policy = Policy::default();
    for (index, original) in input.lines().enumerate() {
        let line = original.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        match (words.next(), words.next(), words.next()) {
            (Some("mask"), Some(unit), None) if valid_unit(unit) => {
                if !policy.masks.iter().any(|known| known == unit) {
                    policy.masks.push(unit.to_owned());
                }
            }
            _ => return Err(format!("invalid policy line {}: {line}", index + 1)),
        }
    }
    Ok(policy)
}

fn valid_unit(unit: &str) -> bool {
    let suffix = [".service", ".timer", ".path", ".socket"];
    !unit.is_empty()
        && unit.len() < 256
        && suffix.iter().any(|suffix| unit.ends_with(suffix))
        && unit
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'@'))
}

pub fn load_policy(path: &Path) -> Result<Policy, String> {
    match fs::read_to_string(path) {
        Ok(text) => parse_policy(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Policy::default()),
        Err(error) => Err(format!("read {}: {error}", path.display())),
    }
}

pub fn apply_policy(unit_dir: &Path, policy: &Policy) -> Result<(), String> {
    fs::create_dir_all(unit_dir).map_err(|error| format!("create {unit_dir:?}: {error}"))?;

    // Preflight every destination before changing anything. A bad later entry
    // must not leave an earlier unit masked during a supposedly failed boot.
    for unit in &policy.masks {
        let destination = unit_dir.join(unit);
        match fs::symlink_metadata(&destination) {
            Ok(metadata) => {
                if !metadata.file_type().is_symlink()
                    || fs::read_link(&destination).ok().as_deref() != Some(Path::new("/dev/null"))
                {
                    return Err(format!("refusing to replace {}", destination.display()));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("inspect {}: {error}", destination.display())),
        }
    }

    let mut created = Vec::new();
    for unit in &policy.masks {
        let destination = unit_dir.join(unit);
        if destination.exists() {
            continue;
        }
        if let Err(error) = std::os::unix::fs::symlink("/dev/null", &destination) {
            for path in created.iter().rev() {
                let _ = fs::remove_file(path);
            }
            return Err(format!("mask {unit}: {error}"));
        }
        created.push(destination);
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct HandoffConfig {
    pub real: PathBuf,
    pub cover: PathBuf,
    pub policy: PathBuf,
    pub unit_dir: PathBuf,
    pub evidence: PathBuf,
    pub handoff_marker: PathBuf,
    /// Original argv, forwarded to real init. `daemon-reexec` passes
    /// `--deserialize <fd>` and must not lose it if the cover is still present.
    pub argv: Vec<OsString>,
}

impl Default for HandoffConfig {
    fn default() -> Self {
        Self {
            real: REAL_SYSTEMD.into(),
            cover: SYSTEMD_COVER.into(),
            policy: POLICY.into(),
            unit_dir: UNIT_DIR.into(),
            evidence: EVIDENCE.into(),
            handoff_marker: HANDOFF_MARKER.into(),
            argv: vec![SYSTEMD_COVER.into()],
        }
    }
}

/// Run the handoff. This function never returns: every outcome ends in exec of
/// real init or a reboot request. Policy failure must not strand PID 1.
pub fn handoff(config: &HandoffConfig) -> ! {
    let result = fs::metadata(&config.real)
        .map_err(|error| format!("real init {}: {error}", config.real.display()))
        .and_then(|_| load_policy(&config.policy))
        .and_then(|policy| {
            apply_policy(&config.unit_dir, &policy)?;
            append_evidence(
                &config.evidence,
                &format!(
                    "policy masks={} pid={}",
                    policy.masks.len(),
                    std::process::id()
                ),
            )
        });
    if let Err(error) = result {
        let _ = append_evidence(&config.evidence, &format!("policy_error {error}"));
    }

    // A detached cover exposes the original again, but the alias is already a
    // valid exec route if unmount fails. Always prefer the independent alias.
    let detached = match detach(&config.cover) {
        Ok(()) => true,
        Err(error) => {
            let _ = append_evidence(&config.evidence, &format!("detach_error {error}"));
            false
        }
    };
    write_marker(&config.handoff_marker);
    let _ = append_evidence(&config.evidence, "handoff");
    exec_or_reboot(config, detached)
}

fn exec_or_reboot(config: &HandoffConfig, detached: bool) -> ! {
    if exec(&config.real, &config.argv).is_ok() {
        unreachable!("successful exec cannot return")
    }
    let _ = append_evidence(&config.evidence, "real_alias_exec_failed");
    // Only a successful detach proves that cover is the stock binary rather
    // than this wrapper itself. Never re-exec the wrapper in a failure loop.
    if detached {
        if exec(&config.cover, &config.argv).is_ok() {
            unreachable!("successful exec cannot return")
        }
    }
    let _ = append_evidence(&config.evidence, "all_exec_failed_reboot");
    reboot_forever()
}

fn exec(path: &Path, argv: &[OsString]) -> Result<(), String> {
    let path = CString::new(path.as_os_str().as_bytes()).map_err(|_| "NUL in path".to_owned())?;
    // Args from the kernel/systemd cannot contain NUL; drop rather than fail.
    let owned: Vec<CString> = argv
        .iter()
        .filter_map(|arg| CString::new(arg.as_bytes()).ok())
        .collect();
    let mut pointers: Vec<*const c_char> = owned.iter().map(|arg| arg.as_ptr()).collect();
    if pointers.is_empty() {
        pointers.push(path.as_ptr());
    }
    pointers.push(std::ptr::null());
    let result = unsafe { execv(path.as_ptr(), pointers.as_ptr()) };
    if result == -1 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

fn detach(cover: &Path) -> Result<(), String> {
    let path = CString::new(cover.as_os_str().as_bytes()).map_err(|_| "NUL in path".to_owned())?;
    #[cfg(target_os = "linux")]
    {
        let result = unsafe { umount2(path.as_ptr(), MNT_DETACH) };
        if result == 0 {
            return Ok(());
        }
        return Err(std::io::Error::last_os_error().to_string());
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        Err("MNT_DETACH is Linux-only".to_owned())
    }
}

fn write_marker(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, format!("pid={}\n", std::process::id()));
}

pub fn append_evidence(path: &Path, message: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| format!("open {}: {error}", path.display()))?;
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    writeln!(file, "{seconds} {message}").map_err(|error| error.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogOutcome {
    Booted,
    RebootHandoffTimeout,
    RebootBootTimeout,
}

#[derive(Debug, Clone)]
pub struct WatchdogConfig {
    pub real: PathBuf,
    pub boot_marker: PathBuf,
    pub evidence: PathBuf,
    /// Written on start; the early shell waits for it before covering systemd.
    pub started: PathBuf,
    pub pid: u32,
    /// Test-only PID-exe substitute; production always reads `/proc/<pid>/exe`.
    pub exe_override: Option<PathBuf>,
    pub handoff_timeout: Duration,
    pub boot_timeout: Duration,
    pub poll_interval: Duration,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            real: REAL_SYSTEMD.into(),
            boot_marker: BOOT_MARKER.into(),
            evidence: "/opt/tv-suite/var/early-watchdog.log".into(),
            started: WATCHDOG_STARTED.into(),
            pid: 1,
            exe_override: None,
            handoff_timeout: Duration::from_secs(15),
            boot_timeout: Duration::from_secs(180),
            poll_interval: Duration::from_secs(1),
        }
    }
}

/// Wait for real PID 1 and then the stock AT-HUB marker. `reboot` is called
/// only for a timeout; tests inject a harmless closure.
pub fn watchdog(
    config: &WatchdogConfig,
    mut reboot: impl FnMut(WatchdogOutcome),
) -> WatchdogOutcome {
    if !wait_for_real_pid(config) {
        return timeout(config, WatchdogOutcome::RebootHandoffTimeout, &mut reboot);
    }
    let started = Instant::now();
    while !config.boot_marker.exists() {
        if started.elapsed() >= config.boot_timeout {
            return timeout(config, WatchdogOutcome::RebootBootTimeout, &mut reboot);
        }
        std::thread::sleep(config.poll_interval);
    }
    let _ = append_evidence(&config.evidence, "booted");
    WatchdogOutcome::Booted
}

fn wait_for_real_pid(config: &WatchdogConfig) -> bool {
    let started = Instant::now();
    let _ = append_evidence(&config.evidence, "watchdog_start");
    write_marker(&config.started);
    // Compare inodes, never paths: while the wrapper runs as PID 1 its exe
    // path *is* the cover path, and after a lazy detach that path names stock
    // systemd. Only the running inode distinguishes wrapper from real init.
    let exe = config
        .exe_override
        .clone()
        .unwrap_or_else(|| format!("/proc/{}/exe", config.pid).into());
    loop {
        if same_file(&exe, &config.real) {
            let _ = append_evidence(&config.evidence, "real_pid_detected");
            return true;
        }
        if started.elapsed() >= config.handoff_timeout {
            let last = fs::read_link(&exe).ok();
            let _ = append_evidence(&config.evidence, &format!("handoff_last_exe {last:?}"));
            return false;
        }
        std::thread::sleep(config.poll_interval);
    }
}

fn same_file(left: &Path, right: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(left), fs::metadata(right)) {
        (Ok(left), Ok(right)) => left.dev() == right.dev() && left.ino() == right.ino(),
        _ => false,
    }
}

fn timeout(
    config: &WatchdogConfig,
    outcome: WatchdogOutcome,
    reboot: &mut impl FnMut(WatchdogOutcome),
) -> WatchdogOutcome {
    let _ = append_evidence(&config.evidence, &format!("{outcome:?}"));
    reboot(outcome);
    outcome
}

/// Request a restart directly from the kernel. The caller decides whether a
/// failure is fatal; no systemd or userspace command is involved.
pub fn reboot_kernel() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        unsafe { sync() };
        let result = unsafe { reboot(RB_AUTOBOOT) };
        if result == 0 {
            return Ok(());
        }
        return Err(std::io::Error::last_os_error().to_string());
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("reboot is Linux-only".to_owned())
    }
}

pub fn reboot_forever() -> ! {
    loop {
        let _ = reboot_kernel();
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "tv-early-init-{name}-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn watchdog_config(dir: &Path) -> WatchdogConfig {
        WatchdogConfig {
            real: dir.join("missing-real"),
            boot_marker: dir.join("booted"),
            evidence: dir.join("watchdog.log"),
            started: dir.join("started"),
            pid: std::process::id(),
            exe_override: None,
            handoff_timeout: Duration::from_millis(20),
            boot_timeout: Duration::from_millis(20),
            poll_interval: Duration::from_millis(2),
        }
    }

    #[test]
    fn policy_is_strict_and_deduplicated() {
        let policy = parse_policy(
            "# comment\nmask dlogutil.service\nmask swu-auto-upgrade.timer\nmask dlogutil.service\n",
        )
        .unwrap();
        assert_eq!(policy.masks, ["dlogutil.service", "swu-auto-upgrade.timer"]);
        for invalid in [
            "start x.service",
            "mask ../x.service",
            "mask x.service extra",
            "mask x",
            "mask /x.service",
        ] {
            assert!(parse_policy(invalid).is_err(), "accepted {invalid}");
        }
    }

    #[test]
    fn masks_are_created_without_replacing_other_files() {
        let dir = temp_dir("policy");
        let policy = parse_policy("mask dlogutil.service").unwrap();
        apply_policy(&dir, &policy).unwrap();
        assert_eq!(
            fs::read_link(dir.join("dlogutil.service")).unwrap(),
            Path::new("/dev/null")
        );
        apply_policy(&dir, &policy).unwrap();
        fs::write(dir.join("other.service"), "stock").unwrap();
        let policy = parse_policy("mask first.service\nmask other.service").unwrap();
        assert!(apply_policy(&dir, &policy).is_err());
        assert!(!dir.join("first.service").exists());
        assert_eq!(
            fs::read_to_string(dir.join("other.service")).unwrap(),
            "stock"
        );
    }

    #[test]
    fn handoff_timeout_requests_reboot() {
        let dir = temp_dir("handoff-timeout");
        let config = watchdog_config(&dir);
        let mut calls = Vec::new();
        let outcome = watchdog(&config, |outcome| calls.push(outcome));
        assert_eq!(outcome, WatchdogOutcome::RebootHandoffTimeout);
        assert_eq!(calls, [WatchdogOutcome::RebootHandoffTimeout]);
        assert!(config.started.exists());
    }

    #[test]
    fn wrapper_running_from_cover_path_is_not_real_init() {
        let dir = temp_dir("wrapper-pid1");
        let mut config = watchdog_config(&dir);
        // Real init exists, but PID 1 is a different inode (the wrapper).
        config.real = dir.join("real");
        fs::write(&config.real, "real").unwrap();
        let wrapper = dir.join("cover");
        fs::write(&wrapper, "wrapper").unwrap();
        config.exe_override = Some(wrapper);
        let outcome = watchdog(&config, |_| {});
        assert_eq!(outcome, WatchdogOutcome::RebootHandoffTimeout);
    }

    #[test]
    fn boot_timeout_after_real_pid_requests_reboot() {
        let dir = temp_dir("boot-timeout");
        let mut config = watchdog_config(&dir);
        config.real = std::env::current_exe().unwrap();
        config.exe_override = Some(config.real.clone());
        let mut calls = Vec::new();
        let outcome = watchdog(&config, |outcome| calls.push(outcome));
        assert_eq!(outcome, WatchdogOutcome::RebootBootTimeout);
        assert_eq!(calls, [WatchdogOutcome::RebootBootTimeout]);
    }

    #[test]
    fn stock_marker_cancels_watchdog() {
        let dir = temp_dir("booted");
        let mut config = watchdog_config(&dir);
        config.real = std::env::current_exe().unwrap();
        config.exe_override = Some(config.real.clone());
        config.boot_timeout = Duration::from_millis(100);
        fs::write(&config.boot_marker, "stock").unwrap();
        let mut calls = Vec::new();
        let outcome = watchdog(&config, |outcome| calls.push(outcome));
        assert_eq!(outcome, WatchdogOutcome::Booted);
        assert!(calls.is_empty());
    }
}
