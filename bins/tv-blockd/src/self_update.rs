//! Updates the whole suite from its GitHub releases, when the user asks.
//!
//! The TV suite app only says "start": the repository is fixed here, and the
//! release, its download and its SHA-256 come from GitHub over TLS. The update
//! runs as a systemd unit of its own ([`UNIT`]), because it replaces and
//! restarts every daemon and the app: the files of `tv setup`, installed by the
//! same on-TV script. It keeps [`Status`] in a file, for the app to show once it
//! is open again.

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, DirBuilder, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::process::Command;
use tv_root::bundle::{file_sha256, Bundle};
use tv_root::fdet::Runtime;
use tv_root::setup::{driver_command, plan, SetupOptions};
use tv_tweak::{load_json, save_json};

pub const UNIT: &str = "tv-suite-update.service";
const LATEST: &str = "https://api.github.com/repos/mcuelenaere/samsung-tv-debloat/releases/latest";
const ASSET: &str = "tv-setup-bundle.tar.gz";
/// The one directory in [`ASSET`].
const TOP: &str = "tv-setup-bundle";
/// tv-pkg's record of the app; all components of a release share its version.
const INSTALLED: &str = "/opt/tv-suite/var/tv-pkg/components/org.tvauth.ui.json";
const STATUS: &str = "/opt/tv-suite/var/update.json";
const WORK: &str = "/opt/tv-suite/var/update";
const LOG: &str = "/opt/tv-suite/var/update.log";
const RUN_DIR: &str = "/run/tv-suite-update";
const MAX_RELEASE: u64 = 1 << 20;
/// Releases are about 4 MB, and 10 MB unpacked.
const MAX_DOWNLOAD: u64 = 64 << 20;
const MAX_UNPACKED: u64 = 256 << 20;

/// `tv_tizen::http::get_to`, passed in so that this builds and tests on a host.
pub type Get = fn(&str, &mut dyn Write, u64, u32) -> Result<u64, String>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    #[default]
    None,
    Running,
    Done,
    Failed,
}

/// How the running or last update is going.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Status {
    state: State,
    /// The release it installs, once known.
    version: String,
    message: String,
    percent: u64,
}

impl Status {
    fn save(&self, path: &str) {
        let _ = save_json(path, self);
    }
}

#[derive(Debug, PartialEq)]
struct Release {
    version: String,
    url: String,
    sha256: String,
    size: u64,
}

/// The parts of a dotted numeric version, which compare in order.
fn parts(version: &str) -> Option<Vec<u64>> {
    version.split('.').map(|part| part.parse().ok()).collect()
}

/// The release in GitHub's answer; `None` when nothing is published.
fn latest(answer: Result<Vec<u8>, String>) -> Result<Option<Release>, String> {
    let body = match answer {
        Err(error) if error.trim_end_matches(')').ends_with("HTTP 404") => return Ok(None),
        answer => answer?,
    };
    let release: Value =
        serde_json::from_slice(&body).map_err(|error| format!("GitHub's answer: {error}"))?;
    let tag = release["tag_name"].as_str().unwrap_or_default();
    let version = tag
        .strip_prefix('v')
        .filter(|version| parts(version).is_some())
        .ok_or_else(|| format!("Release {tag:?} is not a version."))?;
    let asset = release["assets"]
        .as_array()
        .and_then(|assets| assets.iter().find(|asset| asset["name"] == ASSET))
        .ok_or_else(|| format!("Release {tag} has no {ASSET}."))?;
    let sha256 = asset["digest"]
        .as_str()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .ok_or_else(|| format!("Release {tag} has no SHA-256 for {ASSET}."))?;
    let size = asset["size"].as_u64().unwrap_or(0);
    if size > MAX_DOWNLOAD {
        return Err(format!("Release {tag} is too large ({size} bytes)."));
    }
    Ok(Some(Release {
        version: version.into(),
        url: asset["browser_download_url"]
            .as_str()
            .unwrap_or_default()
            .into(),
        sha256: sha256.into(),
        size,
    }))
}

fn fetch_latest(get: Get) -> Result<Option<Release>, String> {
    let mut body = Vec::new();
    latest(get(LATEST, &mut body, MAX_RELEASE, 30).map(|_| body))
}

fn installed() -> Result<String, String> {
    let state: Value = fs::read(INSTALLED)
        .map_err(|error| format!("{INSTALLED}: {error}"))
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()))?;
    state["manifest"]["version"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{INSTALLED} has no version"))
}

