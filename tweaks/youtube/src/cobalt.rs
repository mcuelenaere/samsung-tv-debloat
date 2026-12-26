//! Recognising a YouTube that started without our flags.
//!
//! Samsung removes the YouTube wrapper from its app list at every boot, so
//! the row that carries Cobalt's flags cannot be patched for a while after
//! power-on. A YouTube started in that window (the remote's key, voice) runs
//! with Samsung's flags until it is closed; Vetro's plugin 0.4.2 restarts it
//! once the row is patched, and so does tv-patchd. This is how the running
//! process is recognised, from `/proc/<pid>/cmdline` (NUL-separated, read as
//! root) rather than from `pgrep`.
//!
//! The flags are not plain arguments there. AUL passes the launch bundle as
//! argument pairs, each key followed by its entry base64-encoded, so the
//! flags sit in the entry after `USERDATA` (seen on an S95B, 2026-11-29).

use base64::{engine::general_purpose::STANDARD, Engine};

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
pub fn unpatched(cmdline: &[u8]) -> bool {
    let args: Vec<&[u8]> = cmdline.split(|byte| *byte == 0).collect();
    // argv[0], so a shell whose command line names the launcher is not it.
    if !args
        .first()
        .is_some_and(|program| program.ends_with(LAUNCHER.as_bytes()))
    {
        return false;
    }
    let Some(flags) = userdata(&args) else {
        return false;
    };
    let words: Vec<&str> = flags.split_whitespace().collect();
    words.contains(&DIAL) && !words.iter().any(|word| word.starts_with("--content="))
}

