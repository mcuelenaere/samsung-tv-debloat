//! Has Samsung's YouTube trust our CA. It is Cobalt, which has a folder of
//! CAs of its own. Cobalt also updates itself: each version it downloaded is
//! in the owner's home, and it starts the newest one that works, or the one
//! that is part of the TV. So all of them get the CA.

use base64::{engine::general_purpose::STANDARD, Engine};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The app, for `app_launcher`.
pub const APP: &str = "com.samsung.tv.cobalt-yt";
/// Name of the CA. Cobalt finds a CA by its file name, a hash of this
/// (`openssl x509 -subject_hash`).
pub const CA: &str = "tv-suite YouTube CA";
const CA_FILE: &str = "533a4fb5.0";
/// A version's CAs, and its code.
const CERTIFICATES: &str = "content/ssl/certs";

/// Versions in `data` that are unpacked far enough to have CAs.
fn downloaded(data: &Path) -> Vec<PathBuf> {
    fs::read_dir(data)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let number = name.to_str().and_then(|n| n.strip_prefix("installation_"));
            number.is_some_and(|n| n.parse::<u32>().is_ok())
        })
        .map(|entry| entry.path())
        .filter(|version| version.join(CERTIFICATES).is_dir())
        .collect()
}

/// Whether `version` has this CA, or has none of ours.
fn done(version: &Path, pem: Option<&str>) -> bool {
    let file = fs::read(version.join(CERTIFICATES).join(CA_FILE)).ok();
    file.as_deref() == pem.map(str::as_bytes)
}

/// Puts the CA in every downloaded version, or takes it out.
fn place(data: &Path, pem: Option<&str>) -> io::Result<()> {
    for version in downloaded(data) {
        if done(&version, pem) {
            continue;
        }
        let file = version.join(CERTIFICATES).join(CA_FILE);
        match pem {
            Some(pem) => fs::write(file, pem)?,
            None => fs::remove_file(file)?,
        }
    }
    Ok(())
}

fn pem(der: &[u8]) -> String {
    let mut text = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in STANDARD.encode(der).as_bytes().chunks(64) {
        text.extend(line.iter().map(|byte| char::from(*byte)));
        text.push('\n');
    }
    text + "-----END CERTIFICATE-----\n"
}

// Links the TV's libraries, so the tests leave it out.
#[cfg(all(target_os = "linux", not(test)))]
pub use tv::{run_if_child, trust};

#[cfg(all(target_os = "linux", not(test)))]
mod tv {
    use super::*;
    use std::process::Command;
    use tv_tweak::{log, run};

    const DATA: &str = "/opt/usr/home/owner/apps_rw/com.samsung.tv.cobalt/data";
    const LABEL: &str = "User::Pkg::com.samsung.tv.cobalt";
    const BUILT_IN: &str = "/usr/apps/com.samsung.tv.cobalt/content/app/cobalt";
    /// PID 1's mount namespace, which app namespaces follow.
    const ROOT: &str = "/proc/1/root";
    const CHILD: &str = "cobalt-trust";

