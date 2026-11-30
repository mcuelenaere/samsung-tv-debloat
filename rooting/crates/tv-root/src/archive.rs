//! Root through Samsung's signed-archive launcher (`sdbd-tarlauncher`).
//!
//! Ported from the archive route in `chris-ritsen/samsung-tv-root`
//! (Unlicense, see `THIRD_PARTY_NOTICES.md`). Where the FDET route needs a
//! model-specific kernel bug and per-build addresses, this route only needs
//! Samsung's own signed binaries and their file capabilities:
//!
//! * `/usr/bin/dotnet` (`cap_setgid,cap_sys_admin=ei`) runs a managed payload
//!   that unshares a mount namespace, makes it private, bind-mounts a freshly
//!   generated verification key over `/usr/share/sdbd/public.pem` and a passwd
//!   view that maps `owner` to uid 0;
//! * `/usr/sbin/sdbd-tarlauncher` (`cap_setgid,cap_setuid=eip`) then verifies
//!   the staged archive against *our* key and pipes its member to `/bin/sh`
//!   with root credentials.
//!
//! Two deliberate differences from upstream, both required by our one-shot
//! design:
//!
//! * The root command travels **inside the signed archive member**, not as a
//!   pushed shell script. Samsung's UEP gate verifies scripts by path under
//!   `/home`, `/opt`, `/tmp` and `/var`, so a staged `run.sh` would be refused;
//!   a script read from stdin has no path to verify. This also removes the
//!   510-byte appinstall limit from the root command itself.
//! * No persistent HMAC root agent is installed. The managed payload lets the
//!   launcher inherit its stdout/stderr instead of capturing them into a log,
//!   so the root command's output flows through the same callback-with-marker
//!   channel the FDET route uses, and [`RootEvidence`] stays the single root
//!   identity check.

use crate::compatibility::{Assessment, Route, ARCHIVE};
use crate::error::{Error, Result};
use crate::fdet::{self, RootEvidence, Runtime};
use crate::inject;
use crate::transport::Transport;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const STAGING_ROOT: &str = "/home/owner/share/tmp/sdk_tools";
pub const ON_DEMAND: &str = "/home/owner/share/tmp/sdk_tools/on-demand";
pub const PAYLOAD_DLL: &str = "TvArchiveRoot.dll";
pub const RUNTIME_CONFIG: &str = "TvArchiveRoot.runtimeconfig.json";
pub const VERIFICATION_KEY: &str = "/usr/share/sdbd/public.pem";
pub const PASSWD: &str = "/etc/passwd";
pub const SYSTEM_HASH_COMMAND: &str = "sha256sum /etc/passwd /usr/share/sdbd/public.pem";
pub const GETCAP_COMMAND: &str = "getcap /usr/bin/dotnet /usr/sbin/sdbd-tarlauncher";
pub const PACKAGE_PREFIX: &str = "archive-root-";
pub const COMMAND_EXIT_MARKER: &str = "archive-command-exit=";

/// Everything the archive route needs to know about a target.
#[derive(Debug, Clone)]
pub struct Preflight {
    pub assessment: Assessment,
    /// Raw `getcap` output, kept for diagnostics and for the flag checks.
    pub capabilities: String,
    /// Hashes of the two files this route bind-mounts over. They must be
    /// identical afterwards: the mounts live in a private namespace, so any
    /// change here means the TV was modified, not just extended.
    pub system_hashes: String,
}

impl Preflight {
    /// Presence probes plus the effective capability flags.
    pub fn require_ready(&self) -> Result<()> {
        self.assessment.require_compatible()?;
        require_capabilities(&self.capabilities)
    }

    /// Re-reads the two system files after a run and compares them.
    pub fn verify_system_files<T: Transport>(&self, transport: &mut T) -> Result<()> {
        let after = capture_text(transport, SYSTEM_HASH_COMMAND)?;
        self.verify_unchanged(&after)
    }