/// The `USERDATA` value from the launch bundle: the argument after the key,
/// base64 of `u32 size, u32 type, u32 key length, key NUL, u32 value length,
/// value NUL` (little-endian).
fn userdata(args: &[&[u8]]) -> Option<String> {
    let at = args.iter().position(|arg| *arg == b"USERDATA")?;
    let entry = STANDARD.decode(args.get(at + 1)?).ok()?;
    let length = |at: usize| -> Option<usize> {
        Some(u32::from_le_bytes(entry.get(at..at + 4)?.try_into().ok()?) as usize)
    };
    let value_at = 12usize.checked_add(length(8)?)?;
    let start = value_at.checked_add(4)?;
    let value = entry.get(start..start.checked_add(length(value_at)?)?)?;
    Some(
        String::from_utf8_lossy(value)
            .trim_end_matches('\0')
            .to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAUNCHER_PATH: &str = "/usr/apps/com.samsung.tv.cobalt/bin/cobalt_launcher";
    /// `USERDATA` entries read from tv-living's `/proc` on 2026-11-29: a
    /// YouTube started with Samsung's flags, and one started with ours.
    const STOCK_ENTRY: &str = "cwAAAAEEAAAJAAAAVVNFUkRBVEEAWgAAACAtLWJhc2VfdXJsPWh0dHBzOi8vd3d3LnlvdXR1YmUuY29tL3R2IC0tZGlhbF9uYW1lPVlvdVR1YmUgLS11c2VfZWRlbiAtLXN0YXJ0X2ZyYWc9I3N0YXJ0AA==";
    const PATCHED_ENTRY: &str = "lQAAAAEEAAAJAAAAVVNFUkRBVEEAfAAAAC0tZGlhbF9uYW1lPVlvdVR1YmUgLS11c2VfZWRlbiAtLXN0YXJ0X2ZyYWc9I3N0YXJ0IC0tcHJveHk9MTI3LjAuMC4yOjgxMDIsZGlyZWN0Oi8vIC0tY29udGVudD0vb3B0L3Vzci9ob21lL293bmVyL3NoYXJlL3R2cwA=";

    /// A bundle entry as AUL encodes it.
    fn entry(flags: &str) -> String {
        let key = b"USERDATA\0";
        let value = format!("{flags}\0");
        let mut bytes = Vec::new();
        let size = 16 + key.len() + value.len();
        for number in [size, 0x0401, key.len()] {
            bytes.extend_from_slice(&(number as u32).to_le_bytes());
        }
        bytes.extend_from_slice(key);
        bytes.extend_from_slice(&(value.len() as u32).to_le_bytes());
        bytes.extend_from_slice(value.as_bytes());
        STANDARD.encode(bytes)
    }

    /// `/proc/<pid>/cmdline` of the launcher: NUL after every argument, the
    /// bundle as key/value pairs around `USERDATA`.
    fn cmdline(program: &str, userdata: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        for arg in [
            program,
            "`zaybxcwdveuftgsh`",
            "__AUL_STARTTIME__",
            "MAAAAAEEAAASAAAAX19BVUxfU1RBUlRUSU1FX18ADgAAADg4Ny84MzgxNDMyOTYA",
            "USERDATA",
            userdata,
            "__APP_SVC_PKG_NAME__",
            "PgAAAAEEAAAVAAAAX19BUFBfU1ZDX1BLR19OQU1FX18AGQAAAGNvbS5zYW1zdW5nLnR2LmNvYmFsdC15dAA=",
        ] {
            bytes.extend_from_slice(arg.as_bytes());
            bytes.push(0);
        }
        bytes
    }

    #[test]
    fn reads_the_flags_from_the_bundle() {
        let args = |line: &[u8]| -> Option<String> {
            userdata(&line.split(|byte| *byte == 0).collect::<Vec<_>>())
        };
        assert_eq!(
            args(&cmdline(LAUNCHER_PATH, STOCK_ENTRY)).as_deref(),
            Some(" --base_url=https://www.youtube.com/tv --dial_name=YouTube --use_eden --start_frag=#start")
        );
        // The test encoder matches what the TV wrote.
        assert_eq!(
            entry(&args(&cmdline(LAUNCHER_PATH, PATCHED_ENTRY)).unwrap()),
            PATCHED_ENTRY
        );
    }

    #[test]
    fn spots_an_unpatched_youtube() {
        assert!(unpatched(&cmdline(LAUNCHER_PATH, STOCK_ENTRY)));
        assert!(unpatched(&cmdline(
            LAUNCHER_PATH,
            &entry("--dial_name=YouTube --use_eden")
        )));
    }

    #[test]
    fn leaves_anything_else_alone() {
        // Already patched.
        assert!(!unpatched(&cmdline(LAUNCHER_PATH, PATCHED_ENTRY)));
        // Someone else's content folder, chosen on purpose.
        assert!(!unpatched(&cmdline(
            LAUNCHER_PATH,
            &entry("--dial_name=YouTube --content=/opt/usr/home/owner/share/vyt")
        )));
        // Other Cobalt apps, including ones whose DIAL name starts with ours.
        for flags in [
            "--dial_name=Netflix",
            "--base_url=https://tv.youtube.com/ --dial_name=YouTubeTV",
            "--dial_name=YouTubeKids",
        ] {
            assert!(
                !unpatched(&cmdline(LAUNCHER_PATH, &entry(flags))),
                "{flags}"
            );
        }
        // Not the Cobalt launcher, though its command line names it (a shell).
        assert!(!unpatched(&cmdline("bash", STOCK_ENTRY)));
        let mut shell = cmdline("bash", STOCK_ENTRY);
        shell.extend_from_slice(LAUNCHER_PATH.as_bytes());
        assert!(!unpatched(&shell));
        // Flags as plain words are not where AUL puts them.
        assert!(!unpatched(
            format!("{LAUNCHER_PATH}\0--dial_name=YouTube\0").as_bytes()
        ));
        // Empty, truncated or garbage bundles.
        assert!(!unpatched(b""));
        assert!(!unpatched(b"\0\0\0"));
        assert!(!unpatched(format!("{LAUNCHER_PATH}\0").as_bytes()));
        assert!(!unpatched(
            format!("{LAUNCHER_PATH}\0USERDATA\0").as_bytes()
        ));
        assert!(!unpatched(&cmdline(LAUNCHER_PATH, "not base64!")));
        assert!(!unpatched(&cmdline(LAUNCHER_PATH, "/////w==")));
        assert!(!unpatched(&cmdline(LAUNCHER_PATH, &STOCK_ENTRY[..40])));
    }
}