fn current(path: &str, active: bool) -> Status {
    let mut status: Status = load_json(path);
    if status.state == State::Running && !active {
        status.state = State::Failed;
        status.message = "It stopped before it was finished.".into();
    }
    status
}

/// The answer to `update.status`; `active`: whether [`UNIT`] runs.
pub fn status(active: bool) -> Value {
    json!({"status": "ok", "update": current(STATUS, active)})
}

/// The answer to `update.check`: [`status`], and what is installed and
/// published. Asks GitHub, so it can take a while.
pub fn check(get: Get, active: fn() -> bool) -> Value {
    let versions = installed().and_then(|installed| Ok((installed, fetch_latest(get)?)));
    let mut answer = status(active());
    match versions {
        Ok((installed, release)) => {
            let version = release.map(|release| release.version);
            answer["available"] = json!(version
                .as_ref()
                .is_some_and(|version| parts(version) > parts(&installed)));
            answer["installed"] = json!(installed);
            answer["latest"] = json!(version);
        }
        Err(error) => answer["error"] = json!(error),
    }
    answer
}

/// Starts an update with `launch`, unless one runs.
pub fn start(active: bool, launch: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    start_at(STATUS, active, launch)
}

fn start_at(
    path: &str,
    active: bool,
    launch: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if active {
        return Err("An update is already running.".into());
    }
    let mut status = Status {
        state: State::Running,
        message: "Starting".into(),
        ..Status::default()
    };
    status.save(path);
    launch().inspect_err(|error| {
        status.state = State::Failed;
        status.message = error.clone();
        status.save(path);
    })
}

/// Forgets the last update's result.
pub fn dismiss(active: bool) {
    if !active {
        let _ = fs::remove_file(STATUS);
    }
}

/// The update itself: what [`UNIT`] runs.
pub fn run(get: Get) -> io::Result<()> {
    let mut status = Status {
        state: State::Running,
        ..Status::default()
    };
    let result = install(get, &mut status);
    let _ = fs::remove_dir_all(WORK);
    (status.state, status.message) = match &result {
        Ok(()) => (State::Done, String::new()),
        Err(error) => (State::Failed, error.clone()),
    };
    status.save(STATUS);
    result.map_err(io::Error::other)
}

fn install(get: Get, status: &mut Status) -> Result<(), String> {
    let release = fetch_latest(get)?.ok_or("No release is published.")?;
    let installed = installed()?;
    // The same version again is fine: that repairs a half-finished update.
    if parts(&release.version) < parts(&installed) {
        return Err(format!(
            "The latest release, {}, is older than {installed}.",
            release.version
        ));
    }
    status.version = release.version.clone();

    let work = Path::new(WORK);
    let _ = fs::remove_dir_all(work);
    DirBuilder::new()
        .mode(0o700)
        .create(work)
        .map_err(|error| format!("{WORK}: {error}"))?;
    let archive = work.join(ASSET);
    let mut download = Download {
        file: File::create(&archive).map_err(|error| error.to_string())?,
        written: 0,
        total: release.size,
        status: &mut *status,
    };
    get(&release.url, &mut download, release.size, 600)?;
    if file_sha256(&archive).map_err(|error| error.to_string())? != release.sha256 {
        return Err("The download does not match its SHA-256.".into());
    }

    status.percent = 100;
    status.message = "Installing".into();
    status.save(STATUS);
    unpack(&archive, work)?;
    let root = work.join(TOP);
    let command = stage(&root)?;
    drive(&command)
}

/// Writes to `file` and keeps `status` up to date.
struct Download<'a> {
    file: File,
    written: u64,
    total: u64,
    status: &'a mut Status,
}

