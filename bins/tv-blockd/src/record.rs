//! `changes.json` (`/opt/tv-suite/var/changes.json`): what tv-blockd changed
//! that a reboot does not reset, or that it must put back.
//!
//! The record is plain data, so its shape (and the migration of older files)
//! is tested on a host; the daemon does the file I/O.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::update::AUTOUPDATE;

/// What tv-blockd changed that a reboot does not reset, or that it must put
/// back: switching an option off (or `undo`) restores exactly this.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Changes {
    /// The boot `stopped` belongs to.
    #[serde(default)]
    pub boot_id: String,
    /// The vconf values the update lock found before it set them to 0, by
    /// key (`update::switches()`), as 0/1. A key that is absent was 0 already,
    /// or could not be read; either way the lock did not write it, so there is
    /// nothing to put back.
    #[serde(default)]
    pub otn_vconf: BTreeMap<String, i32>,
    /// Older records: the auto-update value on its own, from before the lock
    /// covered the whole update stack. [`Changes::migrate`] folds it into
    /// `otn_vconf`; it is never written again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otn_autoupdate: Option<i32>,
    /// `db/was/preload_by_country` before tv-blockd first set it to "false".
    #[serde(default)]
    pub preload_by_country: Option<String>,
    /// Its buxton write privilege before tv-blockd locked it; like the
    /// value, the lock outlives a reboot.
    #[serde(default)]
    pub preload_write_privilege: Option<String>,
    /// `db/appfw/is_root_cold_boot` before tv-blockd first set it to 0.
    #[serde(default)]
    pub root_cold_boot: Option<i32>,
    /// Brake files (and directories made for them), in creation order.
    #[serde(default)]
    pub created: Vec<String>,
    /// Units that were running when tv-blockd stopped them.
    #[serde(default)]
    pub stopped: Vec<String>,
    /// Apps tv-blockd disabled in pkgmgr's database (permanent options).
    #[serde(default)]
    pub disabled: Vec<String>,
    /// What each option's processes used when tv-blockd last stopped them.
    #[serde(default)]
    pub freed: BTreeMap<String, Freed>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Freed {
    pub processes: usize,
    pub rss_kb: u64,
    pub swap_kb: u64,
    pub at: u64,
}

impl Changes {
    /// Forgets what a reboot already undid: every unit starts again, and
    /// `/tmp` is a tmpfs, so the brake files in it are gone.
    pub fn start_boot(&mut self, boot_id: String) {
        if self.boot_id != boot_id {
            self.stopped.clear();
            self.created.retain(|path| !path.starts_with("/tmp/"));
            self.boot_id = boot_id;
        }
    }

    /// Folds the single auto-update value of an older record into
    /// `otn_vconf`; an entry already there wins, because only a newer
    /// tv-blockd writes it. Returns whether the record changed.
    pub fn migrate(&mut self) -> bool {
        let Some(value) = self.otn_autoupdate.take() else {
            return false;
        };
        self.otn_vconf
            .entry(AUTOUPDATE.key.to_owned())
            .or_insert(value);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VCONF_KEY: &str = "db/fw-update-service/service_onoff";

    #[test]
    fn an_empty_record_parses_with_defaults() {
        let changes: Changes = serde_json::from_str("{}").unwrap();
        assert!(changes.otn_vconf.is_empty() && changes.otn_autoupdate.is_none());
        assert!(changes.stopped.is_empty() && changes.freed.is_empty());
    }

    #[test]
    fn the_update_lock_values_round_trip() {
        let mut changes = Changes {
            boot_id: "boot".into(),
            stopped: vec!["swu-core-tv.service".into()],
            ..Changes::default()
        };
        changes.otn_vconf.insert(AUTOUPDATE.key.into(), 1);
        changes.otn_vconf.insert(VCONF_KEY.into(), 1);
        let json = serde_json::to_string(&changes).unwrap();
        // The old single-value field is gone from new records.
        assert!(!json.contains("otn_autoupdate"));
        let parsed: Changes = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.otn_vconf, changes.otn_vconf);
        assert_eq!(parsed.stopped, changes.stopped);
        assert!(parsed.otn_autoupdate.is_none());
    }

    #[test]
    fn a_reboot_forgets_tmp_brakes_but_not_persistent_ones() {
        let mut changes = Changes {
            boot_id: "old".into(),
            stopped: vec!["a.service".into()],
            created: vec!["/opt/brake".into(), "/tmp/a".into(), "/tmp/a".into()],
            ..Changes::default()
        };
        changes.start_boot("old".into());
        assert_eq!((changes.stopped.len(), changes.created.len()), (1, 3));
        changes.start_boot("new".into());
        assert!(changes.stopped.is_empty());
        assert_eq!(changes.created, ["/opt/brake"]);
    }

    #[test]
    fn an_older_record_is_migrated_once() {
        let key = AUTOUPDATE.key;
        let mut changes: Changes = serde_json::from_str(
            r#"{"boot_id":"b","otn_autoupdate":1,"stopped":["swu-service.service"]}"#,
        )
        .unwrap();
        assert!(changes.migrate());
        assert_eq!(changes.otn_vconf.get(key), Some(&1));
        assert_eq!(changes.otn_autoupdate, None);
        assert!(!changes.migrate());
        // A record that already has the map entry keeps it.
        let mut both: Changes = serde_json::from_str(&format!(
            r#"{{"otn_autoupdate":1,"otn_vconf":{{"{key}":2}}}}"#
        ))
        .unwrap();
        assert!(both.migrate());
        assert_eq!(both.otn_vconf[key], 2);
    }
}