    /// The TV's own version is on a read-only disk: a copy of its CAs with
    /// ours added is mounted over them, until the next boot.
    const MOUNT: &str = r#"set -e
umask 022
copy=/run/tv-suite/cobalt-certs
if [ -z "$pem" ]; then
  nsenter -t 1 -m umount -l "$certs"
  rm -rf "$copy"
  exit 0
fi
[ -e "$root$certs/$file" ] || { rm -rf "$copy"; mkdir "$copy"; cp "$certs"/* "$copy"; }
printf '%s' "$pem" > "$copy/$file"
chsmack -a _ "$copy" "$copy"/*
[ -e "$root$certs/$file" ] || nsenter -t 1 -m mount --bind "$copy" "$certs"
"#;

    /// [`tv_mitm::webapp::WebApp::also_trust`].
    pub fn trust(der: Option<&str>) -> Result<(), String> {
        let built_in = PathBuf::from(format!("{ROOT}{BUILT_IN}"));
        if der.is_some() && !built_in.join(CERTIFICATES).is_dir() {
            return Err(format!("{BUILT_IN} is not there"));
        }
        let ca = der.map(fs::read).transpose();
        let pem = ca.map_err(|error| error.to_string())?.map(|ca| pem(&ca));
        let pem = pem.as_deref();
        let mut changed = downloaded(Path::new(DATA));
        changed.retain(|version| !done(version, pem));
        if !changed.is_empty() {
            let program = std::env::current_exe().map_err(|error| error.to_string())?;
            run(Command::new(program).arg(CHILD).args(der))?;
        }
        if !done(&built_in, pem) {
            run(Command::new("/bin/sh").args(["-c", MOUNT]).envs([
                ("root", ROOT),
                ("certs", &format!("{BUILT_IN}/{CERTIFICATES}")),
                ("file", CA_FILE),
                ("pem", pem.unwrap_or_default()),
            ]))?;
            changed.push(BUILT_IN.into());
        }
        if changed.is_empty() {
            return Ok(());
        }
        log(&format!("Cobalt's CAs changed in {changed:?}"));
        // It read its CAs when it started, so it would now refuse our
        // certificate. An update it just downloaded is not in use yet.
        if pem.is_some() && changed.iter().any(|version| in_use(version)) {
            log("closing YouTube: it started without our CA");
            let _ = Command::new("/usr/bin/app_launcher")
                .args(["-t", APP, "-u", "5001"])
                .output();
        }
        Ok(())
    }

    /// Whether a process runs this version: Cobalt's loader keeps its library
    /// open (it does not map it).
    fn in_use(version: &Path) -> bool {
        let library = version.join("lib/libcobalt.so");
        let entries = |path: PathBuf| fs::read_dir(path).into_iter().flatten().flatten();
        entries("/proc".into())
            .flat_map(|process| entries(process.path().join("fd")))
            .any(|file| fs::read_link(file.path()).is_ok_and(|target| target == library))
    }

    /// First thing in tv-patchd's `main`: when this process is the one
    /// [`trust`] started, do its work as YouTube's user and exit.
    pub fn run_if_child() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let der = match args.as_slice() {
            [child] if child == CHILD => None,
            [child, der] if child == CHILD => Some(der),
            _ => return,
        };
        let result = der.map(fs::read).transpose().and_then(|ca| {
            tv_mitm::trust::become_owner(LABEL)?;
            place(Path::new(DATA), ca.map(|ca| pem(&ca)).as_deref())
        });
        if let Err(error) = result {
            eprintln!("{CHILD}: {error}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_and_removes_the_ca_in_downloaded_versions() {
        let data = std::env::temp_dir().join(format!("cobalt-{}", std::process::id()));
        for folder in ["installation_1", "installation_2", "installation_x", "icu"] {
            fs::create_dir_all(data.join(folder).join(CERTIFICATES)).unwrap();
        }
        fs::create_dir_all(data.join("installation_3")).unwrap(); // half unpacked
        fs::write(data.join("installation_store_x.pb"), "").unwrap();
        let mut versions = downloaded(&data);
        versions.sort();
        let expected = ["installation_1", "installation_2"].map(|name| data.join(name));
        assert_eq!(versions, expected);
        let all = |pem| downloaded(&data).iter().all(|version| done(version, pem));

        for ca in [Some("old"), Some("new"), None, None] {
            place(&data, ca).unwrap();
            assert!(all(ca), "{ca:?}");
        }
        assert!(!all(Some("new")));
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn writes_pem_like_openssl() {
        let text = pem(&[0; 49]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[1], "A".repeat(64));
        assert_eq!(lines[2], "AA==");
        assert_eq!((lines.len(), text.ends_with("-----\n")), (4, true));
    }
}
