//! Recognising a YouTube that started without our flags.
//!
//! Samsung removes the YouTube wrapper from its app list at every boot, so
//! the row that carries Cobalt's flags cannot be patched for a while after
//! power-on. A YouTube started in that window (the remote's key, voice) runs
//! with Samsung's flags until it is closed; Vetro's plugin 0.4.2 restarts it
//! once the row is patched, and so does tv-patchd. This is how the running
//! process is recognised, from `/proc/<pid>/cmdline` (NUL-separated, read as
//! root) rather than from `pgrep`.

/// The Cobalt launcher the wrapper `9Ur5IzDKqV.TizenYouTube` starts.
const LAUNCHER: &str = "com.samsung.tv.cobalt/bin/cobalt_launcher";
/// Samsung's DIAL name for YouTube; another Cobalt app uses another one
/// (`YouTubeTV`, `YouTubeKids`), so it is compared whole.
const DIAL: &str = "--dial_name=YouTube";

/// Whether this command line is Cobalt's launcher for Samsung's YouTube with
/// no `--content` folder at all, i.e. it started with Samsung's flags alone.
///
/// Anything else is left alone: another app, another Cobalt app, an
/// unreadable or empty command line, and any Cobalt with a content folder —
/// ours, or one someone chose on purpose (Vetro's, TizenTube Standalone's).
/// Flags are compared as whole words, whether they arrive as separate
/// arguments or as one argument (the wrapper passes the value whole).
pub fn unpatched(cmdline: &[u8]) -> bool {
    let text = String::from_utf8_lossy(cmdline);
    let words: Vec<&str> = text
        .split(|c: char| c == '\0' || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .collect();
    words.iter().any(|word| word.ends_with(LAUNCHER))
        && words.contains(&DIAL)
        && !words.iter().any(|word| word.starts_with("--content="))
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
    }

    #[test]
    fn leaves_anything_else_alone() {
        // Already patched.
        assert!(!unpatched(&cmdline(&[
            LAUNCHER_PATH,
            "--dial_name=YouTube",
            "--proxy=127.0.0.2:8102,direct:// --content=/opt/usr/home/owner/share/tvs",
        ])));
        // Someone else's content folder, chosen on purpose.
        assert!(!unpatched(&cmdline(&[
            LAUNCHER_PATH,
            "--dial_name=YouTube",
            "--content=/opt/usr/home/owner/share/vyt",
        ])));
        assert!(!unpatched(&cmdline(&[
            LAUNCHER_PATH,
            "--dial_name=YouTube --content=/opt/usr/home/owner/share/tts",
        ])));
        // Other Cobalt apps, including ones whose DIAL name starts with ours.
        assert!(!unpatched(&cmdline(&[
            LAUNCHER_PATH,
            "--dial_name=Netflix",
        ])));
        assert!(!unpatched(&cmdline(&[
            LAUNCHER_PATH,
            "--base_url=https://tv.youtube.com/ --dial_name=YouTubeTV",
        ])));
        assert!(!unpatched(&cmdline(&[
            LAUNCHER_PATH,
            "--dial_name=YouTubeKids",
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
