//! `tv-setup`: one-shot suite installation; reached as `tv setup`.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use tv_root::compatibility::Route;
use tv_root::setup::{self, SetupOptions};
use tv_root::transport::SdbTransport;
use tv_sdb::Options;

const USAGE: &str = "\
usage: tv-setup [options] <tv>
       tv-setup --uninstall [--purge] [--original-hook <file>] [options] <tv>

  --bundle <dir>       verified setup bundle (default: $TV_SETUP_BUNDLE or ./tv-setup-bundle)
  --key <file>         initial SSH public key to install as setup input
  --uninstall          remove every component, the boot units and the hook
  --purge              with --uninstall: also delete settings, SSH keys and
                       host key, root grants and the on-TV signing CA
  --original-hook <f>  with --uninstall: Samsung's original parseinfo.sh, for
                       a TV whose setup did not keep its own copy
  --route <route>      auto, fdet or archive (default auto)
  --archive-payload-dir <d>         modern .NET 6 archive payload directory
                                    (default: archive/modern in the bundle)
  --archive-legacy-payload-dir <d>  .NET Core 3.1 archive payload directory
                                    (default: archive/legacy in the bundle)
  --timeout <seconds>  overall driver deadline (default 180)
  --verbose            log SDB frame headers to stderr

The host never opens SSH and never keeps a root process alive. The archive route
also needs OpenSSL on the host.";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tv-setup: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args = parse()?;
    let mut transport = SdbTransport::new(&args.target, args.options);
    let mut options = SetupOptions::new(&args.bundle);
    options.key = args.key;
    options.timeout = args.timeout;
    options.uninstall = args.uninstall;
    options.purge = args.purge;
    options.original_hook = args.original_hook;
    options.route = args.route;
    options.archive_payload = args.archive_payload;
    options.archive_legacy = args.archive_legacy;
    let outcome = setup::run(&mut transport, &options).map_err(|error| error.to_string())?;
    if args.uninstall {
        for line in outcome.output.lines() {
            if ["component-removed=", "hook=", "purge="]
                .iter()
                .any(|prefix| line.starts_with(prefix))
            {
                println!("{line}");
            }
        }
        println!("uninstall=ok");
        println!("Reboot the TV to clear what is left in memory (hosts overlay, mounts).");
        return Ok(());
    }
    println!("{}", outcome.assessment.render());
    println!("bundle_sha256={}", outcome.bundle_sha256);
    println!("runtime={}", outcome.runtime.as_str());
    println!("route={}", outcome.route.as_str());
    for package in &outcome.packages {
        println!("component={package}");
    }
    println!("setup=ok");
    // Samsung Home reloads its Apps list only at boot after an install made
    // outside its own store (verified on tv-living).
    println!("Reboot the TV once so Samsung Home lists TV suite under Apps.");
    Ok(())
}

struct Args {
    target: String,
    bundle: PathBuf,
    key: Option<PathBuf>,
    uninstall: bool,
    purge: bool,
    original_hook: Option<PathBuf>,
    route: Route,
    archive_payload: PathBuf,
    archive_legacy: Option<PathBuf>,
    timeout: Duration,
    options: Options,
}

fn parse() -> Result<Args, String> {
    let mut args = std::env::args().skip(1);
    let mut target = None;
    let mut bundle = std::env::var_os("TV_SETUP_BUNDLE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("tv-setup-bundle"));
    let mut key = None;
    let mut uninstall = false;
    let mut purge = false;
    let mut original_hook = None;
    let mut route = Route::Auto;
    let mut archive_payload = std::env::var_os("TV_ARCHIVE_PAYLOAD").map(PathBuf::from);
    let mut archive_legacy = std::env::var_os("TV_ARCHIVE_LEGACY_PAYLOAD").map(PathBuf::from);
    let mut timeout = Duration::from_secs(180);
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--bundle" => bundle = PathBuf::from(args.next().ok_or("--bundle needs a value")?),
            "--key" => key = Some(PathBuf::from(args.next().ok_or("--key needs a value")?)),
            "--uninstall" => uninstall = true,
            "--purge" => purge = true,
            "--original-hook" => {
                original_hook = Some(PathBuf::from(
                    args.next().ok_or("--original-hook needs a value")?,
                ))
            }
            "--route" => {
                let value = args.next().ok_or("--route needs a value")?;
                route = Route::parse(&value)
                    .ok_or_else(|| format!("--route must be auto, fdet or archive, not {value}"))?;
            }
            "--archive-payload-dir" => {
                archive_payload = Some(PathBuf::from(
                    args.next().ok_or("--archive-payload-dir needs a value")?,
                ));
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
    if !uninstall && (purge || original_hook.is_some()) {
        return Err("--purge and --original-hook only apply with --uninstall".into());
    }
    Ok(Args {
        target: target.ok_or("missing <tv>")?,
        archive_payload: archive_payload.unwrap_or_else(|| bundle.join("archive/modern")),
        archive_legacy: archive_legacy.or_else(|| Some(bundle.join("archive/legacy"))),
        bundle,
        key,
        uninstall,
        purge,
        original_hook,
        route,
        timeout,
        options,
    })
}
