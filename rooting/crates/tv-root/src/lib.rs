//! Root acquisition, one-shot setup orchestration and enrollment helpers.
//!
//! This crate is deliberately isolated in the nested `rooting/` workspace.
//! The ordinary host CLI reaches it only through the external `tv-root` and
//! `tv-setup` executables, so the main workspace builds with this directory
//! physically absent.

pub mod archive;
pub mod bundle;
pub mod compatibility;
pub mod error;
pub mod fdet;
pub mod inject;
pub mod setup;
pub mod transport;

pub use error::{Error, Result};

#[cfg(test)]
mod payload_tests {
    #[test]
    fn setup_driver_installs_packages_before_persistence() {
        let driver = include_str!("../../../payloads/setup/setup-driver.sh");
        let packages = driver.find("tvpkg install").unwrap();
        let persistence = driver.find("persistence is deliberately last").unwrap();
        assert!(packages < persistence);
        assert!(driver.contains("setup-status=ok"));
        assert!(driver.contains("chsmack"));
        assert!(driver.contains("authorized_keys"));
    }

    /// tv-authd's root role needs uid 0 with System::Privileged; the FDET
    /// driver runs as uid 0 with "User", so tv-pkg must run from PID 1.
    #[test]
    fn setup_driver_runs_tv_pkg_with_the_root_role_label() {
        let driver = include_str!("../../../payloads/setup/setup-driver.sh");
        assert!(driver.contains("-p SmackProcessLabel=System::Privileged \\\n"));
        // systemd-run checks that the program exists where the driver runs. The
        // archive route's private namespace does not get the /run/opt mounts:
        // only a shell the TV has can start it.
        assert!(driver.contains("/bin/sh -c 'exec \"$0\" \"$@\"' \"$@\" </dev/null"));
        // The wrapper is the only place tv-pkg runs.
        assert_eq!(driver.matches("\"/run/opt/$BOOT\"").count(), 1);
        for verb in ["install", "status", "remove"] {
            assert!(!driver.contains(&format!("/tv-pkg\" {verb}")), "{verb}");
        }
        // Tizen 9 refuses ELFs on tmpfs even through a read-only bind:
        // nothing may run from $RUN, only from the hook's mounts of /opt.
        assert!(driver.contains("BOOT=tv-suite/bin/"));
        assert!(!driver.contains("\"$RUN/tv-"));
    }

    #[test]
    fn setup_driver_sorts_in_byte_order_like_the_host() {
        let driver = include_str!("../../../payloads/setup/setup-driver.sh");
        let locale = driver.find("LC_ALL=C").unwrap();
        let export = driver.find("export PATH LC_ALL").unwrap();
        let sort = driver.find("| sort").unwrap();
        assert!(locale < export && export < sort);
    }

