//! What the `otn_lock` option holds off: the firmware update stack.
//!
//! Samsung's update stack reads `db/menu/support/softwareupdate/autoupdate`,
//! but that value does not stop it. The SWU daemons still choose a background
//! strategy while it is 0, and the app/package updater, the app-binary (EMP)
//! manager, the VD system update manager, the preview updater and the
//! boot-time apply of a staged image never look at it at all. So the lock
//! keeps the whole stack off: the vconf switches below at 0, the units
//! runtime-masked and stopped, and Samsung's tmpfs markers removed.
//!
//! The lists are Vetro's (`app/service/quick-wins.js`, the `firmware` win,
//! read from Tizen 6.0, 6.5 and 9 firmware). This module is data only, so the
//! lists are tested on a host; the daemon applies them.

/// The vconf type of a switch. Reading one in the wrong type fails, so the
/// lock uses each switch's own: `enable_standaloneOTN` is a bool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Int,
    Bool,
}

/// One vconf switch the lock holds at 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switch {
    pub key: &'static str,
    pub kind: Kind,
}

/// The menu value the update stack mostly reads.
pub const AUTOUPDATE: Switch = Switch {
    key: "db/menu/support/softwareupdate/autoupdate",
    kind: Kind::Int,
};

/// Switches the lock holds at 0 as well:
///
/// - `db/fw-update-service/service_onoff` is the app-binary updater's own
///   switch;
/// - `db/menu/support/softwareupdate/enable_standaloneOTN` is whether the
///   update stack may hand an update it cannot store to Samsung's standalone
///   (OTN2) boot. It is a bool, and a persistent value, so 0 also holds in
///   that boot.
///
/// Best-effort: a TV that lacks one keeps it untouched and `status` shows
/// `null` for it. `autoupdate` goes through the same code but is reported on
/// its own, since it is what the lock originally covered.
pub const VCONF_SWITCHES: &[Switch] = &[
    Switch {
        key: "db/fw-update-service/service_onoff",
        kind: Kind::Int,
    },
    Switch {
        key: "db/menu/support/softwareupdate/enable_standaloneOTN",
        kind: Kind::Bool,
    },
];

/// Every service that can change the TV's own software: OTA/OTN firmware
/// (SWU timer, path, verifier, downloader and installer), the background app
/// and package updater, the app-binary (EMP) updater and its D-Bus helper,
/// the VD system components, the preview updater, and the boot-time apply of
/// an already staged image. A unit a TV does not have is masked harmlessly.
pub const UNITS: &[&str] = &[
    "swu-auto-upgrade.timer",
    "swu-auto-upgrade.path",
    "swu-auto-upgrade.service",
    "swu-verifier-tv.timer",
    "swu-verifier-tv.service",
    "swu-core-tv.service",
    "swu-service.service",
    "was-background-update.path",
    "was-background-update.service",
    "fw-update-service.path",
    "fw-update-service.service",
    "appbinary-manager.service",
    "vdsystem-update-manager.timer",
    "vdsystem-update-manager.service",
    "com.samsung.tv.preview-updater.service",
    "bootmode-system-update.service",
    "fw-update-init-download.service",
];

/// Files the update stacks look at before they download or install anything,
/// all on tmpfs. Removing them is harmless: Samsung recreates them as needed.
/// The standalone-update request
/// (`/mnt/systemrw/org.tizen.tv.swu/data/tv/STANDALONE`) is not in this list:
/// it lives on a persistent partition and is not removed (see the README).
pub const MARKERS: &[&str] = &[
    "/tmp/fw_update_ready",
    "/tmp/.fw_download_ready",
    "/run/user/5001/.swu-auto-upgrade-launch",
];

/// The switches the lock holds, `autoupdate` first.
pub fn switches() -> impl Iterator<Item = Switch> {
    std::iter::once(AUTOUPDATE).chain(VCONF_SWITCHES.iter().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_covers_every_update_switch() {
        assert_eq!(
            switches()
                .map(|switch| (switch.key, switch.kind))
                .collect::<Vec<_>>(),
            [
                ("db/menu/support/softwareupdate/autoupdate", Kind::Int),
                ("db/fw-update-service/service_onoff", Kind::Int),
                (
                    "db/menu/support/softwareupdate/enable_standaloneOTN",
                    Kind::Bool
                ),
            ]
        );
    }

    #[test]
    fn the_lock_removes_samsungs_markers() {
        assert_eq!(
            MARKERS,
            [
                "/tmp/fw_update_ready",
                "/tmp/.fw_download_ready",
                "/run/user/5001/.swu-auto-upgrade-launch",
            ]
            .as_slice()
        );
    }

    #[test]
    fn the_units_are_vetros_firmware_list() {
        assert_eq!(UNITS.len(), 17);
        for unit in [
            "swu-auto-upgrade.timer",
            "swu-core-tv.service",
            "was-background-update.path",
            "fw-update-service.service",
            "appbinary-manager.service",
            "vdsystem-update-manager.timer",
            "com.samsung.tv.preview-updater.service",
            "bootmode-system-update.service",
            "fw-update-init-download.service",
        ] {
            assert!(UNITS.contains(&unit), "missing {unit}");
        }
        assert!(UNITS.iter().all(|unit| unit.ends_with(".timer")
            || unit.ends_with(".path")
            || unit.ends_with(".service")));
    }
}
