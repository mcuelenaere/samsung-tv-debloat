//! `tv package <tv> ...`: run the TV's installed `tv-pkg` as root over SSH.
//!
//! `tv-pkg` manages the TV's own files and services, so it only runs there.
//! UEP refuses unsigned ELFs under `/opt`, and Tizen 9 also refuses copies in
//! `/run`. So, like the setup driver, the remote script starts it in a
//! transient unit that sees `/opt/tv-suite/bin` read-only below `/run/opt`.
//! For `install`/`verify`, the local `.tvpkg` is streamed over SSH's stdin
//! into a private `/run` directory.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::process::{Command, Stdio};

const USAGE: &str = "\
usage: tv package [user@]<tv> <command> [arguments...]

  list [--json]
  status <component-id> [--json]
  install <local.tvpkg> [--json]
  verify <local.tvpkg> [--json]
  remove <component-id> [--json]

Runs the TV's installed tv-pkg over SSH, as `ssh root@<tv>` unless a user is
given. Needs a TV set up with `tv setup` and an SSH key it accepts.";

/// Where the `tv-pkg` component installs the binary on the TV.
pub const REMOTE_TV_PKG: &str = "/opt/tv-suite/bin/tv-pkg";
/// Starts a program that finds the suite's own programs (`tv-pkg`, `tv-authd`,
/// packages' undo commands) where UEP lets them run. The same call as
/// `privileged` in the setup driver.
const UNIT: &str = "systemd-run --quiet --wait --pipe --collect \
     -p SmackProcessLabel=System::Privileged \
     -p BindReadOnlyPaths=/opt/tv-suite/bin:/run/opt/tv-suite/bin \
     -p BindReadOnlyPaths=-/opt/tv-auth:/run/opt/tv-auth";
/// Parent of the private per-run directory on the TV.
pub const REMOTE_RUN: &str = "/run";

pub fn run(args: &[OsString]) -> io::Result<u8> {
    let args: Vec<String> = args
        .iter()
        .map(|arg| {
            arg.to_str().map(str::to_owned).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "argument is not valid UTF-8")
            })
        })
        .collect::<io::Result<_>>()?;
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{USAGE}");
        return Ok(0);
    }
    if args.len() < 2 {
        eprintln!("{USAGE}");
        return Ok(2);
    }
    let target = &args[0];
    let destination = if target.contains('@') {
        target.clone()
    } else {
        format!("root@{target}")
    };
    let (script, upload) = remote_script(&args[1..]);
    let stdin = match upload {
        Some(path) => Stdio::from(File::open(path).map_err(|error| {
            io::Error::new(error.kind(), format!("cannot read {path}: {error}"))
        })?),
        None => Stdio::null(),
    };
    let status = Command::new("ssh")
        .args(["-T", &destination, &script])
        .stdin(stdin)
        .status()
        .map_err(|error| io::Error::new(error.kind(), format!("cannot run ssh: {error}")))?;
    Ok(status.code().map_or(1, |code| code.clamp(0, 255) as u8))
}

/// Builds the remote shell script, and returns the local file `install` or
/// `verify` names, which the script reads from stdin.
fn remote_script(args: &[String]) -> (String, Option<&str>) {
    let command = args.iter().find(|arg| !arg.starts_with('-'));
    let takes_file = matches!(command.map(String::as_str), Some("install" | "verify"));
    let mut upload = None;
    let mut seen_command = false;
    let mut words = Vec::new();
    for arg in args {
        if takes_file && seen_command && upload.is_none() && !arg.starts_with('-') {
            upload = Some(arg.as_str());
            words.push("\"$dir/package.tvpkg\"".to_owned());
            continue;
        }
        seen_command |= !arg.starts_with('-');
        words.push(shell_quote(arg));
    }
    let receive = if upload.is_some() {
        "cat > \"$dir/package.tvpkg\" || { rm -rf \"$dir\"; exit 1; }\n"
    } else {
        ""
    };
    let script = format!(
        "src={REMOTE_TV_PKG}\n\
         [ -x \"$src\" ] || {{ echo \"tv-pkg is not installed on this TV; run tv setup first\" >&2; exit 127; }}\n\
         dir=$(mktemp -d {REMOTE_RUN}/tv-package.XXXXXX) || exit 1\n\
         {receive}\
         {UNIT} /bin/sh -c 'exec \"$0\" \"$@\"' \"/run$src\" {} </dev/null\n\
         rc=$?\n\
         rm -rf \"$dir\"\n\
         exit $rc\n",
        words.join(" ")
    );
    (script, upload)
}

fn shell_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn install_streams_the_local_file() {
        let args = strings(&["install", "./my pkg.tvpkg", "--json"]);
        let (script, upload) = remote_script(&args);
        assert_eq!(upload, Some("./my pkg.tvpkg"));
        assert!(script.contains("cat > \"$dir/package.tvpkg\""), "{script}");
        assert!(
            script.contains("\"/run$src\" 'install' \"$dir/package.tvpkg\" '--json'"),
            "{script}"
        );
    }

    #[test]
    fn other_commands_quote_every_argument() {
        let args = strings(&["status", "it's"]);
        let (script, upload) = remote_script(&args);
        assert_eq!(upload, None);
        assert!(!script.contains("cat >"), "{script}");
        assert!(
            script.contains("\"/run$src\" 'status' 'it'\\''s'"),
            "{script}"
        );
    }
}
