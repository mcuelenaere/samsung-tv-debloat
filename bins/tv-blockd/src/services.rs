//! Samsung services that tv-blockd's options keep off, and the early-boot
//! policy derived from them. Data only, so it is tested on a host; the daemon
//! applies it.

use crate::policy::Config;

/// Samsung services an option stops, for as long as it is on: their units
/// are runtime-masked (gone at the next boot) and stopped, their processes
/// killed and their apps closed. Switching the option off unmasks the units
/// and starts the ones it stopped. Units and apps that do not exist on a TV
/// are harmless: the lists cover several models.
pub struct Services {
    /// The option in [`Config`] and the key in the report.
    pub key: &'static str,
    pub units: &'static [&'static str],
    pub processes: &'static [&'static str],
    /// Closed when the option is switched on (and once after each start of
    /// tv-blockd); they are not restarted, their services start them again.
    pub apps: &'static [&'static str],
    /// `ConditionPathExists=!` files under /tmp (gone at reboot) that keep
    /// units from starting.
    pub brakes: &'static [&'static str],
}

pub const SERVICES: &[Services] = &[
    Services {
        // The firmware update stack (`update::UNITS`); the vconf switches
        // and the tmpfs markers the lock also holds are in
        // `reconcile_update_vconf` / `reconcile_update_lock`. `otn_lock` was
        // a vconf-only option before, and masking its units through this
        // table is what makes every unit reversible: off unmasks them and
        // starts what was stopped. Samsung's preview updater runs as an
        // amd-launched app rather than through its unit (tv-living,
        // 2026-11-29), so it is closed here as well.
        key: "otn_lock",
        units: crate::update::UNITS,
        processes: &[],
        apps: &["com.samsung.tv.preview-updater"],
        brakes: &[],
    },
    Services {
        key: "telemetry",
        units: &[
            "canalysis.service",
            "canalysis-service.service",
            "adagent-service.service",
            "dlog_logger.service",
            "ep-agent.service",
            "faultmgr.service",
            "smart_deadlock.service",
            "trace_manager.service",
            "pisa-service.service",
            "pisa-service.path",
            "vision-data-recognition-service.service",
            "elt-daemon.service",
            "emergency-log-transmitter.service",
            "contents-recognition-service.service",
            "contents-ui-detector-service.service",
            "mirroring-recognition-manager.service",
            "kpi-logging.service",
            "devicetracker.service",
            // Hardware early-warning and KPI events; other programs only
            // write its `db/sp-kpi/*` counters, nothing calls it.
            "org.tizen.tv.sp-kpi.service",
            // Collects dumps and logs and uploads them; abnormal_user_behavior
            // (Requires= it) records "unusual use" sessions for it.
            "abnormal_user_behavior.service",
            "issue_report_agent.service",
            // Viewing history (SmartDB.db), its agent (Adaptive Volume and
            // picture-mode learning, idle with AI features off) and
            // activity guessing (presence/segment modes from DLF data).
            // Their bus names have no D-Bus activation file, so callers
            // (CloudServerAgent, sp-kpi, Home's ContextAware binding) get
            // ServiceUnknown at once (tested on tv-living, 2026-11-30).
            "com.samsung.tv.context-aware-service.service",
            "com.samsung.tv.context-aware-agent.service",
            "com.samsung.tv.activity-inference-service.service",
            // Starts the menu detector ACR uses (contents-ui-detector, above)
            // and, on request, ai-cc-position-service (moves subtitles away
            // from on-screen text).
            "screen-analysis-service-manager.service",
            // Starts the promotions app at boot (`app_launcher -s`).
            "org.tizen.dseal.service",
            // DLF (`org.tizen.tv.logger`, `org.tizen.tv.dataservice`): the
            // event-log hub behind libCLogger, which deviced, screend, the
            // players and ~100 more link, and tvs-ht
            // (`com.samsung.ht.IControl`), Samsung's diagnostic dump
            // service, which starts hitcomp. Their names are D-Bus
            // activatable: systemd's generated `.busname` units hold them
            // and queue calls for the service, so with only the service
            // masked every call waits out the 25 s D-Bus timeout. With the
            // `.busname` units stopped too, callers get ServiceUnknown in
            // ~25 ms (tested on tv-living, 2026-11-30).
            "data-service.service",
            "org.tizen.tv.logger.busname",
            "org.tizen.tv.dataservice.busname",
            "tvs-ht.service",
            "com.samsung.ht.IControl.busname",
        ],
        processes: &["EdgeScraper", "contents-ott-detector"],
        // Promotions (broadcast RCT links, streaming-trial offers) and the
        // dlog recorder tvs-ht starts; amd restarts neither.
        apps: &["org.tizen.dseal", "com.samsung.hitcomp"],
        brakes: &["/tmp/eltlaunch.cond"],
    },
    Services {
        key: "airplay",
        units: &[
            "com.samsung.tv.airplay-service.service",
            "com.samsung.tv.airplay-service.path",
            "com.samsung.tv.airplay-service-2.service",
            "com.samsung.tv.airplay-service-2.path",
        ],
        processes: &[],
        apps: &["com.samsung.tv.airplay-app", "com.samsung.tv.airplay-app-2"],
        brakes: &[],
    },
    Services {
        key: "multiview_preload",
        units: &["com.samsung.tv.multiscreen.service"],
        processes: &[],
        apps: &["com.samsung.tv.multiscreen"],
        brakes: &[],
    },
];

