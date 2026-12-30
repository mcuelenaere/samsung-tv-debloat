//! Fail-open early handoff and an independent recovery watchdog.
//!
//! The handoff is deliberately limited to mask creation and exec. It never
//! contacts Samsung services, the network, vconf, or the package manager.

use std::ffi::{CString, OsString};
use std::fs;
use std::io::Read;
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
/// The wrapper's step trace on tmpfs: independent of /opt, and copied into the
/// watchdog's evidence when a handoff times out.
pub const TRACE: &str = "/run/tv-suite/early-init.trace";
/// tv-blockd's last generated hosts file, persisted for the next boot.
pub const HOSTS_SOURCE: &str = "/opt/tv-suite/var/hosts-early";
/// tv-blockd's live hosts file. The wrapper creates it, so tv-blockd's
/// in-place rewrites reach the early bind mount through the same inode.
pub const HOSTS_FILE: &str = "/run/tv-suite/hosts";
pub const HOSTS_TARGET: &str = "/etc/hosts";
/// tv-blockd's first line (`tv_blockd::policy::HOSTS_MARKER`).
pub const HOSTS_MARKER: &str = "# managed by tv-blockd\n";
/// tv-blockd caps the file at 200 000 hosts (two lines each).
const MAX_HOSTS_BYTES: u64 = 32 << 20;

extern "C" {
    fn execv(path: *const c_char, argv: *const *const c_char) -> c_int;
}

#[cfg(target_os = "linux")]
extern "C" {
    fn umount2(target: *const c_char, flags: c_int) -> c_int;
    fn mount(
        source: *const c_char,
        target: *const c_char,
        fstype: *const c_char,
        flags: std::os::raw::c_ulong,
        data: *const c_char,
    ) -> c_int;
    fn reboot(command: c_int) -> c_int;
    fn sync();
}

#[cfg(target_os = "linux")]
const MNT_DETACH: c_int = 2;
#[cfg(target_os = "linux")]
const MS_BIND: std::os::raw::c_ulong = 4096;
#[cfg(target_os = "linux")]
const RB_AUTOBOOT: c_int = 0x01234567;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Policy {
    pub masks: Vec<String>,
    /// Bind tv-blockd's persisted hosts file over `/etc/hosts`.
    pub hosts: bool,
}

/// Parse the deliberately tiny policy language: `mask <unit>`, `hosts` and
/// comments.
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
            (Some("hosts"), None, None) => policy.hosts = true,
            _ => return Err(format!("invalid policy line {}: {line}", index + 1)),
        }
    }
    Ok(policy)
}

fn valid_unit(unit: &str) -> bool {
    let suffix = [".service", ".timer", ".path", ".socket", ".busname"];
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
    pub hosts_source: PathBuf,
    pub hosts_file: PathBuf,
    pub hosts_target: PathBuf,
    pub trace: PathBuf,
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
            hosts_source: HOSTS_SOURCE.into(),
            hosts_file: HOSTS_FILE.into(),
            hosts_target: HOSTS_TARGET.into(),
            trace: TRACE.into(),
            argv: vec![SYSTEMD_COVER.into()],
        }
    }
}

