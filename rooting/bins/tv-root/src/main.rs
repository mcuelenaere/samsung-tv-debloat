//! `tv-root`: one-shot root acquisition; reached as `tv root`.
//!
//! There is no interactive shell, agent, discovery or host SSH. Each command
//! stages a managed payload, executes one root command and cleans up.
//!
//! Two routes are available. `fdet` is the QN90B/PontusM physical-memory
//! exploit. `archive` uses Samsung's signed-archive launcher and only needs
//! capability-bearing Samsung binaries, so it covers TVs without an FDET
//! device. `auto` keeps FDET on builds its profile accepts and falls back to
//! the archive route elsewhere.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use tv_root::archive::{self, Selection};
use tv_root::compatibility::{Route, QN90B};
use tv_root::fdet::{self, PayloadSet, RootEvidence, Runtime};
use tv_root::inject;
use tv_root::transport::{SdbTransport, Transport};
use tv_sdb::Options;

const USAGE: &str = "\
usage: tv-root [options] <tv> --command <command>
       tv-root [options] <tv> --check

  --command <command>       one command to run as UID 0 (required to execute)
  --check                   print the compatibility fingerprints only
  --route <route>           auto, fdet or archive (default auto)
  --payload-dir <dir>       modern .NET 6 FDET payload directory
  --legacy-payload-dir <d>  optional .NET Core 3.1 FDET payload directory
  --archive-payload-dir <d> modern .NET 6 archive payload directory
  --archive-legacy-payload-dir <d>  optional .NET Core 3.1 archive payload directory
  --timeout <seconds>       overall command deadline (default 60)
  --verbose                 log SDB frame headers to stderr

The FDET payload directory must contain FdetProbe.dll and
FdetProbe.runtimeconfig.json. TV_FDET_PAYLOAD supplies the default path.

The archive payload directory must contain TvArchiveRoot.dll; its runtime
configuration is generated per target. TV_ARCHIVE_PAYLOAD supplies the default
path. The archive route also needs OpenSSL on the host to generate and sign a
fresh verification key.";

struct Args {
    target: String,
    command: Option<String>,
    check: bool,
    route: Route,
    payload: PathBuf,
    legacy: Option<PathBuf>,
    archive_payload: PathBuf,
    archive_legacy: Option<PathBuf>,
    timeout: Duration,
    options: Options,
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("tv-root: {error}");
            ExitCode::from(1)
        }
    }
}

fn run() -> Result<u8, String> {
    let args = parse()?;
    let mut transport = SdbTransport::new(&args.target, args.options.clone());
    transport
        .require_shell_injection()
        .map_err(|error| error.to_string())?;

    let capture = transport
        .capture(&QN90B.probe_command(), Duration::from_secs(30))
        .map_err(|error| error.to_string())?;
    let (body, _) = inject::validate_exit(&capture, &capture.marker_token)
        .map_err(|error| error.to_string())?;
    if body.trim().is_empty() {
        return Err("preflight callback connected but returned no output".into());
    }
    let assessment = QN90B.assess(&body);
    if args.check {
        check(&args, &mut transport, &assessment)?;
        return Ok(0);
    }

    match archive::select(&mut transport, args.route, &assessment)
        .map_err(|error| error.to_string())?
    {
        Selection::Fdet => run_fdet(&args, &mut transport),
        Selection::Archive(preflight) => run_archive(&args, &mut transport, &preflight),
    }
}

fn check(
    args: &Args,
    transport: &mut SdbTransport,
    assessment: &tv_root::compatibility::Assessment,
) -> Result<(), String> {
    println!("{}", assessment.render());
    match archive::preflight(transport) {
        Ok(preflight) => {
            println!("{}", preflight.assessment.render());
            match preflight.require_ready() {
                Ok(()) => println!("archive capabilities: ready"),
                Err(error) => println!("archive capabilities: {error}"),
            }
            println!("{}", preflight.capabilities.trim());
        }
        Err(error) => return Err(format!("archive preflight: {error}")),
    }
    if args.route != Route::Auto {
        println!("requested route={}", args.route.as_str());
    }
    Ok(())
}