/// Where tv-blockd writes the early-boot policy that `tv-early-init` reads
/// before systemd starts (`docs/early-boot-migration-plan.md`, Phase 3). It
/// is read only when the XKB hook is armed.
pub const EARLY_POLICY: &str = "/opt/tv-suite/etc/early-policy";

/// The last hosts file tv-blockd generated, kept for the next boot. With
/// `hosts` in the policy, `tv-early-init` copies it to tv-blockd's live
/// `/run/tv-suite/hosts` and binds that over `/etc/hosts` (Phase 4).
pub const EARLY_HOSTS: &str = "/opt/tv-suite/var/hosts-early";

/// The early-boot policy for `config`: a runtime mask for every unit of every
/// service option that is on (the same units tv-blockd masks at runtime), and
/// `hosts` while host blocking is on ([`EARLY_HOSTS`]). Brakes need no early form: each one gates a unit that is already
/// in the same option's list (`/tmp/eltlaunch.cond` and
/// `emergency-log-transmitter.service`). /tmp is a tmpfs that systemd mounts
/// later, so a file written there before systemd would be hidden anyway.
pub fn early_policy(config: &Config) -> String {
    let mut policy = String::from("# Generated by tv-blockd from its options; do not edit.\n");
    for services in SERVICES
        .iter()
        .filter(|services| config.service(services.key))
    {
        for unit in services.units {
            policy.push_str("mask ");
            policy.push_str(unit);
            policy.push('\n');
        }
    }
    if config.hosts {
        policy.push_str("hosts\n");
    }
    policy
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same rule `tv-early-init`'s policy parser enforces: one bad line
    /// makes the whole early policy fail (open) at boot.
    fn early_init_accepts(unit: &str) -> bool {
        unit.len() < 256
            && [".service", ".timer", ".path", ".socket", ".busname"]
                .iter()
                .any(|suffix| unit.ends_with(suffix))
            && unit.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'@')
            })
    }

    #[test]
    fn every_unit_is_valid_for_the_early_policy() {
        for unit in SERVICES.iter().flat_map(|services| services.units) {
            assert!(early_init_accepts(unit), "{unit}");
        }
    }

    #[test]
    fn early_policy_masks_exactly_the_enabled_options_units() {
        let mut config = Config::default();
        for services in SERVICES {
            assert!(matches!(
                services.key,
                "otn_lock" | "telemetry" | "airplay" | "multiview_preload"
            ));
        }
        config.hosts = false;
        config.otn_lock = true;
        config.telemetry = false;
        config.airplay = false;
        config.multiview_preload = false;
        let policy = early_policy(&config);
        let masked: Vec<&str> = policy
            .lines()
            .filter_map(|line| line.strip_prefix("mask "))
            .collect();
        assert_eq!(masked, crate::update::UNITS);
        assert!(policy
            .lines()
            .all(|line| line.starts_with('#') || line.starts_with("mask ")));
        assert!(!policy.contains("hosts"));
        config.hosts = true;
        assert!(early_policy(&config).ends_with("\nhosts\n"));
        config.hosts = false;

        config.otn_lock = false;
        assert_eq!(
            early_policy(&config)
                .lines()
                .filter(|l| l.starts_with("mask "))
                .count(),
            0
        );

        config.telemetry = true;
        let policy = early_policy(&config);
        assert!(policy.contains("mask emergency-log-transmitter.service\n"));
        assert!(!policy.contains("swu-"));
    }
}