/// Run the handoff. This function never returns: every outcome ends in exec of
/// real init or a reboot request. Policy failure must not strand PID 1.
pub fn handoff(config: &HandoffConfig) -> ! {
    let step = |name: &str| trace(&config.trace, name);
    step("start");
    let result = fs::metadata(&config.real)
        .map_err(|error| format!("real init {}: {error}", config.real.display()))
        .and_then(|_| {
            step("real_ok");
            load_policy(&config.policy)
        })
        .and_then(|policy| {
            step("policy_loaded");
            apply_policy(&config.unit_dir, &policy)?;
            step("masks_applied");
            append_evidence(
                &config.evidence,
                &format!(
                    "policy masks={} pid={}",
                    policy.masks.len(),
                    std::process::id()
                ),
            )?;
            step("evidence_written");
            // After the masks, and independent of them: a hosts failure only
            // means the late reconciler mounts it, as before.
            if policy.hosts {
                let outcome = match apply_hosts(config) {
                    Ok(true) => "hosts mounted".to_owned(),
                    Ok(false) => "hosts already".to_owned(),
                    Err(error) => format!("hosts_error {error}"),
                };
                let _ = append_evidence(&config.evidence, &outcome);
                step("hosts_done");
            }
            Ok(())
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
    step("detach_done");
    write_marker(&config.handoff_marker);
    let _ = append_evidence(&config.evidence, "handoff");
    step("exec");
    exec_or_reboot(config, detached)
}

/// One line per wrapper step, stamped with the uptime: the first diagnostic
/// that survives an /opt that is not writable or not answering.
fn trace(path: &Path, step: &str) {
    let uptime = fs::read_to_string("/proc/uptime").unwrap_or_default();
    let uptime = uptime.split_whitespace().next().unwrap_or("?");
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{uptime} {step}");
    }
}

/// Validate tv-blockd's persisted hosts file and copy it to the live path.
/// Nothing is written unless the source is a marked, bounded regular file.
pub fn stage_hosts(source: &Path, file: &Path) -> Result<(), String> {
    let metadata =
        fs::metadata(source).map_err(|error| format!("{}: {error}", source.display()))?;
    if !metadata.is_file() || metadata.len() > MAX_HOSTS_BYTES {
        return Err(format!("{}: not a bounded regular file", source.display()));
    }
    let mut content = Vec::with_capacity(metadata.len() as usize);
    fs::File::open(source)
        .and_then(|file| file.take(MAX_HOSTS_BYTES).read_to_end(&mut content))
        .map_err(|error| format!("read {}: {error}", source.display()))?;
    if !content.starts_with(HOSTS_MARKER.as_bytes()) {
        return Err(format!("{}: no tv-blockd marker", source.display()));
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(file)
        .map_err(|error| format!("open {}: {error}", file.display()))?;
    out.write_all(&content)
        .map_err(|error| format!("write {}: {error}", file.display()))?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(file, fs::Permissions::from_mode(0o644)).map_err(|error| error.to_string())
}

/// Stage the hosts file and bind it over `/etc/hosts`, unless a marked file
/// is already there (a wrapper run again by `daemon-reexec` must not stack).
fn apply_hosts(config: &HandoffConfig) -> Result<bool, String> {
    let mut head = [0u8; HOSTS_MARKER.len()];
    if fs::File::open(&config.hosts_target)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok()
        && head == *HOSTS_MARKER.as_bytes()
    {
        return Ok(false);
    }
    stage_hosts(&config.hosts_source, &config.hosts_file)?;
    bind(&config.hosts_file, &config.hosts_target)?;
    Ok(true)
}

fn bind(source: &Path, target: &Path) -> Result<(), String> {
    let source =
        CString::new(source.as_os_str().as_bytes()).map_err(|_| "NUL in path".to_owned())?;
    let target =
        CString::new(target.as_os_str().as_bytes()).map_err(|_| "NUL in path".to_owned())?;
    #[cfg(target_os = "linux")]
    {
        let result = unsafe {
            mount(
                source.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                MS_BIND,
                std::ptr::null(),
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(format!("bind: {}", std::io::Error::last_os_error()))
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (source, target);
        Err("bind mounts are Linux-only".to_owned())
    }
}

fn exec_or_reboot(config: &HandoffConfig, detached: bool) -> ! {
    if exec(&config.real, &config.argv).is_ok() {
        unreachable!("successful exec cannot return")
    }
    let _ = append_evidence(&config.evidence, "real_alias_exec_failed");
    // Only a successful detach proves that cover is the stock binary rather
    // than this wrapper itself. Never re-exec the wrapper in a failure loop.
    if detached && exec(&config.cover, &config.argv).is_ok() {
        unreachable!("successful exec cannot return")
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
            Ok(())
        } else {
            Err(std::io::Error::last_os_error().to_string())
        }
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
    /// The wrapper's step trace, copied into the evidence on a timeout.
    pub trace: PathBuf,
    pub pid: u32,
    /// Test-only PID-exe substitute; production always reads `/proc/<pid>/exe`.
    pub exe_override: Option<PathBuf>,
    /// The wrapper binary. The watchdog is the same file, so production uses
    /// `/proc/self/exe`; only a PID 1 positively matching it counts as hung.
    pub wrapper: PathBuf,
    /// Detached when PID 1 bypassed it, so no later exec finds the wrapper
    /// without a watchdog running.
    pub cover: PathBuf,
    pub handoff_timeout: Duration,
    pub boot_timeout: Duration,
    pub poll_interval: Duration,
    /// Persistent mode: `(armed value, cache input)`. The early shell disarms
    /// on every boot; only a boot proven good arms the next one, so a failed
    /// boot is always followed by a stock boot.
    pub rearm: Option<(PathBuf, PathBuf)>,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            real: REAL_SYSTEMD.into(),
            boot_marker: BOOT_MARKER.into(),
            evidence: "/opt/tv-suite/var/early-watchdog.log".into(),
            started: WATCHDOG_STARTED.into(),
            trace: TRACE.into(),
            pid: 1,
            exe_override: None,
            wrapper: "/proc/self/exe".into(),
            cover: SYSTEMD_COVER.into(),
            handoff_timeout: Duration::from_secs(15),
            boot_timeout: Duration::from_secs(180),
            poll_interval: Duration::from_secs(1),
            rearm: None,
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
    if let Some((armed, cache)) = &config.rearm {
        let outcome = match rearm(armed, cache) {
            Ok(()) => "rearmed".to_owned(),
            Err(error) => format!("rearm_error {error}"),
        };
        let _ = append_evidence(&config.evidence, &outcome);
    }
    WatchdogOutcome::Booted
}

/// Replace `cache` with the armed value, atomically and durably. A failure
/// leaves the disarmed (stock) value, so the next boot is stock.
pub fn rearm(armed: &Path, cache: &Path) -> Result<(), String> {
    let value = fs::read(armed).map_err(|error| format!("read {}: {error}", armed.display()))?;
    if value.is_empty() || value.len() > 4096 {
        return Err(format!("{}: implausible armed value", armed.display()));
    }
    let temporary = cache.with_extension("tv-early-rearm");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&temporary)
        .map_err(|error| format!("open {}: {error}", temporary.display()))?;
    use std::os::unix::fs::PermissionsExt;
    file.write_all(&value)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::set_permissions(&temporary, fs::Permissions::from_mode(0o644)))
        .and_then(|()| fs::rename(&temporary, cache))
        .map_err(|error| format!("write {}: {error}", cache.display()))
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
            describe_pid1(config, &exe);
            // Fast reboot only for a wrapper that is provably stuck as PID 1.
            // Anything else (stock systemd that bypassed the cover, a slow
            // init.wrapper, an unreadable exe) gets the boot-marker deadline.
            if same_file(&exe, &config.wrapper) {
                return false;
            }
            let cover = match detach(&config.cover) {
                Ok(()) => "cover_detached".to_owned(),
                Err(error) => format!("cover_detach_error {error}"),
            };
            let _ = append_evidence(&config.evidence, &format!("handoff_bypassed {cover}"));
            return true;
        }
        std::thread::sleep(config.poll_interval);
    }
}

