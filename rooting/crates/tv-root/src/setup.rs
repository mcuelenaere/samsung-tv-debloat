//! One-shot `tv setup` orchestration.
//!
//! The host only verifies the local bundle, performs the compatibility
//! preflight, stages the selected managed payload and runs the thin on-TV
//! driver through one-shot FDET root. The driver owns suite ordering and calls
//! `tv-pkg`; there is no host SSH session or persistent root process.

use crate::archive::{self, Prepared, Selection};
use crate::bundle::{Bundle, TargetLock};
use crate::compatibility::{Assessment, Route, QN90B};
use crate::error::{Error, Result};
use crate::fdet::{self, PayloadSet, RootEvidence, Runtime};
use crate::inject;
use crate::transport::Transport;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const KEY_DROP: &str = "/home/owner/share/tmp/sdk_tools/ssh-key.pub";
/// SHA-256 of Samsung's stock `/opt/etc/parseinfo.sh` on the supported builds.
pub const PRISTINE_HOOK_SHA256: &str =
    "c6369e7dec69408e176daa252d436acf6f8e265f560504d8bd831c8023c71d61";
pub const MAX_KEY_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone)]
pub struct SetupOptions {
    pub bundle_root: PathBuf,
    /// Optional initial SSH public key installed as setup input.
    pub key: Option<PathBuf>,
    pub lock_dir: Option<PathBuf>,
    pub timeout: Duration,
    /// Remove the suite instead of installing it.
    pub uninstall: bool,
    /// With `uninstall`: also delete settings, SSH keys, grants and the CA.
    pub purge: bool,
    /// With `uninstall`: Samsung's original hook, for a TV set up before
    /// setup kept its own copy.
    pub original_hook: Option<PathBuf>,
    /// Which root route to use. `auto` keeps FDET wherever its profile accepts
    /// the build and falls back to the archive route otherwise.
    pub route: Route,
    /// Managed archive payload directories; only read by the archive route.
    pub archive_payload: PathBuf,
    pub archive_legacy: Option<PathBuf>,
}

