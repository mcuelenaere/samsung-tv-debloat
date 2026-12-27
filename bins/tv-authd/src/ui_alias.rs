//! Keep the native UI's executable where the kernel lets it run.
//!
//! Samsung's UEP module refuses to `exec` or `dlopen` an unsigned ELF below
//! `/opt`, which is where the package manager installs a `type="capp"` app.
//! The boot hook mounts `/opt/tv-auth` read-only at `/run/opt/tv-auth`, outside
//! UEP's scope, before it starts this daemon. So the executable is moved into
//! `/opt/tv-auth`, and `bin/<exec>` in the package becomes a symlink to it below
//! `/run/opt/tv-auth`.
//!
//! Both survive a reboot: the app can be launched as soon as the boot hook has
//! made its mounts, without waiting for this daemon. The package, its SMACK
//! domain, AUL registration and Home entry stay untouched.
//!
//! `ensure` is idempotent and runs at every daemon start and after every
//! install of the UI package.

use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

/// Native executable name inside the package's `bin/` directory.
const EXEC_NAME: &str = "tv-auth-ui";

#[derive(Debug, Clone)]
pub struct UiAliasConfig {
    /// Where the executable is kept.
    pub store_dir: PathBuf,
    /// The boot hook's read-only mount of `store_dir`.
    pub run_dir: PathBuf,
    /// Candidate package roots, tried in order.
    pub package_roots: Vec<PathBuf>,
}

impl Default for UiAliasConfig {
    fn default() -> Self {
        Self {
            store_dir: "/opt/tv-auth".into(),
            run_dir: "/run/opt/tv-auth".into(),
            package_roots: ["/opt/usr/home/owner/apps_rw", "/opt/usr/apps", "/usr/apps"]
                .map(PathBuf::from)
                .into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAliasOutcome {
    /// The UI package is not installed; nothing was changed.
    NotInstalled,
    /// The executable and its symlink are in place.
    Linked,
}

impl std::fmt::Display for UiAliasOutcome {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NotInstalled => "not_installed",
            Self::Linked => "linked",
        })
    }
}

/// Move a freshly installed executable to the store and link the package to it.
pub fn ensure(config: &UiAliasConfig, pkgid: &str) -> io::Result<UiAliasOutcome> {
    let Some(bin_dir) = bin_dir(config, pkgid) else {
        return Ok(UiAliasOutcome::NotInstalled);
    };
    let packaged = bin_dir.join(EXEC_NAME);
    let stored = config.store_dir.join(EXEC_NAME);
    let target = config.run_dir.join(EXEC_NAME);
    // Before the shared mount the executable was kept next to the symlink.
    let old_store = bin_dir.join(format!("{EXEC_NAME}.real"));

    let link = bin_dir.join(format!(".{EXEC_NAME}.tmp"));
    remove_if_present(&link)?;
    symlink(&target, &link)?;

    // Renames within one filesystem keep the owner, mode and SMACK label the
    // installer gave the file, and leave a running UI's executable alone.
    if is_file(&packaged) {
        fs::rename(&packaged, &stored)?;
    } else if is_file(&old_store) {
        fs::rename(&old_store, &stored)?;
    }
    if !is_file(&stored) {
        fs::remove_file(&link)?;
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{EXEC_NAME} is missing; reinstall the UI package"),
        ));
    }
    fs::rename(&link, &packaged)?;
    remove_if_present(&old_store)?;
    Ok(UiAliasOutcome::Linked)
}

/// Put the executable back before an install touches the package directory.
/// Some installers overwrite `bin/<exec>` in place, which would write through
/// the symlink.
pub fn restore(config: &UiAliasConfig, pkgid: &str) -> io::Result<()> {
    let stored = config.store_dir.join(EXEC_NAME);
    match bin_dir(config, pkgid) {
        Some(bin_dir) if is_file(&stored) => fs::rename(stored, bin_dir.join(EXEC_NAME)),
        _ => Ok(()),
    }
}

fn bin_dir(config: &UiAliasConfig, pkgid: &str) -> Option<PathBuf> {
    config
        .package_roots
        .iter()
        .map(|root| root.join(pkgid).join("bin"))
        .find(|dir| dir.is_dir())
}

/// A regular file, not a symlink to one.
fn is_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PKGID: &str = "org.tvauth.ui";

    struct Fixture {
        _directory: tempfile::TempDir,
        config: UiAliasConfig,
        bin: PathBuf,
    }

    /// `run_dir` is a symlink to the store, standing in for the bind mount.
    fn fixture() -> Fixture {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        let bin = path.join("apps").join(PKGID).join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir(path.join("store")).unwrap();
        symlink(path.join("store"), path.join("run")).unwrap();
        let config = UiAliasConfig {
            store_dir: path.join("store"),
            run_dir: path.join("run"),
            package_roots: vec![path.join("missing"), path.join("apps")],
        };
        Fixture {
            _directory: directory,
            config,
            bin,
        }
    }

    fn assert_linked(fixture: &Fixture, content: &[u8]) {
        assert_eq!(
            ensure(&fixture.config, PKGID).unwrap(),
            UiAliasOutcome::Linked
        );
        let packaged = fixture.bin.join(EXEC_NAME);
        assert_eq!(
            fs::read_link(&packaged).unwrap(),
            fixture.config.run_dir.join(EXEC_NAME)
        );
        assert_eq!(fs::read(&packaged).unwrap(), content);
        // Only the symlink is left in the package.
        assert_eq!(fs::read_dir(&fixture.bin).unwrap().count(), 1);
    }

    #[test]
    fn install_restart_and_upgrade() {
        let fixture = fixture();
        let packaged = fixture.bin.join(EXEC_NAME);
        fs::write(&packaged, b"first").unwrap();
        assert_linked(&fixture, b"first");
        assert_linked(&fixture, b"first");

        restore(&fixture.config, PKGID).unwrap();
        assert!(is_file(&packaged));
        // A failed upgrade leaves the restored file.
        assert_linked(&fixture, b"first");

        restore(&fixture.config, PKGID).unwrap();
        fs::write(&packaged, b"second").unwrap();
        assert_linked(&fixture, b"second");

        // The installer replaced the symlink itself.
        fs::remove_file(&packaged).unwrap();
        fs::write(&packaged, b"third").unwrap();
        assert_linked(&fixture, b"third");
    }

    #[test]
    fn migrates_the_layout_with_a_mount_per_file() {
        let fixture = fixture();
        fs::write(fixture.bin.join("tv-auth-ui.real"), b"old").unwrap();
        symlink(
            "/run/tv-auth/ui-bin/tv-auth-ui",
            fixture.bin.join(EXEC_NAME),
        )
        .unwrap();
        assert_linked(&fixture, b"old");
    }

    #[test]
    fn repairs_an_interrupted_switch() {
        let fixture = fixture();
        fs::write(fixture.config.store_dir.join(EXEC_NAME), b"moved").unwrap();
        assert_linked(&fixture, b"moved");
    }

    #[test]
    fn missing_package_or_executable() {
        let fixture = fixture();
        assert_eq!(
            ensure(&fixture.config, "org.other").unwrap(),
            UiAliasOutcome::NotInstalled
        );
        assert!(ensure(&fixture.config, PKGID).is_err());
        assert_eq!(fs::read_dir(&fixture.bin).unwrap().count(), 0);
        restore(&fixture.config, PKGID).unwrap();
    }
}