    /// Compares the system-file hashes after a run.
    pub fn verify_unchanged(&self, after: &str) -> Result<()> {
        if after != self.system_hashes {
            return Err(Error::protocol(format!(
                "{PASSWD} or {VERIFICATION_KEY} changed during the archive route"
            )));
        }
        Ok(())
    }
}

/// One line of `getcap` output as `(capability, flags)` pairs.
///
/// `getcap` prints `path cap_a,cap_b=ei`, where the flags apply to every name
/// in the comma-separated group, and groups may also be split by spaces.
fn parse_capability_line(line: &str) -> Vec<(String, String)> {
    let mut parsed = Vec::new();
    for token in line.split_whitespace() {
        let Some((names, flags)) = token.split_once('=').or_else(|| token.split_once('+')) else {
            continue;
        };
        if flags.is_empty() || !flags.bytes().all(|byte| b"eip".contains(&byte)) {
            continue;
        }
        for name in names.split(',') {
            if name.starts_with("cap_") {
                parsed.push((name.to_owned(), flags.to_owned()));
            }
        }
    }
    parsed
}

fn has_effective(output: &str, path: &str, capability: &str) -> bool {
    output
        .lines()
        .filter(|line| line.contains(path))
        .flat_map(parse_capability_line)
        .any(|(name, flags)| name == capability && flags.contains('e'))
}

/// Upstream's prerequisite: effective SETGID/SYS_ADMIN on dotnet and effective
/// SETUID/SETGID on the archive launcher. Without these the managed payload can
/// neither create the namespace nor become root through the launcher.
pub fn require_capabilities(output: &str) -> Result<()> {
    for name in ["cap_setgid", "cap_sys_admin"] {
        if !has_effective(output, "/usr/bin/dotnet", name) {
            return Err(Error::compatibility(format!(
                "archive route needs effective {name} on /usr/bin/dotnet; getcap reported: {}",
                output.trim()
            )));
        }
    }
    for name in ["cap_setgid", "cap_setuid"] {
        if !has_effective(output, "/usr/sbin/sdbd-tarlauncher", name) {
            return Err(Error::compatibility(format!(
                "archive route needs effective {name} on /usr/sbin/sdbd-tarlauncher; getcap reported: {}",
                output.trim()
            )));
        }
    }
    Ok(())
}

fn capture_text<T: Transport>(transport: &mut T, command: &str) -> Result<String> {
    let capture = transport.capture(command, Duration::from_secs(30))?;
    let (body, status) = inject::validate_exit(&capture, &capture.marker_token)?;
    if status != 0 {
        return Err(Error::protocol(format!(
            "target probe {command:?} exited {status}: {}",
            body.trim()
        )));
    }
    Ok(body.trim().to_owned())
}

/// Runs the archive prerequisite probes on a target.
pub fn preflight<T: Transport>(transport: &mut T) -> Result<Preflight> {
    let capture = transport.capture(&ARCHIVE.probe_command(), Duration::from_secs(30))?;
    let (body, _) = inject::validate_exit(&capture, &capture.marker_token)?;
    if body.trim().is_empty() {
        return Err(Error::protocol(
            "preflight callback connected but returned no output",
        ));
    }
    Ok(Preflight {
        assessment: ARCHIVE.assess(&body),
        capabilities: capture_text(transport, GETCAP_COMMAND)?,
        system_hashes: capture_text(transport, SYSTEM_HASH_COMMAND)?,
    })
}

/// The route this invocation will use after looking at the target.
#[derive(Debug)]
pub enum Selection {
    Fdet,
    Archive(Box<Preflight>),
}

impl Selection {
    pub fn route(&self) -> Route {
        match self {
            Selection::Fdet => Route::Fdet,
            Selection::Archive(_) => Route::Archive,
        }
    }
}