    /// `for row in $(sed ...)` splits plan rows like `path sha` into separate
    /// words; rows must be read line by line.
    #[test]
    fn setup_driver_reads_plan_rows_line_by_line() {
        let driver = include_str!("../../../payloads/setup/setup-driver.sh");
        let code: String = driver
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!code.contains(" in $("), "word-splitting loop in driver");
        assert_eq!(code.matches("done 3<<EOF").count(), 3);
    }

    #[test]
    fn uninstall_branches_off_before_any_setup_change() {
        let driver = include_str!("../../../payloads/setup/setup-driver.sh");
        let branch = driver.find("    uninstall\n    exit 0").unwrap();
        assert!(branch < driver.find("if [ -e /opt/usr/apps/vetrotvapp ]").unwrap());
        assert!(branch < driver.find("\nensure_trust\n").unwrap());
        assert!(branch < driver.find("\nbootstrap\n").unwrap());
        // Reverse install order, and only Samsung's exact hook goes back.
        assert!(driver.contains("sed -n '1!G;h;$p'"));
        assert!(driver.contains("tvpkg remove \"$id\""));
        assert!(driver.contains("PRISTINE_HOOK_SHA=c6369e7dec69408e"));
    }

    /// Runs the driver's own hook functions on a scratch directory: Samsung's
    /// original is backed up once and replaced, an unknown hook is left alone.
    #[test]
    fn setup_driver_only_replaces_a_known_hook() {
        let driver = include_str!("../../../payloads/setup/setup-driver.sh");
        let function = |name: &str| {
            let start = driver.find(&format!("\n{name}() {{")).unwrap();
            let end = driver[start..].find("\n}\n").unwrap();
            &driver[start..start + end + 3]
        };
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let read = |name: &str| std::fs::read_to_string(path(name)).unwrap();
        std::fs::write(path("new"), "suite").unwrap();
        let script = format!(
            "set -eu\nHOOK=hook HOOK_ORIGINAL=original PRISTINE_HOOK_SHA={} \
             PER_UNIT_HOOK_SHA={}\n\
             chown() {{ :; }}\nchsmack() {{ :; }}\n{}{}{}{}persist_hook new {}\n",
            crate::bundle::sha256(b"stock"),
            crate::bundle::sha256(b"released"),
            function("fail"),
            function("sha_file"),
            function("install_hook"),
            function("persist_hook"),
            crate::bundle::sha256(b"suite"),
        );
        let run = || {
            std::process::Command::new("sh")
                .args(["-c", &script])
                .current_dir(dir.path())
                .output()
                .unwrap()
        };

        std::fs::write(path("hook"), "stock").unwrap();
        for _ in 0..2 {
            let output = run();
            assert!(output.status.success(), "{output:?}");
            assert_eq!(
                (read("hook"), read("original")),
                ("suite".into(), "stock".into())
            );
        }

        std::fs::write(path("hook"), "released").unwrap();
        assert!(run().status.success());
        assert_eq!(read("hook"), "suite");

        std::fs::write(path("hook"), "unknown").unwrap();
        assert!(!run().status.success());
        assert_eq!(read("hook"), "unknown");

        // A corrupt new hook never reaches the live path.
        std::fs::write(path("hook"), "stock").unwrap();
        std::fs::write(path("new"), "corrupt").unwrap();
        assert!(!run().status.success());
        assert_eq!(read("hook"), "stock");
        assert!(!path("hook.tv-suite-new").exists());
    }

    #[test]
    fn setup_driver_creates_trust_before_tv_authd_enrolls_it() {
        let driver = include_str!("../../../payloads/setup/setup-driver.sh");
        let create = driver.find("\nensure_trust\n").unwrap();
        let enroll = driver
            .find("privileged /run/opt/tv-auth/tv-authd --enroll-trust")
            .unwrap();
        assert!(create < enroll);
        assert!(driver.contains("an old trust mount is still active"));
    }

    #[test]
    fn setup_driver_refuses_vetro_before_changing_anything() {
        let driver = include_str!("../../../payloads/setup/setup-driver.sh");
        let vetro = driver.find("/opt/usr/apps/vetrotvapp").unwrap();
        let first_change = driver.find("\nbootstrap\n").unwrap();
        assert!(vetro < first_change);
    }

    /// Processes with a mount namespace of their own get the mount as it is
    /// when it appears, never a later remount, and Tizen 9 runs nothing from a
    /// writable one.
    #[test]
    fn boot_hook_publishes_read_only_mounts_before_starting_units() {
        let hook = include_str!("../../../payloads/persistence/parseinfo.sh");
        let read_only = hook.find("mount -o remount,bind,ro $stage/dir").unwrap();
        let publish = hook.find("mount --bind $stage/dir /run/opt/$dir").unwrap();
        let call = hook.find("    rc = mounts()\n").unwrap();
        let start = hook.find("/usr/bin/systemctl start").unwrap();
        assert!(read_only < publish);
        assert!(call < start);
    }

    /// Each unit's `ExecStart=/run/opt/...` is a bind mount of `/opt/...`, so
    /// the binary it runs must be a file its own package installs.
    #[test]
    fn units_run_the_binary_their_package_installs() {
        let pairs = [
            (
                include_str!("../../../packages/tv-dropbear.json"),
                include_str!("../../../payloads/persistence/dropbear.service"),
            ),
            (
                include_str!("../../../packages/tv-authd.json"),
                include_str!("../../../../bins/tv-authd/systemd/tv-authd.service"),
            ),
            (
                include_str!("../../../packages/tv-auth-popupd.json"),
                include_str!("../../../../bins/tv-auth-popupd/systemd/tv-auth-popupd.service"),
            ),
            (
                include_str!("../../../packages/tv-blockd.json"),
                include_str!("../../../../bins/tv-blockd/systemd/tv-blockd.service"),
            ),
            (
                include_str!("../../../packages/tv-patchd.json"),
                include_str!("../../../../bins/tv-patchd/systemd/tv-patchd.service"),
            ),
        ];
        for (spec, unit) in pairs {
            let exec = unit
                .lines()
                .find_map(|line| line.strip_prefix("ExecStart=/run"))
                .and_then(|rest| rest.split_whitespace().next())
                .unwrap();
            assert!(
                spec.contains(&format!("\"destination\": \"{exec}\"")),
                "{exec} is not installed by {spec}"
            );
        }
    }

    /// Settings are the daemons' own files. A package that owned them would
    /// reset them on install and report them modified after every change.
    #[test]
    fn packages_never_own_settings() {
        for spec in [
            include_str!("../../../packages/tv-blockd.json"),
            include_str!("../../../packages/tv-patchd.json"),
        ] {
            assert!(!spec.contains("/opt/tv-suite/etc/"), "{spec}");
        }
    }

    #[test]
    fn reviewed_order_puts_persistence_outside_tvpkg() {
        let order = include_str!("../../../packages/package-order.txt");
        let ids: Vec<&str> = order
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.trim().starts_with('#'))
            .map(|line| line.split_whitespace().next().unwrap())
            .collect();
        assert_eq!(ids.first(), Some(&"tv-dropbear"));
        assert_eq!(ids.last(), Some(&"tv-patchd"));
        assert!(!ids.iter().any(|id| id.contains("persistence")));
        assert_eq!(ids.len(), 8);
    }
}
