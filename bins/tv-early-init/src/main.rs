use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;
use tv_early_init::{
    append_evidence, handoff, reboot_kernel, watchdog, HandoffConfig, WatchdogConfig,
    WatchdogOutcome,
};

fn main() {
    let argv: Vec<OsString> = std::env::args_os().collect();
    let mode = argv.get(1).map(|arg| arg.to_string_lossy().into_owned());
    let rest = argv.get(2..).unwrap_or_default();
    let pid1 = std::process::id() == 1;
    match mode.as_deref() {
        Some("watchdog") if !pid1 => {
            let mut config = WatchdogConfig::default();
            if let Err(error) = parse_watchdog(&mut config, rest) {
                fatal_usage(&error);
            }
            run_watchdog(&config)
        }
        // Explicit test mode with overridable paths.
        Some("handoff") => {
            let mut config = HandoffConfig {
                argv: vec![argv[0].clone()],
                ..HandoffConfig::default()
            };
            if let Err(error) = parse_handoff(&mut config, rest) {
                // Exiting PID 1 panics the kernel: fail open with defaults.
                if !pid1 {
                    fatal_usage(&error);
                }
                config = HandoffConfig::default();
            }
            handoff(&config)
        }
        // Production: exec'd as the systemd cover, by init.wrapper (no args) or
        // by daemon-reexec (`--deserialize ...`). Forward argv untouched.
        _ if pid1 => handoff(&HandoffConfig {
            argv,
            ..HandoffConfig::default()
        }),
        _ => fatal_usage("expected handoff or watchdog"),
    }
}

fn run_watchdog(config: &WatchdogConfig) {
    if watchdog(config, |_| {}) == WatchdogOutcome::Booted {
        return;
    }
    if let Err(error) = reboot_kernel() {
        let _ = append_evidence(&config.evidence, &format!("reboot_syscall_failed {error}"));
        std::process::exit(1);
    }
}

fn next_value(args: &[OsString], index: &mut usize, name: &str) -> Result<PathBuf, String> {
    *index += 1;
    let value = args
        .get(*index)
        .ok_or_else(|| format!("{name} needs a value"))?;
    if value.is_empty() {
        return Err(format!("{name} needs a non-empty value"));
    }
    Ok(PathBuf::from(value))
}

fn seconds(args: &[OsString], index: &mut usize, name: &str) -> Result<Duration, String> {
    let value = next_value(args, index, name)?;
    let text = value
        .to_str()
        .ok_or_else(|| format!("{name} is not a number"))?;
    let seconds = text
        .parse::<u64>()
        .map_err(|_| format!("{name} is not a number"))?;
    if seconds == 0 || seconds > 3600 {
        return Err(format!("{name} must be between 1 and 3600"));
    }
    Ok(Duration::from_secs(seconds))
}

fn parse_handoff(config: &mut HandoffConfig, args: &[OsString]) -> Result<(), String> {
    let mut index = 0;
    while index < args.len() {
        let name = args[index].to_string_lossy().into_owned();
        match name.as_str() {
            "--real" => config.real = next_value(args, &mut index, &name)?,
            "--cover" => config.cover = next_value(args, &mut index, &name)?,
            "--policy" => config.policy = next_value(args, &mut index, &name)?,
            "--unit-dir" => config.unit_dir = next_value(args, &mut index, &name)?,
            "--evidence" => config.evidence = next_value(args, &mut index, &name)?,
            "--handoff-marker" => config.handoff_marker = next_value(args, &mut index, &name)?,
            "--hosts-source" => config.hosts_source = next_value(args, &mut index, &name)?,
            "--hosts-file" => config.hosts_file = next_value(args, &mut index, &name)?,
            "--hosts-target" => config.hosts_target = next_value(args, &mut index, &name)?,
            _ => return Err(format!("unknown handoff argument {name}")),
        }
        index += 1;
    }
    Ok(())
}

fn parse_watchdog(config: &mut WatchdogConfig, args: &[OsString]) -> Result<(), String> {
    let mut index = 0;
    while index < args.len() {
        let name = args[index].to_string_lossy().into_owned();
        match name.as_str() {
            "--real" => config.real = next_value(args, &mut index, &name)?,
            "--boot-marker" => config.boot_marker = next_value(args, &mut index, &name)?,
            "--evidence" => config.evidence = next_value(args, &mut index, &name)?,
            "--handoff-secs" => config.handoff_timeout = seconds(args, &mut index, &name)?,
            "--boot-secs" => config.boot_timeout = seconds(args, &mut index, &name)?,
            "--rearm" => {
                let armed = next_value(args, &mut index, &name)?;
                let cache = next_value(args, &mut index, &name)?;
                config.rearm = Some((armed, cache));
            }
            _ => return Err(format!("unknown watchdog argument {name}")),
        }
        index += 1;
    }
    Ok(())
}

fn fatal_usage(error: &str) -> ! {
    eprintln!("tv-early-init: {error}");
    eprintln!(
        "usage: tv-early-init handoff [--real P --cover P --policy P --unit-dir D --evidence P --handoff-marker P --hosts-source P --hosts-file P --hosts-target P]   (test mode; as PID 1 with any other argv: production handoff)\n\
         tv-early-init watchdog [--real P --boot-marker P --evidence P --handoff-secs N --boot-secs N --rearm ARMED CACHE]"
    );
    std::process::exit(2)
}