/// FDET stays the default wherever its profile accepts the build, which keeps
/// the existing behaviour on PontusM. Everything else falls back to the archive
/// route, and a target that satisfies neither reports both reasons.
pub fn select<T: Transport>(
    transport: &mut T,
    route: Route,
    fdet_assessment: &Assessment,
) -> Result<Selection> {
    match route {
        Route::Fdet => {
            fdet_assessment.require_compatible()?;
            Ok(Selection::Fdet)
        }
        Route::Archive => {
            let preflight = preflight(transport)?;
            preflight.require_ready()?;
            Ok(Selection::Archive(Box::new(preflight)))
        }
        Route::Auto => {
            if fdet_assessment.require_compatible().is_ok() {
                return Ok(Selection::Fdet);
            }
            let preflight = preflight(transport)?;
            if let Err(archive_error) = preflight.require_ready() {
                let mut reasons = fdet_assessment.failures.clone();
                reasons.extend(fdet_assessment.differences.clone());
                return Err(Error::compatibility(format!(
                    "no usable root route: FDET ({}); archive ({archive_error})",
                    reasons.join("; ")
                )));
            }
            Ok(Selection::Archive(Box::new(preflight)))
        }
    }
}

/// The managed launcher shim, built from `rooting/payloads/archive`.
pub fn payload_dll(payloads: &fdet::PayloadSet, runtime: Runtime) -> Result<PathBuf> {
    let directory = payloads.directory(runtime)?;
    let dll = directory.join(PAYLOAD_DLL);
    if !dll.is_file() {
        return Err(Error::payload(format!(
            "missing managed archive payload {}; build rooting/payloads/archive first",
            dll.display()
        )));
    }
    Ok(dll)
}

/// Generated on the host instead of shipped, so one DLL serves both CLRs.
/// Mirrors upstream's runtime configuration, including `rollForward`.
pub fn runtime_config(runtime: Runtime) -> String {
    let (tfm, version, roll_forward) = match runtime {
        Runtime::Net6 => ("net6.0", "6.0.0", "Major"),
        Runtime::Core31 => ("netcoreapp3.1", "3.1.0", "LatestPatch"),
    };
    format!(
        "{{\"runtimeOptions\":{{\"tfm\":\"{tfm}\",\"rollForward\":\"{roll_forward}\",\"framework\":{{\"name\":\"Microsoft.NETCore.App\",\"version\":\"{version}\"}}}}}}\n"
    )
}

/// The root script carried by the signed archive.
///
/// The identity markers are the ones [`RootEvidence`] requires, read from
/// `/proc/self/status` rather than from `id` flags so this works with either
/// coreutils or busybox. The launcher already enters as root, so `uid_before`
/// and `uid_after` intentionally coincide. `archive-command-exit` reports the
/// command's own status, because the launcher's exit code does not necessarily
/// propagate it.
pub fn root_script(command: &str) -> String {
    format!(
        "# one-shot archive root command; tar --to-command feeds it to /bin/sh on stdin\n\
         PATH=/usr/bin:/bin:/usr/sbin:/sbin\n\
         export PATH\n\
         set -- $(grep '^Uid:' /proc/self/status)\n\
         printf 'uid_before=%s\\nuid_after=%s\\neuid_after=%s\\n' \"$2\" \"$2\" \"$3\"\n\
         set -- $(grep '^Gid:' /proc/self/status)\n\
         printf 'gid_after=%s\\negid_after=%s\\n' \"$2\" \"$3\"\n\
         printf 'exec_command=%s\\n' {quoted}\n\
         printf 'exec_begin\\n'\n\
         {{ {command}; }}\n\
         status=$?\n\
         printf '{COMMAND_EXIT_MARKER}%s\\n' \"$status\"\n\
         exit \"$status\"\n",
        quoted = inject::shell_quote(command),
        command = command,
    )
}