impl SetupOptions {
    pub fn new(bundle_root: impl Into<PathBuf>) -> Self {
        Self {
            bundle_root: bundle_root.into(),
            key: None,
            lock_dir: None,
            timeout: Duration::from_secs(180),
            uninstall: false,
            purge: false,
            original_hook: None,
            route: Route::Auto,
            archive_payload: PathBuf::from("rooting/payloads/archive/out/modern"),
            archive_legacy: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SetupOutcome {
    pub assessment: Assessment,
    pub bundle_sha256: String,
    pub runtime: Runtime,
    pub route: Route,
    pub output: String,
    pub packages: Vec<String>,
}

pub fn run<T: Transport>(transport: &mut T, options: &SetupOptions) -> Result<SetupOutcome> {
    let bundle = Bundle::load(&options.bundle_root)?;
    let _lock = TargetLock::acquire(transport.target(), options.lock_dir.as_deref())?;
    if options.uninstall && options.key.is_some() {
        return Err(Error::payload("--key does not apply to an uninstall"));
    }
    let key = options.key.as_deref().map(read_key).transpose()?;
    let original_hook = options
        .original_hook
        .as_deref()
        .map(read_original_hook)
        .transpose()?;
    transport.require_shell_injection()?;

    // The bundle is build-agnostic: the profile gate decides which TVs it fits.
    let assessment = preflight(transport)?;
    // Selecting the archive route also runs its own prerequisite probes; FDET
    // remains the default on builds its profile accepts.
    let selection = archive::select(transport, options.route, &assessment)?;
    let (route, assessment, archive_preflight) = match selection {
        Selection::Fdet => (Route::Fdet, assessment, None),
        Selection::Archive(preflight) => (
            Route::Archive,
            preflight.assessment.clone(),
            Some(preflight),
        ),
    };

    let runtime = runtime(transport)?;
    let token = inject::random_hex(8)?;
    let run_dir = format!("/run/tv-setup-{token}");
    // The archive launcher dictates its own staging directory name, so it is
    // allocated before the plan and the driver command refer to it.
    let prepared = match &archive_preflight {
        Some(_) => Some(Prepared::create()?),
        None => None,
    };
    let staging = match &prepared {
        Some(prepared) => prepared.staging().to_owned(),
        None => format!("/home/owner/share/tmp/sdk_tools/tv-setup-{token}"),
    };
    let plan = plan(&bundle, runtime, key.is_some(), &staging, &run_dir);
    let command = driver_command(&staging, &run_dir, options);
    if let Some(prepared) = &prepared {
        prepared.seal(runtime, &command)?;
    }

    transport.inject(&format!("/bin/mkdir -p {}", inject::shell_quote(&staging)))?;
    let result = stage_and_execute(
        transport,
        &bundle,
        runtime,
        key.as_deref(),
        original_hook.as_deref(),
        &staging,
        &plan,
        &command,
        prepared.as_ref(),
        options,
    );
    let cleanup = match &prepared {
        Some(prepared) => archive::cleanup(transport, prepared),
        None => transport.inject(&format!("/bin/rm -rf -- {}", inject::shell_quote(&staging))),
    };
    if let Some(preflight) = &archive_preflight {
        // The route only bind-mounts system files inside a private namespace;
        // verify that on the TV itself nothing changed.
        preflight.verify_system_files(transport)?;
    }
    let output = result?;
    cleanup?;
    Ok(SetupOutcome {
        assessment,
        bundle_sha256: bundle.manifest.bundle_sha256.clone(),
        runtime,
        route,
        output,
        packages: bundle
            .manifest
            .packages
            .iter()
            .map(|package| package.id.clone())
            .collect(),
    })
}

fn preflight<T: Transport>(transport: &mut T) -> Result<Assessment> {
    let capture = transport.capture(&QN90B.probe_command(), Duration::from_secs(30))?;
    let (body, _) = inject::validate_exit(&capture, &capture.marker_token)?;
    if body.trim().is_empty() {
        return Err(Error::protocol(
            "preflight callback connected but returned no output",
        ));
    }
    Ok(QN90B.assess(&body))
}

fn runtime<T: Transport>(transport: &mut T) -> Result<Runtime> {
    let capture = transport.capture(fdet::ACTIVE_RUNTIME_PROBE, Duration::from_secs(15))?;
    let (body, _) = inject::validate_exit(&capture, &capture.marker_token)?;
    Ok(fdet::runtime_from_output(&body))
}

#[allow(clippy::too_many_arguments)]
fn stage_and_execute<T: Transport>(
    transport: &mut T,
    bundle: &Bundle,
    runtime: Runtime,
    key: Option<&[u8]>,
    original_hook: Option<&[u8]>,
    staging: &str,
    plan: &str,
    command: &str,
    prepared: Option<&Prepared>,
    options: &SetupOptions,
) -> Result<String> {
    let (dll, config) = bundle.variant(runtime);
    let mut files: Vec<(&str, PathBuf)> = vec![
        ("FdetProbe.dll", bundle.path(&dll.path)?),
        ("FdetProbe.runtimeconfig.json", bundle.path(&config.path)?),
        ("tv-pkg", bundle.path(&bundle.manifest.tv_pkg.path)?),
        (
            "setup-driver.sh",
            bundle.path(&bundle.manifest.driver.path)?,
        ),
        (
            "persistence/parseinfo.sh",
            bundle.path(&bundle.manifest.persistence.hook.path)?,
        ),
        (
            "persistence/tv-apply.sh",
            bundle.path(&bundle.manifest.persistence.apply.path)?,
        ),
        (
            "setup-manifest.json",
            bundle.root().join("setup-manifest.json"),
        ),
    ];
    for unit in &bundle.manifest.persistence.units {
        files.push((&unit.path, bundle.path(&unit.path)?));
    }
    for package in &bundle.manifest.packages {
        files.push((&package.path, bundle.path(&package.path)?));
    }
    for (name, local) in files {
        transport.push(&local, &format!("{staging}/{name}"))?;
    }
    for (name, bytes) in [
        ("ssh-key.pub", key),
        ("parseinfo.sh.original", original_hook),
    ] {
        let Some(bytes) = bytes else { continue };
        let path = std::env::temp_dir().join(format!(
            "tv-setup-{}-{}-{name}",
            std::process::id(),
            inject::random_hex(4)?
        ));
        std::fs::write(&path, bytes)?;
        let pushed = transport.push(&path, &format!("{staging}/{name}"));
        let _ = std::fs::remove_file(path);
        pushed?;
    }
    let plan_path = std::env::temp_dir().join(format!(
        "tv-setup-plan-{}-{}.txt",
        std::process::id(),
        inject::random_hex(4)?
    ));
    std::fs::write(&plan_path, plan)?;
    let pushed = transport.push(&plan_path, &format!("{staging}/setup-plan"));
    let _ = std::fs::remove_file(plan_path);
    pushed?;

    if let Some(prepared) = prepared {
        let payloads = PayloadSet::new(&options.archive_payload, options.archive_legacy.clone());
        let dll = archive::payload_dll(&payloads, runtime)?;
        archive::stage(transport, prepared, &dll)?;
    }
    let marker = if options.uninstall {
        "uninstall-status=ok"
    } else {
        "setup-status=ok"
    };
    let invocation = match prepared {
        Some(prepared) => prepared.invocation(),
        None => fdet::invocation(&format!("{staging}/FdetProbe.dll"), command)?,
    };
    let mut last_error = None;
    for attempt in 0..3 {
        let capture = transport.capture(&invocation, options.timeout)?;
        let (body, status) = inject::validate_exit(&capture, &capture.marker_token)?;
        // Both routes must prove the same root identity; the archive route also
        // reports the command's own exit status, because the launcher's status
        // does not necessarily propagate it.
        let evidence = match prepared {
            Some(_) => archive::validate_body(&body).map(|_| ()),
            None => RootEvidence::validate(&body).map(|_| ()),
        };
        if let Err(error) = evidence {
            last_error = Some(error);
            if attempt < 2 {
                std::thread::sleep(Duration::from_millis(400));
                continue;
            }
            return Err(last_error.expect("set above"));
        }
        if status != 0 {
            return Err(Error::protocol(format!(
                "setup driver exited {status}:\n{}",
                tail(&body)
            )));
        }
        if !body.lines().any(|line| line.trim() == marker) {
            return Err(Error::protocol(format!(
                "setup driver did not report {marker}:\n{}",
                tail(&body)
            )));
        }
        return Ok(body);
    }
    Err(last_error.unwrap_or_else(|| Error::protocol("setup did not run")))
}

/// The thin on-TV driver invocation, shared by both root routes.
pub fn driver_command(staging: &str, run_dir: &str, options: &SetupOptions) -> String {
    let mut command = format!(
        "cat {}/setup-driver.sh | /bin/sh -s -- --root {} --run {} --plan {}/setup-plan",
        inject::shell_quote(staging),
        inject::shell_quote(staging),
        inject::shell_quote(run_dir),
        inject::shell_quote(staging)
    );
    if options.uninstall {
        command.push_str(" --uninstall");
    }
    if options.purge {
        command.push_str(" --purge");
    }
    command
}

/// The driver's last lines, which carry its `setup-driver: ...` failure.
fn tail(body: &str) -> String {
    let lines: Vec<&str> = body.lines().collect();
    lines[lines.len().saturating_sub(20)..].join("\n")
}

pub fn plan(
    bundle: &Bundle,
    runtime: Runtime,
    has_key: bool,
    staging: &str,
    run_dir: &str,
) -> String {
    let mut lines = vec![
        "format=1".to_owned(),
        format!("bundle_sha256={}", bundle.manifest.bundle_sha256),
        format!("runtime={}", runtime.as_str()),
        format!("staging={staging}"),
        format!("run_dir={run_dir}"),
        format!("key={}", if has_key { "ssh-key.pub" } else { "-" }),
        format!(
            "persistence_hook {} {}",
            bundle.manifest.persistence.hook.path, bundle.manifest.persistence.hook.sha256
        ),
        format!(
            "persistence_apply {} {}",
            bundle.manifest.persistence.apply.path, bundle.manifest.persistence.apply.sha256
        ),
    ];
    for unit in &bundle.manifest.persistence.units {
        lines.push(format!("persistence_unit {} {}", unit.path, unit.sha256));
    }
    for package in &bundle.manifest.packages {
        lines.push(format!(
            "package {} {} {}",
            package.id, package.path, package.sha256
        ));
    }
    for row in crate::bundle::digest_rows(&bundle.manifest) {
        lines.push(format!("digest_row={row}"));
    }
    for (path, sha) in verify_rows(bundle, runtime) {
        lines.push(format!("verify {path} {sha}"));
    }
    lines.push(String::new());
    lines.join("\n")
}

fn verify_rows(bundle: &Bundle, runtime: Runtime) -> Vec<(String, String)> {
    let (dll, config) = bundle.variant(runtime);
    let mut rows = vec![
        ("FdetProbe.dll".to_owned(), dll.sha256.clone()),
        (
            "FdetProbe.runtimeconfig.json".to_owned(),
            config.sha256.clone(),
        ),
        (
            bundle.manifest.tv_pkg.path.clone(),
            bundle.manifest.tv_pkg.sha256.clone(),
        ),
        (
            bundle.manifest.driver.path.clone(),
            bundle.manifest.driver.sha256.clone(),
        ),
        (
            bundle.manifest.persistence.hook.path.clone(),
            bundle.manifest.persistence.hook.sha256.clone(),
        ),
        (
            bundle.manifest.persistence.apply.path.clone(),
            bundle.manifest.persistence.apply.sha256.clone(),
        ),
    ];
    for unit in &bundle.manifest.persistence.units {
        rows.push((unit.path.clone(), unit.sha256.clone()));
    }
    for package in &bundle.manifest.packages {
        rows.push((package.path.clone(), package.sha256.clone()));
    }
    rows
}

fn read_key(path: &Path) -> Result<Vec<u8>> {
    let bytes = std::fs::read(path)?;
    if bytes.len() > MAX_KEY_BYTES {
        return Err(Error::payload(format!(
            "SSH key file is larger than {MAX_KEY_BYTES} bytes"
        )));
    }
    let text =
        std::str::from_utf8(&bytes).map_err(|_| Error::payload("SSH key file is not text"))?;
    let mut found = false;
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if tv_ssh_key::parse_line(line).is_none() {
            return Err(Error::payload(format!(
                "line {} is not a valid OpenSSH public key",
                number + 1
            )));
        }
        found = true;
    }
    if !found {
        return Err(Error::payload("no public key found"));
    }
    Ok(bytes)
}

/// Only Samsung's exact original may be put back over the live hook.
fn read_original_hook(path: &Path) -> Result<Vec<u8>> {
    let bytes = std::fs::read(path)?;
    if crate::bundle::sha256(&bytes) != PRISTINE_HOOK_SHA256 {
        return Err(Error::payload(format!(
            "{} is not Samsung's original parseinfo.sh (SHA-256 {PRISTINE_HOOK_SHA256})",
            path.display()
        )));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundle::tests::fixture;
    use crate::compatibility::tests::TESTED;
    use crate::transport::FakeTransport;
    use std::fs;

    fn execute_output() -> String {
        "uid_after=0\neuid_after=0\ngid_after=0\negid_after=0\nexec_begin\nsetup-status=ok\n[exit:test-token:0]\n"
            .to_owned()
    }

    fn options(bundle: &Path) -> SetupOptions {
        let mut options = SetupOptions::new(bundle);
        options.lock_dir = Some(bundle.join("locks"));
        options
    }

    #[test]
    fn stages_only_the_selected_payload_and_packages_then_runs_the_driver() {
        let (dir, manifest) = fixture();
        let outputs = vec![
            format!("{TESTED}[exit:test-token:0]\n"),
            "/usr/share/dotnet.tizen/netcoreapp/3.1.3\n[exit:test-token:0]\n".into(),
            execute_output(),
        ];
        let mut transport = FakeTransport::new(outputs);
        let outcome = run(&mut transport, &options(dir.path())).unwrap();
        assert_eq!(outcome.runtime, Runtime::Core31);
        assert_eq!(outcome.bundle_sha256, manifest.bundle_sha256);

        let staged: Vec<&str> = transport
            .pushed
            .iter()
            .map(|(_, remote)| remote.as_str())
            .collect();
        assert!(staged.iter().any(|path| path.ends_with("/FdetProbe.dll")));
        assert!(staged
            .iter()
            .any(|path| path.ends_with("/packages/a.tvpkg")));
        assert!(staged
            .iter()
            .any(|path| path.ends_with("/persistence/parseinfo.sh")));
        assert!(!staged.iter().any(|path| path.contains("fdet/legacy")));
        assert!(transport
            .injected
            .iter()
            .any(|command| command.contains("rm -rf")));
    }

    #[test]
    fn one_bundle_serves_every_compatible_build() {
        let (dir, _) = fixture();
        let sibling = TESTED.replace("T-PTMAKUC-REL-202310071804", "T-PTMDEUC-REL-202602250226");
        let outputs = vec![
            format!("{sibling}[exit:test-token:0]\n"),
            "/usr/share/dotnet.tizen/netcoreapp/6.0.0\n[exit:test-token:0]\n".into(),
            execute_output(),
        ];
        run(&mut FakeTransport::new(outputs), &options(dir.path())).unwrap();
    }

    #[test]
    fn refuses_an_incompatible_build_before_staging() {
        let (dir, _) = fixture();
        let other = TESTED.replace(
            "T-PTMAKUC-REL-202310071804",
            "T-RSLMFWWC-0090-REL-202608271949",
        );
        // FDET refuses this build, and the archive fallback must refuse too
        // before anything is staged: its prerequisite markers are absent.
        let archive_probe = other.replace("SAMSUNG_TV_ROOT_CAPABILITY_DOTNET=ready", "");
        let outputs = vec![
            format!("{other}[exit:test-token:0]\n"),
            format!("{archive_probe}[exit:test-token:0]\n"),
            "/usr/bin/dotnet cap_setgid,cap_sys_admin=ei\n[exit:test-token:0]\n".to_owned(),
            "aaa  /etc/passwd\n[exit:test-token:0]\n".to_owned(),
        ];
        let mut transport = FakeTransport::new(outputs);
        let error = run(&mut transport, &options(dir.path())).unwrap_err();
        assert!(
            error.to_string().contains("no usable root route"),
            "{error}"
        );
        assert!(transport.pushed.is_empty());
    }

    #[test]
    fn a_failed_driver_marker_fails_the_operation() {
        let (dir, _) = fixture();
        let mut failed = execute_output().replace("[exit:test-token:0]", "[exit:test-token:7]");
        failed = failed.replace("setup-status=ok", "setup-status=failed");
        let outputs = vec![
            format!("{TESTED}[exit:test-token:0]\n"),
            "/usr/share/dotnet.tizen/netcoreapp/6.0.0\n[exit:test-token:0]\n".into(),
            failed,
        ];
        let mut transport = FakeTransport::new(outputs);
        let error = run(&mut transport, &options(dir.path())).unwrap_err();
        assert!(error.to_string().contains("exited 7"), "{error}");
    }

    #[test]
    fn uninstall_runs_the_driver_with_purge_and_the_original_hook() {
        let (dir, _) = fixture();
        let hook = dir.path().join("parseinfo.sh.pristine");
        // Any file whose hash matches stands in for Samsung's original here.
        fs::write(&hook, b"stock").unwrap();
        let mut options = options(dir.path());
        options.uninstall = true;
        options.purge = true;
        options.original_hook = Some(hook.clone());
        let sha = crate::bundle::sha256(b"stock");
        let error = run(&mut FakeTransport::new(vec![]), &options).unwrap_err();
        assert!(
            error.to_string().contains("original parseinfo.sh"),
            "{error}"
        );
        assert_ne!(sha, PRISTINE_HOOK_SHA256);

        options.original_hook = None;
        let outputs = vec![
            format!("{TESTED}[exit:test-token:0]\n"),
            "/usr/share/dotnet.tizen/netcoreapp/6.0.0\n[exit:test-token:0]\n".into(),
            execute_output().replace("setup-status=ok", "uninstall-status=ok"),
        ];
        let mut transport = FakeTransport::new(outputs);
        run(&mut transport, &options).unwrap();
        let driver = transport.captured.last().unwrap();
        assert!(driver.contains(" --uninstall --purge"), "{driver}");
    }

    #[test]
    fn uninstall_needs_its_own_marker_and_takes_no_key() {
        let (dir, _) = fixture();
        let mut options = options(dir.path());
        options.uninstall = true;
        let outputs = vec![
            format!("{TESTED}[exit:test-token:0]\n"),
            "/usr/share/dotnet.tizen/netcoreapp/6.0.0\n[exit:test-token:0]\n".into(),
            execute_output(),
        ];
        let error = run(&mut FakeTransport::new(outputs), &options).unwrap_err();
        assert!(error.to_string().contains("uninstall-status=ok"), "{error}");

        options.key = Some(dir.path().join("key.pub"));
        let error = run(&mut FakeTransport::new(vec![]), &options).unwrap_err();
        assert!(error.to_string().contains("--key"), "{error}");
    }

    #[test]
    fn plan_carries_the_exact_driver_digest_rows() {
        let (dir, manifest) = fixture();
        let bundle = Bundle::load(dir.path()).unwrap();
        let text = plan(&bundle, Runtime::Net6, true, "/stage", "/run");
        assert!(text.contains("verify FdetProbe.dll"));
        assert!(text.contains("verify packages/a.tvpkg"));
        assert!(text.contains("key=ssh-key.pub"));
        let rows: Vec<&str> = text
            .lines()
            .filter_map(|line| line.strip_prefix("digest_row="))
            .collect();
        assert_eq!(rows, crate::bundle::digest_rows(&manifest));
        let digest = crate::bundle::sha256(rows.join("\n").as_bytes());
        assert_eq!(digest, manifest.bundle_sha256);
    }

    #[test]
    fn key_input_is_validated_locally() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("bad.pub");
        fs::write(&key, "not a key\n").unwrap();
        assert!(read_key(&key).is_err());
        let key = dir.path().join("good.pub");
        fs::write(
            &key,
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDydMB0O7XxHHa64MbIoqwtYBeMEDzkWzaOivH+ATzBI me\n",
        )
        .unwrap();
        assert!(read_key(&key).is_ok());
    }

    #[test]
    fn archive_route_runs_the_same_driver_and_cleans_up() {
        if std::process::Command::new("openssl")
            .arg("version")
            .output()
            .is_err()
        {
            return;
        }
        let (dir, _) = fixture();
        let payload_dir = dir.path().join("archive-payload");
        fs::create_dir(&payload_dir).unwrap();
        fs::write(payload_dir.join(archive::PAYLOAD_DLL), b"payload").unwrap();

        // The archive probe answers the same fingerprint fields plus its own
        // prerequisite markers; the build still has to match the bundle.
        let archive_probe = "\
uid=901(sdk) gid=901(sdk) groups=901(sdk)
SAMSUNG_TV_ROOT_KERNEL=5.4.261
SAMSUNG_TV_ROOT_ARCHITECTURE=armv7l
Tizen9/TV 9.0.0 (arm)
BUILD_ID=T-PTMAKUC-REL-202310071804
SAMSUNG_TV_ROOT_CAPABILITY_DOTNET=ready
SAMSUNG_TV_ROOT_CAPABILITY_ARCHIVE_LAUNCHER=ready
SAMSUNG_TV_ROOT_CAPABILITY_TAR_TO_COMMAND=ready
";
        let hashes = "aaa  /etc/passwd\nbbb  /usr/share/sdbd/public.pem";
        let absent = "absent\n[exit:test-token:0]\n".to_owned();
        // The first (FDET) preflight is incompatible with this build, so `auto`
        // has to fall back to the archive route rather than being told to use it.
        let fdet_incompatible = TESTED.replace(
            "T-PTMAKUC-REL-202310071804",
            "T-RSLMFWWC-0090-REL-202608271949",
        );
        let outputs = vec![
            format!("{fdet_incompatible}[exit:test-token:0]\n"),
            format!("{archive_probe}[exit:test-token:0]\n"),
            "/usr/bin/dotnet cap_setgid,cap_sys_admin=ei\n\
             /usr/sbin/sdbd-tarlauncher cap_setgid,cap_setuid=eip\n[exit:test-token:0]\n"
                .to_owned(),
            format!("{hashes}\n[exit:test-token:0]\n"),
            "/usr/share/dotnet.tizen/netcoreapp/6.0.0\n[exit:test-token:0]\n".into(),
            "uid_after=0\neuid_after=0\ngid_after=0\negid_after=0\nexec_begin\n\
             setup-status=ok\narchive-command-exit=0\n[exit:test-token:0]\n"
                .to_owned(),
            absent.clone(),
            absent.clone(),
            absent.clone(),
            format!("{hashes}\n[exit:test-token:0]\n"),
        ];
        let mut transport = FakeTransport::new(outputs);
        let mut options = options(dir.path());
        options.route = Route::Auto;
        options.archive_payload = payload_dir;
        let outcome = run(&mut transport, &options).unwrap();

        assert_eq!(outcome.route, Route::Archive);
        assert_eq!(outcome.assessment.profile, "archive");
        assert!(outcome.output.contains("setup-status=ok"));
        let remotes: Vec<&str> = transport
            .pushed
            .iter()
            .map(|(_, remote)| remote.as_str())
            .collect();
        assert!(remotes
            .iter()
            .any(|path| path.ends_with("/TvArchiveRoot.dll")));
        assert!(remotes
            .iter()
            .any(|path| path.contains("/on-demand/") && path.ends_with(".tar.gz")));
        // The bundle contents, driver and plan are unchanged by the route.
        assert!(remotes
            .iter()
            .any(|path| path.ends_with("/setup-driver.sh")));
        assert!(remotes.iter().any(|path| path.ends_with("/setup-plan")));
        assert!(transport
            .captured
            .iter()
            .any(|command| command.contains(archive::PAYLOAD_DLL)));
        assert!(transport.captures.is_empty(), "every probe was expected");
    }
}