/// What PID 1 is when the handoff was not observed: identities and labels.
fn describe_pid1(config: &WatchdogConfig, exe: &Path) {
    use std::os::unix::fs::MetadataExt;
    let identity = |path: &Path| match fs::metadata(path) {
        Ok(meta) => format!("{}:{}", meta.dev(), meta.ino()),
        Err(error) => format!("<{error}>"),
    };
    let status = |pid: &str| {
        fs::read_to_string(format!("/proc/{pid}/status"))
            .map(|text| {
                text.lines()
                    .filter(|line| {
                        ["Name:", "PPid:", "CapEff:"]
                            .iter()
                            .any(|key| line.starts_with(key))
                    })
                    .map(|line| line.replace('\t', " "))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_else(|error| format!("<{error}>"))
    };
    let label = |pid: &str| {
        fs::read_to_string(format!("/proc/{pid}/attr/current"))
            .map(|text| text.trim_end_matches(['\0', '\n']).to_owned())
            .unwrap_or_else(|error| format!("<{error}>"))
    };
    let pid = config.pid.to_string();
    let lines = [
        format!(
            "pid1 exe={} real={} wrapper={}",
            identity(exe),
            identity(&config.real),
            identity(&config.wrapper)
        ),
        format!("pid1 {} label={}", status(&pid), label(&pid)),
        format!("pid1 self {} label={}", status("self"), label("self")),
    ];
    for line in lines {
        let _ = append_evidence(&config.evidence, &line);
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
    diagnose(config);
    reboot(outcome);
    outcome
}

/// Before rebooting, record where PID 1 is stuck and how far the wrapper got.
/// tmpfs and the kernel's view are lost with the reboot; the evidence file
/// (synced by the reboot) is not.
fn diagnose(config: &WatchdogConfig) {
    let one_line = |text: String| text.trim().replace('\n', " | ");
    for name in ["wchan", "syscall", "stack"] {
        let text = fs::read_to_string(format!("/proc/{}/{name}", config.pid))
            .unwrap_or_else(|error| format!("<{error}>"));
        let text: String = one_line(text).chars().take(1500).collect();
        let _ = append_evidence(&config.evidence, &format!("diag {name} {text}"));
    }
    let state = fs::read_to_string(format!("/proc/{}/status", config.pid))
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find(|line| line.starts_with("State:"))
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let _ = append_evidence(&config.evidence, &format!("diag {state}"));
    let trace = fs::read_to_string(&config.trace).unwrap_or_else(|error| format!("<{error}>"));
    let _ = append_evidence(&config.evidence, &format!("diag trace {}", one_line(trace)));
}

/// Request a restart directly from the kernel. The caller decides whether a
/// failure is fatal; no systemd or userspace command is involved.
pub fn reboot_kernel() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        unsafe { sync() };
        let result = unsafe { reboot(RB_AUTOBOOT) };
        if result == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error().to_string())
        }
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
            trace: dir.join("trace"),
            pid: std::process::id(),
            exe_override: None,
            wrapper: "/proc/self/exe".into(),
            cover: dir.join("cover-mount"),
            handoff_timeout: Duration::from_millis(20),
            boot_timeout: Duration::from_millis(20),
            poll_interval: Duration::from_millis(2),
            rearm: None,
        }
    }

    #[test]
    fn policy_is_strict_and_deduplicated() {
        let policy = parse_policy(
            "# comment\nmask dlogutil.service\nmask swu-auto-upgrade.timer\nmask dlogutil.service\nmask org.tizen.tv.logger.busname\n",
        )
        .unwrap();
        assert_eq!(
            policy.masks,
            [
                "dlogutil.service",
                "swu-auto-upgrade.timer",
                "org.tizen.tv.logger.busname"
            ]
        );
        assert!(!policy.hosts);
        assert!(parse_policy("mask a.service\nhosts\n").unwrap().hosts);
        for invalid in [
            "hosts /etc/hosts",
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
    fn hosts_are_staged_only_from_a_marked_file() {
        let dir = temp_dir("hosts");
        let source = dir.join("hosts-early");
        let file = dir.join("run/hosts");
        assert!(stage_hosts(&source, &file).is_err(), "missing source");
        fs::write(&source, "127.0.0.1 localhost\n").unwrap();
        assert!(stage_hosts(&source, &file).is_err(), "unmarked source");
        assert!(!file.exists());
        let content = format!("{HOSTS_MARKER}127.0.0.1 localhost\n0.0.0.0 ads.example\n");
        fs::write(&source, &content).unwrap();
        stage_hosts(&source, &file).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), content);
        fs::write(&source, format!("{HOSTS_MARKER}short\n")).unwrap();
        stage_hosts(&source, &file).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            format!("{HOSTS_MARKER}short\n")
        );
    }

    #[test]
    #[cfg(target_os = "linux")] // /proc
    fn handoff_timeout_requests_reboot() {
        let dir = temp_dir("handoff-timeout");
        let config = watchdog_config(&dir);
        let mut calls = Vec::new();
        let outcome = watchdog(&config, |outcome| calls.push(outcome));
        assert_eq!(outcome, WatchdogOutcome::RebootHandoffTimeout);
        assert_eq!(calls, [WatchdogOutcome::RebootHandoffTimeout]);
        assert!(config.started.exists());
        let evidence = fs::read_to_string(&config.evidence).unwrap();
        assert!(evidence.contains("diag wchan "), "{evidence}");
        assert!(evidence.contains("diag trace <"), "{evidence}");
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
        config.exe_override = Some(wrapper.clone());
        config.wrapper = wrapper;
        let outcome = watchdog(&config, |_| {});
        assert_eq!(outcome, WatchdogOutcome::RebootHandoffTimeout);
    }

    #[test]
    fn pid1_that_is_neither_wrapper_nor_real_waits_for_the_boot_marker() {
        // The cold-boot case: stock systemd started without the cover, or its
        // exe cannot be matched. Not a hang; only the boot deadline applies.
        let dir = temp_dir("bypassed");
        let mut config = watchdog_config(&dir);
        let stock = dir.join("stock");
        fs::write(&stock, "stock").unwrap();
        config.exe_override = Some(stock);
        config.boot_timeout = Duration::from_millis(200);
        fs::write(&config.boot_marker, "stock").unwrap();
        let mut calls = Vec::new();
        assert_eq!(
            watchdog(&config, |outcome| calls.push(outcome)),
            WatchdogOutcome::Booted
        );
        assert!(calls.is_empty());
        let evidence = fs::read_to_string(&config.evidence).unwrap();
        assert!(
            evidence.contains("handoff_bypassed cover_detach_error"),
            "{evidence}"
        );
        assert!(evidence.contains("pid1 exe="), "{evidence}");

        // Same, but the boot never completes: the boot deadline reboots.
        fs::remove_file(&config.boot_marker).unwrap();
        config.boot_timeout = Duration::from_millis(20);
        assert_eq!(
            watchdog(&config, |_| {}),
            WatchdogOutcome::RebootBootTimeout
        );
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

    #[test]
    #[cfg(target_os = "linux")] // /proc
    fn only_a_good_boot_rearms_and_a_bad_armed_value_leaves_stock() {
        let dir = temp_dir("rearm");
        let armed = dir.join("armed");
        let cache = dir.join("cache_version.txt");
        fs::write(&armed, "0'; . hook; #\n").unwrap();
        fs::write(&cache, "20260224_181045\n").unwrap();
        let mut config = watchdog_config(&dir);
        config.rearm = Some((armed.clone(), cache.clone()));

        // Hung handoff: no rearm, cache stays stock.
        assert_eq!(
            watchdog(&config, |_| {}),
            WatchdogOutcome::RebootHandoffTimeout
        );
        assert_eq!(fs::read_to_string(&cache).unwrap(), "20260224_181045\n");

        // Good boot: rearmed.
        config.real = std::env::current_exe().unwrap();
        config.exe_override = Some(config.real.clone());
        fs::write(&config.boot_marker, "stock").unwrap();
        assert_eq!(watchdog(&config, |_| {}), WatchdogOutcome::Booted);
        assert_eq!(fs::read_to_string(&cache).unwrap(), "0'; . hook; #\n");

        // Missing or empty armed value: error, cache untouched.
        fs::write(&cache, "20260224_181045\n").unwrap();
        fs::write(&armed, "").unwrap();
        assert!(rearm(&armed, &cache).is_err());
        fs::remove_file(&armed).unwrap();
        assert!(rearm(&armed, &cache).is_err());
        assert_eq!(fs::read_to_string(&cache).unwrap(), "20260224_181045\n");
    }
}