fn tar_member(name: &str, mode: u32, contents: &[u8]) -> Vec<u8> {
    let mut block = [0u8; 512];
    block[..name.len()].copy_from_slice(name.as_bytes());
    let fields: &[(usize, usize, String)] = &[
        (100, 8, format!("{mode:07o}\0")),
        (108, 8, "0000000\0".to_owned()),
        (116, 8, "0000000\0".to_owned()),
        (124, 12, format!("{:011o}\0", contents.len())),
        (136, 12, "00000000000\0".to_owned()),
    ];
    for (offset, width, value) in fields {
        assert!(value.len() <= *width, "tar field overflow");
        block[*offset..*offset + value.len()].copy_from_slice(value.as_bytes());
    }
    block[148..156].fill(b' ');
    block[156] = b'0';
    block[257..263].copy_from_slice(b"ustar\0");
    block[263..265].copy_from_slice(b"00");
    let checksum: u32 = block.iter().map(|byte| u32::from(*byte)).sum();
    let text = format!("{checksum:06o}\0 ");
    block[148..156].copy_from_slice(text.as_bytes());

    let mut out = block.to_vec();
    out.extend_from_slice(contents);
    let padding = (512 - contents.len() % 512) % 512;
    out.resize(out.len() + padding, 0);
    out.extend_from_slice(&[0u8; 1024]);
    out
}

/// A gzip'd tar holding exactly one `launch.sh`, the file the launcher feeds to
/// `/bin/sh`. Timestamps are zeroed so the artifact is reproducible.
pub fn archive_bytes(script: &str) -> Vec<u8> {
    let tar = tar_member("launch.sh", 0o600, script.as_bytes());
    let mut encoder = flate2::GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(&tar)
        .expect("writing to a Vec cannot fail");
    encoder.finish().expect("finishing a Vec cannot fail")
}