impl Write for Download<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.file.write(bytes)?;
        self.written += written as u64;
        let percent = self.written * 100 / self.total.max(1);
        // Flash, so not on every write.
        if percent >= self.status.percent + 5 {
            self.status.percent = percent;
            self.status.message = format!("Downloading {percent}%");
            self.status.save(STATUS);
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Unpacks files and directories below `into`; refuses links and anything else.
fn unpack(archive: &Path, into: &Path) -> Result<(), String> {
    let refuse = |error: io::Error| format!("Cannot unpack the release: {error}");
    let file = File::open(archive).map_err(refuse)?;
    let mut tar = tar::Archive::new(GzDecoder::new(file).take(MAX_UNPACKED));
    for entry in tar.entries().map_err(refuse)? {
        let mut entry = entry.map_err(refuse)?;
        let kind = entry.header().entry_type();
        // `unpack_in` is false for a path with "..".
        if !(kind.is_file() || kind.is_dir()) || !entry.unpack_in(into).map_err(refuse)? {
            return Err(format!(
                "The release has an unsafe entry: {}",
                String::from_utf8_lossy(&entry.path_bytes())
            ));
        }
    }
    Ok(())
}

/// Checks the bundle in `root` and adds what `tv setup` stages next to it;
/// returns the command that installs it.
fn stage(root: &Path) -> Result<String, String> {
    let bundle = Bundle::load(root).map_err(|error| error.to_string())?;
    // The payload of the rooting step, unused here, but the driver checks it.
    let runtime = Runtime::Net6;
    let (dll, config) = bundle.variant(runtime);
    for (file, name) in [
        (dll, "FdetProbe.dll"),
        (config, "FdetProbe.runtimeconfig.json"),
    ] {
        fs::copy(root.join(&file.path), root.join(name)).map_err(|error| error.to_string())?;
    }
    let staging = root.to_string_lossy();
    // No key: the driver leaves the authorized ones alone.
    let plan = plan(&bundle, runtime, false, &staging, RUN_DIR);
    fs::write(root.join("setup-plan"), plan).map_err(|error| error.to_string())?;
    Ok(driver_command(&staging, RUN_DIR, &SetupOptions::new(root)))
}

fn drive(command: &str) -> Result<(), String> {
    let run = || -> io::Result<_> {
        let log = File::create(LOG)?;
        let status = Command::new("/bin/sh")
            .args(["-c", command])
            .stdout(log.try_clone()?)
            .stderr(log)
            .status()?;
        let output = fs::read(LOG)?;
        Ok((status, String::from_utf8_lossy(&output).into_owned()))
    };
    let (status, output) = run().map_err(|error| format!("setup-driver.sh: {error}"))?;
    if status.success() && output.lines().any(|line| line == "setup-status=ok") {
        return Ok(());
    }
    Err(failure(&output))
}

/// What the driver and tv-pkg said went wrong.
fn failure(output: &str) -> String {
    let lines: Vec<&str> = output
        .lines()
        .filter(|line| line.starts_with("setup-driver: ") || line.starts_with("tv-pkg: "))
        .collect();
    if lines.is_empty() {
        return format!("The setup script failed; see {LOG}.");
    }
    lines[lines.len().saturating_sub(2)..].join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use std::path::PathBuf;
    use tv_root::bundle::{
        bundle_digest, sha256, BundleFile, BundlePackage, FdetBundle, FdetVariant, SetupManifest,
        FORMAT,
    };

    #[test]
    fn versions_compare_by_number() {
        assert!(parts("0.10.0") > parts("0.9.1"));
        assert!(parts("1.0.0") > parts("0.99.99"));
        assert!(parts("0.2.0") == parts("0.2.0"));
        assert_eq!(parts("0.2.0-rc1"), None);
        assert_eq!(parts(""), None);
    }

    fn answer(tag: &str, digest: Value) -> Result<Vec<u8>, String> {
        Ok(json!({"tag_name": tag, "assets": [
            {"name": "SHA256SUMS", "digest": "sha256:00", "size": 1},
            {"name": ASSET, "digest": digest, "size": 42,
             "browser_download_url": "https://github.com/x.tar.gz"},
        ]})
        .to_string()
        .into_bytes())
    }

    #[test]
    fn reads_a_release() {
        assert_eq!(
            latest(answer("v0.2.0", json!("sha256:abc"))),
            Ok(Some(Release {
                version: "0.2.0".into(),
                url: "https://github.com/x.tar.gz".into(),
                sha256: "abc".into(),
                size: 42,
            }))
        );
        // libcurl's error, through `tv_tizen::http`.
        let none = "GET https://x: HTTP response code said error (HTTP 404)";
        assert_eq!(latest(Err(none.into())), Ok(None));
        assert!(latest(Err("GET https://x: Timeout (HTTP 0)".into())).is_err());
        assert!(latest(answer("nightly", json!("sha256:abc"))).is_err());
        assert!(latest(answer("v0.2.0", Value::Null)).is_err());
        assert!(latest(Ok(br#"{"tag_name":"v0.2.0","assets":[]}"#.to_vec())).is_err());
    }

    #[test]
    fn one_update_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update.json");
        let path = path.to_str().unwrap();
        start_at(path, false, || Ok(())).unwrap();
        assert_eq!(current(path, true).state, State::Running);
        let refused = start_at(path, true, || panic!("a second update was launched"));
        assert!(refused.unwrap_err().contains("already running"));
        // Its unit is gone without a result: the TV lost power, say.
        assert_eq!(current(path, false).state, State::Failed);
        // That can be tried again; a unit that does not start is a failure.
        start_at(path, false, || Err("no systemd".into())).unwrap_err();
        assert_eq!(current(path, false).message, "no systemd");
    }

    /// An archive of `entries`: raw path, type, content.
    fn archive(dir: &Path, entries: &[(&str, tar::EntryType, &[u8])]) -> PathBuf {
        let path = dir.join("test.tar.gz");
        let gzip = GzEncoder::new(File::create(&path).unwrap(), Compression::fast());
        let mut tar = tar::Builder::new(gzip);
        for (name, kind, content) in entries {
            let mut header = tar::Header::new_gnu();
            // Not `set_path`, which refuses the paths under test.
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(*kind);
            header.set_mode(0o644);
            header.set_size(content.len() as u64);
            if kind.is_symlink() || kind.is_hard_link() {
                header.set_link_name("/etc").unwrap();
            }
            header.set_cksum();
            tar.append(&header, *content).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
        path
    }

    #[test]
    fn unpacks_only_files_below_its_directory() {
        use tar::EntryType;
        let dir = tempfile::tempdir().unwrap();
        let into = dir.path().join("into");
        fs::create_dir(&into).unwrap();
        let good = archive(
            dir.path(),
            &[("tv-setup-bundle/packages/a", EntryType::Regular, b"A")],
        );
        unpack(&good, &into).unwrap();
        assert_eq!(fs::read(into.join(TOP).join("packages/a")).unwrap(), b"A");

        for (name, kind) in [
            ("../escaped", EntryType::Regular),
            ("tv-setup-bundle/../../escaped", EntryType::Regular),
            ("tv-setup-bundle/link", EntryType::Symlink),
            ("tv-setup-bundle/link", EntryType::Link),
            ("tv-setup-bundle/device", EntryType::Char),
        ] {
            let bad = archive(dir.path(), &[(name, kind, b"")]);
            let error = unpack(&bad, &into).unwrap_err();
            assert!(error.contains("unsafe entry"), "{name}: {error}");
        }
        assert!(!dir.path().join("escaped").exists());
    }

    #[test]
    fn stages_a_bundle_with_the_drivers_plan() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = |path: &str| {
            fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            fs::write(root.join(path), path).unwrap();
            BundleFile {
                path: path.into(),
                sha256: sha256(path.as_bytes()),
            }
        };
        let variant = |name: &str| FdetVariant {
            dll: file(&format!("fdet/{name}/FdetProbe.dll")),
            runtime_config: file(&format!("fdet/{name}/FdetProbe.runtimeconfig.json")),
        };
        let package = file("packages/a.tvpkg");
        let mut manifest = SetupManifest {
            format: FORMAT,
            bundle_sha256: String::new(),
            fdet: FdetBundle {
                modern: variant("modern"),
                legacy: variant("legacy"),
            },
            tv_pkg: file("tv-pkg"),
            driver: file("setup-driver.sh"),
            packages: vec![BundlePackage {
                id: "a".into(),
                path: package.path,
                sha256: package.sha256,
            }],
            persistence_hook: file("persistence/parseinfo.sh"),
        };
        manifest.bundle_sha256 = bundle_digest(&manifest);
        let json = serde_json::to_vec(&manifest).unwrap();
        fs::write(root.join("setup-manifest.json"), json).unwrap();

        let command = stage(root).unwrap();
        assert!(command.contains("/setup-driver.sh | /bin/sh -s -- --root"));
        let plan = fs::read_to_string(root.join("setup-plan")).unwrap();
        assert!(plan.contains(&format!("\nstaging={}\n", root.display())));
        assert!(plan.contains("\nkey=-\n"));
        // What the driver does first: every file it checks is there.
        let mut checked = 0;
        for row in plan.lines().filter_map(|line| line.strip_prefix("verify ")) {
            let (path, expected) = row.split_once(' ').unwrap();
            assert_eq!(file_sha256(&root.join(path)).unwrap(), expected, "{path}");
            checked += 1;
        }
        assert_eq!(checked, 6);

        fs::write(root.join("tv-pkg"), "changed").unwrap();
        assert!(stage(root).is_err());
    }

    #[test]
    fn says_why_the_driver_failed() {
        let output = "ok a 0.2.0 00\ntv-pkg: failed: unit died\n\
                      setup-driver: tv-pkg install failed: tv-patchd\nsetup-status=failed\n";
        assert_eq!(
            failure(output),
            "tv-pkg: failed: unit died; setup-driver: tv-pkg install failed: tv-patchd"
        );
        assert!(failure("").contains(LOG));
    }
}
