//! Recognising a YouTube that started without our flags.
//!
//! Samsung removes the YouTube wrapper from its app list at every boot, so
//! the row that carries Cobalt's flags cannot be patched for a while after
//! power-on. A YouTube started in that window (the remote's key, voice) runs
//! with Samsung's flags until it is closed; Vetro's plugin 0.4.2 restarts it
//! once the row is patched, and so does tv-patchd. This is how the running
//! process is recognised, from `/proc/<pid>/cmdline` (NUL-separated, read as
//! root) rather than from `pgrep`.

use crate::row;

/// The Cobalt launcher the wrapper `9Ur5IzDKqV.TizenYouTube` starts.
const LAUNCHER: &str = "com.samsung.tv.cobalt/bin/cobalt_launcher";
/// Samsung's DIAL name for YouTube; another Cobalt app uses another one.
const DIAL: &str = "dial_name=YouTube";

/// Whether this command line is Cobalt's launcher for Samsung's YouTube and
/// lacks our `--content` folder, i.e. it started with Samsung's flags alone.
///
/// Anything else — another app, an unreadable or empty command line, a
/// Cobalt that already carries our folder — is left alone. A Cobalt pointed
/// at someone else's folder (Vetro's, TizenTube Standalone's) counts as
/// unpatched: only ours is served and trusted.
pub fn unpatched(cmdline: &[u8]) -> bool {
    let args: Vec<String> = cmdline
        .split(|byte| *byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    if args.is_empty() {
        return false;
    }
    let ours = format!("--content={}", row::CONTENT);
    args.iter().any(|arg| arg.contains(LAUNCHER))
        && args.iter().any(|arg| arg.contains(DIAL))
        && !args.iter().any(|arg| arg.contains(&ours))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAUNCHER_PATH: &str = "/usr/apps/com.samsung.tv.cobalt/bin/cobalt_launcher";
    const STOCK: &str =
        "--base_url=https://www.youtube.com/tv --dial_name=YouTube --use_eden --start_frag=#start";

    /// `/proc/<pid>/cmdline`: NUL after every argument.
    fn cmdline(args: &[&str]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for arg in args {
            bytes.extend_from_slice(arg.as_bytes());
            bytes.push(0);
        }
        bytes
    }

    #[test]
    fn spots_an_unpatched_youtube() {
        // The wrapper passes the whole value as one argument.
        assert!(unpatched(&cmdline(&[LAUNCHER_PATH, STOCK])));
        // Or the flags arrive as separate arguments.
        assert!(unpatched(&cmdline(&[
            LAUNCHER_PATH,
            "--base_url=https://www.youtube.com/tv",
            "--dial_name=YouTube",
        ])));
        // Someone else's content folder is not ours: still unpatched.
        assert!(unpatched(&cmdline(&[
            LAUNCHER_PATH,
            "--dial_name=YouTube",
            "--content=/opt/usr/home/owner/share/vyt",
        ])));
    }

    #[test]
    fn leaves_anything_else_alone() {
        // Already patched.
        assert!(!unpatched(&cmdline(&[
            LAUNCHER_PATH,
            "--dial_name=YouTube",
            "--proxy=127.0.0.2:8102,direct:// --content=/opt/usr/home/owner/share/tvs",
        ])));
        // Another Cobalt app.
        assert!(!unpatched(&cmdline(&[
            LAUNCHER_PATH,
            "--dial_name=Netflix",
        ])));
        // Not the Cobalt launcher.
        assert!(!unpatched(&cmdline(&[
            "/usr/bin/app_launcher",
            "--dial_name=YouTube",
        ])));
        // Empty, truncated or garbage.
        assert!(!unpatched(b""));
        assert!(!unpatched(b"\0\0\0"));
        assert!(!unpatched(&cmdline(&[LAUNCHER_PATH])));
        assert!(!unpatched(&[0xff, 0xfe, 0x00, 0x01]));
        // The launcher's own use: a PID argument, no dial name.
        assert!(!unpatched(&cmdline(&[LAUNCHER_PATH, "--pid=42"])));
    }
}