fn openssl(arguments: &[String]) -> Result<()> {
    let output = Command::new("openssl").args(arguments).output().map_err(|error| {
        Error::payload(format!(
            "the archive route needs OpenSSL on the host to generate and sign its verification key: {error}"
        ))
    })?;
    if !output.status.success() {
        return Err(Error::payload(format!(
            "openssl {} failed: {}",
            arguments[0],
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Host-side artifacts for one archive attempt. The directory holds a private
/// key, so it is created mode 0700 and removed on drop.
#[derive(Debug)]
pub struct Prepared {
    package: String,
    staging: String,
    directory: PathBuf,
}

impl Prepared {
    pub fn package(&self) -> &str {
        &self.package
    }

    pub fn staging(&self) -> &str {
        &self.staging
    }

    /// Host directory holding the generated key material and archive.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn archive_name(&self) -> String {
        format!("{}.tar.gz", self.package)
    }

    /// The command injected through the SDK foothold. Everything after the
    /// launcher runs with root credentials.
    pub fn invocation(&self) -> String {
        [
            "/usr/bin/dotnet".to_owned(),
            format!("{}/{}", self.staging, PAYLOAD_DLL),
            self.package.clone(),
        ]
        .iter()
        .map(|argument| inject::shell_quote(argument))
        .collect::<Vec<_>>()
        .join(" ")
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Prepared {
    /// Allocates the package name and generates the host-side key material.
    ///
    /// Split from [`Prepared::seal`] so callers (setup) can learn the staging
    /// directory before they build the command that goes into the archive.
    pub fn create() -> Result<Prepared> {
        let package = format!("{PACKAGE_PREFIX}{}", inject::random_hex(8)?);
        let staging = format!("{STAGING_ROOT}/{package}");
        let directory = std::env::temp_dir().join(format!(
            "tv-archive-root-{}-{}",
            std::process::id(),
            inject::random_hex(4)?
        ));
        std::fs::create_dir(&directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
        }
        let prepared = Prepared {
            package,
            staging,
            directory,
        };

        let private_key = prepared.path("private.pem");
        let public_key = prepared.path("public.pem");
        openssl(&[
            "genpkey".to_owned(),
            "-algorithm".to_owned(),
            "RSA".to_owned(),
            "-pkeyopt".to_owned(),
            "rsa_keygen_bits:2048".to_owned(),
            "-out".to_owned(),
            text(&private_key),
        ])?;
        openssl(&[
            "pkey".to_owned(),
            "-in".to_owned(),
            text(&private_key),
            "-pubout".to_owned(),
            "-out".to_owned(),
            text(&public_key),
        ])?;
        // The launcher resolves the package owner through this file; mapping
        // owner to uid 0 is what makes the archive member a root script.
        std::fs::write(
            prepared.path("passwd"),
            "owner:x:0:0:owner:/home/owner:/bin/sh\n",
        )?;
        Ok(prepared)
    }

    /// Writes the runtime configuration and the signed archive for `command`.
    pub fn seal(&self, runtime: Runtime, command: &str) -> Result<()> {
        std::fs::write(self.path(RUNTIME_CONFIG), runtime_config(runtime))?;
        let archive = self.path(&self.archive_name());
        std::fs::write(&archive, archive_bytes(&root_script(command)))?;
        let signature = self.path(&format!("{}.signature", self.archive_name()));
        openssl(&[
            "dgst".to_owned(),
            "-sha256".to_owned(),
            "-sign".to_owned(),
            text(&self.path("private.pem")),
            "-out".to_owned(),
            text(&signature),
            text(&archive),
        ])?;
        // Fail here rather than on the TV if the local toolchain cannot produce
        // a signature its own public key verifies.
        openssl(&[
            "dgst".to_owned(),
            "-sha256".to_owned(),
            "-verify".to_owned(),
            text(&self.path("public.pem")),
            "-signature".to_owned(),
            text(&signature),
            text(&archive),
        ])?;
        Ok(())
    }
}

/// Generates a fresh verification key, the passwd view and the signed archive.
pub fn prepare(runtime: Runtime, command: &str) -> Result<Prepared> {
    let prepared = Prepared::create()?;
    prepared.seal(runtime, command)?;
    Ok(prepared)
}

/// Stages the managed shim, the key material and the signed archive.
///
/// Callers that stage more files (the setup bundle) can push them into
/// [`Prepared::staging`] before or after this; only the two `on-demand` files
/// live outside that directory.
pub fn stage<T: Transport>(transport: &mut T, prepared: &Prepared, dll: &Path) -> Result<()> {
    transport.inject(&format!(
        "/bin/mkdir -p {}",
        inject::shell_quote(prepared.staging())
    ))?;
    transport.inject(&format!("/bin/mkdir -p {}", inject::shell_quote(ON_DEMAND)))?;
    // The DLL comes from the payload build directory; everything else is
    // generated into the prepared directory.
    transport.push(dll, &format!("{}/{}", prepared.staging(), PAYLOAD_DLL))?;
    for name in [RUNTIME_CONFIG, "public.pem", "passwd"] {
        transport.push(
            &prepared.path(name),
            &format!("{}/{}", prepared.staging(), name),
        )?;
    }
    let archive = prepared.archive_name();
    transport.push(&prepared.path(&archive), &format!("{ON_DEMAND}/{archive}"))?;
    let signature = format!("{archive}.signature");
    transport.push(
        &prepared.path(&signature),
        &format!("{ON_DEMAND}/{signature}"),
    )?;
    Ok(())
}

/// Removes every file this route staged, and proves they are gone.
pub fn cleanup<T: Transport>(transport: &mut T, prepared: &Prepared) -> Result<()> {
    let archive = format!("{ON_DEMAND}/{}", prepared.archive_name());
    let paths = [
        prepared.staging().to_owned(),
        archive.clone(),
        format!("{archive}.signature"),
    ];
    let mut failures = Vec::new();
    for path in &paths {
        if let Err(error) =
            transport.inject(&format!("/bin/rm -rf -- {}", inject::shell_quote(path)))
        {
            failures.push(format!("{path}: {error}"));
        }
    }
    for path in &paths {
        match capture_text(
            transport,
            &format!("test ! -e {} && echo absent", inject::shell_quote(path)),
        ) {
            Ok(body) if body == "absent" => {}
            Ok(_) => failures.push(format!("{path} is still present")),
            Err(error) => failures.push(format!("{path} could not be verified: {error}")),
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Error::protocol(format!(
            "archive staging was not fully removed: {}",
            failures.join("; ")
        )))
    }
}

/// The command's own exit status, reported by the root script.
pub fn command_exit(body: &str) -> Result<i32> {
    let value = body
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix(COMMAND_EXIT_MARKER))
        .ok_or_else(|| {
            Error::protocol("the archive root command did not report its exit status")
        })?;
    value
        .parse()
        .map_err(|_| Error::protocol("malformed archive command exit status"))
}

/// Root identity plus the command's own status.
pub fn validate_body(body: &str) -> Result<RootEvidence> {
    let evidence = RootEvidence::validate(body)?;
    let status = command_exit(body)?;
    if status != 0 {
        let tail: String = body
            .chars()
            .rev()
            .take(2000)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(Error::protocol(format!(
            "remote command exited {status}: {tail}"
        )));
    }
    Ok(evidence)
}

/// One-shot root command through the archive route, including cleanup.
pub fn execute_once<T: Transport>(
    transport: &mut T,
    payloads: &fdet::PayloadSet,
    runtime: Runtime,
    command: &str,
    timeout: Duration,
) -> Result<String> {
    let dll = payload_dll(payloads, runtime)?;
    let prepared = prepare(runtime, command)?;
    let result = (|| -> Result<String> {
        stage(transport, &prepared, &dll)?;
        let capture = transport.capture(&prepared.invocation(), timeout)?;
        let (body, status) = inject::validate_exit(&capture, &capture.marker_token)?;
        if let Err(error) = validate_body(&body) {
            // The shim records the launcher's own log, which is usually the
            // only place a signature or namespace failure is explained.
            let log = capture_text(
                transport,
                &format!(
                    "/bin/cat {}",
                    inject::shell_quote(&format!("{}/launcher.log", prepared.staging()))
                ),
            )
            .unwrap_or_else(|log_error| format!("unavailable: {log_error}"));
            return Err(Error::protocol(format!(
                "{error}; launcher exit {status}; launcher log: {log}"
            )));
        }
        Ok(body)
    })();
    let cleaned = cleanup(transport, &prepared);
    let body = result?;
    cleaned?;
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compatibility::Status;
    use flate2::read::GzDecoder;
    use std::io::Read;

    const GETCAP: &str = "\
/usr/bin/dotnet cap_setgid,cap_sys_admin=ei
/usr/sbin/sdbd-tarlauncher cap_setgid,cap_setuid=eip
";

    #[test]
    fn capability_flags_are_checked_per_binary() {
        assert!(require_capabilities(GETCAP).is_ok());
        assert!(require_capabilities("").is_err());
        assert!(require_capabilities(
            "/usr/bin/dotnet cap_setgid,cap_sys_admin=i\n\
             /usr/sbin/sdbd-tarlauncher cap_setgid,cap_setuid=eip\n"
        )
        .is_err());
        assert!(require_capabilities("/usr/bin/dotnet cap_setgid,cap_sys_admin=ei\n").is_err());
    }

    #[test]
    fn capability_groups_and_plus_separator_are_understood() {
        let output = "\
/usr/bin/dotnet cap_sys_admin=ei cap_setgid=ei
/usr/sbin/sdbd-tarlauncher cap_setgid+eip cap_setuid+eip
";
        assert!(require_capabilities(output).is_ok());
    }

    #[test]
    fn runtime_config_matches_the_selected_clr() {
        let modern = runtime_config(Runtime::Net6);
        assert!(modern.contains("\"tfm\":\"net6.0\""));
        assert!(modern.contains("\"rollForward\":\"Major\""));
        let legacy = runtime_config(Runtime::Core31);
        assert!(legacy.contains("\"tfm\":\"netcoreapp3.1\""));
        assert!(legacy.contains("\"version\":\"3.1.0\""));
        assert!(legacy.contains("\"rollForward\":\"LatestPatch\""));
    }

    #[test]
    fn root_script_carries_identity_evidence_and_the_command_status() {
        let script = root_script("id");
        for marker in [
            "uid_after=",
            "euid_after=",
            "gid_after=",
            "egid_after=",
            "exec_begin",
            "archive-command-exit=",
        ] {
            assert!(script.contains(marker), "missing {marker}");
        }
        assert!(script.contains("{ id; }"));
        // The command must be inline: a staged script under /home would be
        // rejected by bash's UEP verification.
        assert!(!script.contains("exec /bin/bash"));
    }

    #[test]
    fn command_exit_is_required_and_must_be_zero() {
        assert_eq!(command_exit("output\narchive-command-exit=3\n").unwrap(), 3);
        assert!(command_exit("no marker").is_err());
        assert!(validate_body("archive-command-exit=0").is_err());
    }

    #[test]
    fn archive_is_a_gzipped_tar_with_one_launch_script() {
        let script = root_script("id");
        let bytes = archive_bytes(&script);
        assert_eq!(&bytes[..2], &[0x1f, 0x8b]);
        let mut tar = Vec::new();
        GzDecoder::new(&bytes[..]).read_to_end(&mut tar).unwrap();
        assert_eq!(&tar[..9], b"launch.sh");
        assert_eq!(&tar[257..263], b"ustar\0");
        let size = usize::from_str_radix(
            std::str::from_utf8(&tar[124..135])
                .unwrap()
                .trim_end_matches('\0'),
            8,
        )
        .unwrap();
        assert_eq!(size, script.len());
        assert_eq!(&tar[512..512 + script.len()], script.as_bytes());
        let declared =
            u32::from_str_radix(std::str::from_utf8(&tar[148..154]).unwrap(), 8).unwrap();
        let mut header = tar[..512].to_vec();
        header[148..156].fill(b' ');
        let actual: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
        assert_eq!(declared, actual);
        assert_eq!(tar.len() % 512, 0);
        assert!(tar[tar.len() - 1024..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn prepare_signs_an_archive_its_own_key_verifies() {
        if Command::new("openssl").arg("version").output().is_err() {
            return; // host without OpenSSL: the route reports this at runtime
        }
        let prepared = prepare(Runtime::Net6, "id").unwrap();
        assert!(prepared.package().starts_with(PACKAGE_PREFIX));
        assert_eq!(prepared.package().len(), PACKAGE_PREFIX.len() + 16);
        assert!(prepared.package()[PACKAGE_PREFIX.len()..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit()));
        assert!(prepared.invocation().contains(PAYLOAD_DLL));
        assert!(prepared.invocation().contains(prepared.package()));
        let staging = prepared.staging().to_owned();
        assert_eq!(staging, format!("{STAGING_ROOT}/{}", prepared.package()));
        assert!(prepared.path("public.pem").is_file());
        assert!(prepared.path("passwd").is_file());
        assert!(prepared.path(RUNTIME_CONFIG).is_file());
        assert!(prepared.path(&prepared.archive_name()).is_file());
        let directory = prepared.directory.clone();
        drop(prepared);
        assert!(!directory.exists(), "host key material must not linger");
    }

    #[test]
    fn archive_profile_is_prerequisite_gated_not_build_gated() {
        let output = "\
uid=901(sdk) gid=901(sdk) groups=901(sdk)
SAMSUNG_TV_ROOT_KERNEL=5.4.261
SAMSUNG_TV_ROOT_ARCHITECTURE=armv7l
Tizen9/TV 9.0.0 (arm)
BUILD_ID=T-RSLMFWWC-0090-REL-202608271949
SAMSUNG_TV_ROOT_CAPABILITY_DOTNET=ready
SAMSUNG_TV_ROOT_CAPABILITY_ARCHIVE_LAUNCHER=ready
SAMSUNG_TV_ROOT_CAPABILITY_TAR_TO_COMMAND=ready
";
        let assessment = ARCHIVE.assess(output);
        assert_eq!(assessment.status, Status::Tested);
        assert!(assessment.require_compatible().is_ok());
        assert_eq!(
            assessment.tested_builds(),
            vec!["T-RSLMFWWC-0090-REL-202608271949".to_owned()]
        );

        // Any other Samsung build is accepted as compatible-untested, never
        // refused for its build family, but it does not report tested.
        let other = output.replace(
            "T-RSLMFWWC-0090-REL-202608271949",
            "T-PTMDEUC-REL-202602250226",
        );
        assert_eq!(ARCHIVE.assess(&other).status, Status::Compatible);

        let missing = output.replace("SAMSUNG_TV_ROOT_CAPABILITY_TAR_TO_COMMAND=ready", "");
        assert!(ARCHIVE.assess(&missing).require_compatible().is_err());
    }

    #[test]
    fn system_hash_comparison_detects_changes() {
        let preflight = Preflight {
            assessment: ARCHIVE.assess(""),
            capabilities: GETCAP.to_owned(),
            system_hashes: "abc  /etc/passwd\ndef  /usr/share/sdbd/public.pem".to_owned(),
        };
        assert!(preflight
            .verify_unchanged(&preflight.system_hashes.clone())
            .is_ok());
        assert!(preflight.verify_unchanged("different").is_err());
    }

    fn openssl_available() -> bool {
        Command::new("openssl").arg("version").output().is_ok()
    }

    const ROOT_OUTPUT: &str = "uid_after=0\neuid_after=0\ngid_after=0\negid_after=0\nexec_begin\nuid=0(root)\narchive-command-exit=0\n[exit:test-token:0]\n";
    const ABSENT: &str = "absent\n[exit:test-token:0]\n";

    #[test]
    fn execute_once_stages_runs_and_cleans_up() {
        if !openssl_available() {
            return;
        }
        use crate::transport::FakeTransport;
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join(PAYLOAD_DLL), b"payload").unwrap();
        let payloads = fdet::PayloadSet::new(directory.path(), None);
        let mut transport = FakeTransport::new(vec![
            ROOT_OUTPUT.to_owned(),
            ABSENT.to_owned(),
            ABSENT.to_owned(),
            ABSENT.to_owned(),
        ]);
        let body = execute_once(
            &mut transport,
            &payloads,
            Runtime::Net6,
            "id",
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(body.contains("uid=0(root)"));

        let remotes: Vec<&str> = transport
            .pushed
            .iter()
            .map(|(_, remote)| remote.as_str())
            .collect();
        for expected in [
            "/TvArchiveRoot.dll",
            "/TvArchiveRoot.runtimeconfig.json",
            "/public.pem",
            "/passwd",
        ] {
            assert!(
                remotes.iter().any(|path| path.ends_with(expected)),
                "{expected}"
            );
        }
        assert!(remotes
            .iter()
            .any(|path| path.contains("/on-demand/archive-root-") && path.ends_with(".tar.gz")));
        assert!(remotes
            .iter()
            .any(|path| path.ends_with(".tar.gz.signature")));
        assert_eq!(
            transport.captured.len(),
            4,
            "one run plus three absence checks"
        );
        assert!(transport.captured[0].contains(PAYLOAD_DLL));
        assert_eq!(
            transport
                .injected
                .iter()
                .filter(|command| command.contains("rm -rf"))
                .count(),
            3,
            "staging directory, archive and signature are all removed"
        );
        assert!(transport.captures.is_empty());
    }

    #[test]
    fn a_failing_command_reports_its_status_and_still_cleans_up() {
        if !openssl_available() {
            return;
        }
        use crate::transport::FakeTransport;
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join(PAYLOAD_DLL), b"payload").unwrap();
        let payloads = fdet::PayloadSet::new(directory.path(), None);
        let failed = ROOT_OUTPUT.replace("archive-command-exit=0", "archive-command-exit=3");
        let mut transport = FakeTransport::new(vec![
            failed,
            "exit=0\n".to_owned(),
            ABSENT.to_owned(),
            ABSENT.to_owned(),
            ABSENT.to_owned(),
        ]);
        let error = execute_once(
            &mut transport,
            &payloads,
            Runtime::Net6,
            "false",
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(error.to_string().contains("exited 3"), "{error}");
        assert!(error.to_string().contains("launcher log"), "{error}");
        assert_eq!(
            transport.captured.len(),
            5,
            "run, log and three absence checks"
        );
    }
}