fn run_fdet(args: &Args, transport: &mut SdbTransport) -> Result<u8, String> {
    let runtime = select_runtime(transport)?;
    let payloads = PayloadSet::new(&args.payload, args.legacy.clone());
    let (dll, config) = payloads.files(runtime).map_err(|error| error.to_string())?;
    let remote = format!(
        "/home/owner/share/tmp/sdk_tools/tv-root-{}",
        inject::random_hex(8).map_err(|error| error.to_string())?
    );
    transport
        .inject(&format!("/bin/mkdir -p {}", inject::shell_quote(&remote)))
        .map_err(|error| error.to_string())?;
    let result = (|| -> Result<String, String> {
        transport
            .push(&dll, &format!("{remote}/FdetProbe.dll"))
            .map_err(|error| error.to_string())?;
        transport
            .push(&config, &format!("{remote}/FdetProbe.runtimeconfig.json"))
            .map_err(|error| error.to_string())?;
        let invocation = fdet::invocation(
            &format!("{remote}/FdetProbe.dll"),
            args.command.as_deref().unwrap_or("id"),
        )
        .map_err(|error| error.to_string())?;
        let capture = transport
            .capture(&invocation, args.timeout)
            .map_err(|error| error.to_string())?;
        let (body, status) = inject::validate_exit(&capture, &capture.marker_token)
            .map_err(|error| error.to_string())?;
        if status != 0 {
            let tail: String = body
                .chars()
                .rev()
                .take(2000)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            return Err(format!("remote command exited {status}: {tail}"));
        }
        RootEvidence::validate(&body).map_err(|error| error.to_string())?;
        Ok(body)
    })();
    let _ = transport.inject(&format!("/bin/rm -rf -- {}", inject::shell_quote(&remote)));
    let body = result?;
    println!("{body}");
    Ok(0)
}

fn run_archive(
    args: &Args,
    transport: &mut SdbTransport,
    preflight: &archive::Preflight,
) -> Result<u8, String> {
    let runtime = select_runtime(transport)?;
    let payloads = PayloadSet::new(&args.archive_payload, args.archive_legacy.clone());
    let command = args.command.as_deref().unwrap_or("id");
    let body = archive::execute_once(transport, &payloads, runtime, command, args.timeout)
        .map_err(|error| error.to_string())?;
    // The route bind-mounts two system files inside a private namespace; prove
    // that nothing on the TV itself changed.
    preflight
        .verify_system_files(transport)
        .map_err(|error| error.to_string())?;
    println!("{body}");
    Ok(0)
}

fn select_runtime(transport: &mut SdbTransport) -> Result<Runtime, String> {
    let capture = transport
        .capture(fdet::ACTIVE_RUNTIME_PROBE, Duration::from_secs(15))
        .map_err(|error| error.to_string())?;
    let (body, _) = inject::validate_exit(&capture, &capture.marker_token)
        .map_err(|error| error.to_string())?;
    Ok(fdet::runtime_from_output(&body))
}

fn parse() -> Result<Args, String> {
    let mut args = std::env::args().skip(1);
    let mut target = None;
    let mut command = None;
    let mut check = false;
    let mut route = Route::Auto;
    let mut payload = std::env::var_os("TV_FDET_PAYLOAD")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("rooting/payloads/fdet/out/modern"));
    let mut legacy = std::env::var_os("TV_FDET_LEGACY_PAYLOAD")
        .map(PathBuf::from)
        .or_else(|| {
            let path = PathBuf::from("rooting/payloads/fdet/out/legacy");
            path.is_dir().then_some(path)
        });
    let mut archive_payload = std::env::var_os("TV_ARCHIVE_PAYLOAD")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("rooting/payloads/archive/out/modern"));
    let mut archive_legacy = std::env::var_os("TV_ARCHIVE_LEGACY_PAYLOAD")
        .map(PathBuf::from)
        .or_else(|| {
            let path = PathBuf::from("rooting/payloads/archive/out/legacy");
            path.is_dir().then_some(path)
        });
    let mut timeout = Duration::from_secs(60);
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--command" => {
                command = Some(args.next().ok_or("--command needs a value")?);
            }
            "--check" => check = true,
            "--route" => {
                let value = args.next().ok_or("--route needs a value")?;
                route = Route::parse(&value)
                    .ok_or_else(|| format!("--route must be auto, fdet or archive, not {value}"))?;
            }
            "--payload-dir" => {
                payload = PathBuf::from(args.next().ok_or("--payload-dir needs a value")?);
            }
            "--legacy-payload-dir" => {
                legacy = Some(PathBuf::from(
                    args.next().ok_or("--legacy-payload-dir needs a value")?,
                ));
            }
            "--archive-payload-dir" => {
                archive_payload =
                    PathBuf::from(args.next().ok_or("--archive-payload-dir needs a value")?);
            }
            "--archive-legacy-payload-dir" => {
                archive_legacy = Some(PathBuf::from(
                    args.next()
                        .ok_or("--archive-legacy-payload-dir needs a value")?,
                ));
            }
            "--timeout" => {
                let seconds = args
                    .next()
                    .ok_or("--timeout needs a value")?
                    .parse::<f64>()
                    .map_err(|_| "--timeout needs seconds")?;
                if seconds <= 0.0 {
                    return Err("--timeout must be positive".into());
                }
                timeout = Duration::from_secs_f64(seconds);
            }
            "--verbose" => options.verbose = true,
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            other => {
                if target.is_some() {
                    return Err(format!("unexpected argument {other:?}"));
                }
                target = Some(other.to_owned());
            }
        }
    }
    let target = target.ok_or("missing <tv>")?;
    if !check && command.is_none() {
        return Err("give --command <command> or --check".into());
    }
    Ok(Args {
        target,
        command,
        check,
        route,
        payload,
        legacy,
        archive_payload,
        archive_legacy,
        timeout,
        options,
    })
}
