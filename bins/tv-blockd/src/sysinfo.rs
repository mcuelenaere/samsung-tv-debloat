//! Parsers for the `/proc` and `app_launcher` text behind the manager's
//! System tab.

use std::collections::{BTreeMap, HashMap};

/// `/proc/stat`'s `cpu` line, then each `cpuN` line: ticks in all, idle
/// (+ iowait) and system (+ irq, softirq).
pub fn cpu_times(stat: &str) -> Vec<[u64; 3]> {
    stat.lines()
        .take_while(|line| line.starts_with("cpu"))
        .filter_map(|line| {
            let fields: Vec<u64> = line
                .split_whitespace()
                .skip(1)
                .filter_map(|field| field.parse().ok())
                .collect();
            let at = |index: usize| fields.get(index).copied().unwrap_or(0);
            (fields.len() >= 4).then(|| [fields.iter().sum(), at(3) + at(4), at(2) + at(5) + at(6)])
        })
        .collect()
}

/// What the System tab shows of `/proc/<pid>/stat`.
#[derive(Debug, PartialEq)]
pub struct Stat {
    pub comm: String,
    pub state: char,
    pub ppid: i32,
    /// utime + stime.
    pub ticks: u64,
    pub threads: u64,
    /// Clock ticks after boot when it started.
    pub started: u64,
}

/// `/proc/<pid>/stat`. The comm may hold spaces and parentheses, so it
/// ends at the last `)`.
pub fn process_stat(stat: &str) -> Option<Stat> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let comm = stat.get(open + 1..close)?.to_owned();
    let rest: Vec<&str> = stat.get(close + 1..)?.split_whitespace().collect();
    // After the comm: state is field 3, ppid 4, utime 14, stime 15,
    // num_threads 20 and starttime 22.
    let field = |index: usize| rest.get(index)?.parse::<u64>().ok();
    Some(Stat {
        comm,
        state: rest.first()?.chars().next()?,
        ppid: rest.get(1)?.parse().ok()?,
        ticks: field(11)? + field(12)?,
        threads: field(17).unwrap_or(1),
        started: field(19).unwrap_or(0),
    })
}

/// The systemd service of `/proc/<pid>/cgroup`: the innermost `.service`
/// on its `name=systemd` line.
pub fn cgroup_service(cgroup: &str) -> Option<&str> {
    cgroup
        .lines()
        .find_map(|line| line.split_once(":name=systemd:"))?
        .1
        .rsplit('/')
        .find(|part| part.ends_with(".service"))
}

/// A process for [`owners`].
pub struct Node<'a> {
    pub pid: i32,
    pub ppid: i32,
    pub service: Option<&'a str>,
    /// Its app id, or its package from its `User::Pkg::` SMACK label.
    pub app: Option<&'a str>,
}

/// Who each process belongs to: `kernel` for kernel threads, else its
/// systemd service, else its app, else its parent's owner; `other` when
/// none up to PID 1 has one (launchpad and the boot scripts).
pub fn owners<'a>(nodes: &'a [Node<'a>]) -> HashMap<i32, String> {
    let by_pid: HashMap<i32, &Node> = nodes.iter().map(|node| (node.pid, node)).collect();
    let own = |node: &Node<'a>| -> Option<&'a str> {
        if node.pid == 2 || node.ppid == 2 {
            Some("kernel")
        } else {
            node.service.or(node.app)
        }
    };
    nodes
        .iter()
        .map(|node| {
            let mut at = Some(node);
            let mut owner = None;
            // Bounded: a reused pid could make the chain loop.
            for _ in 0..64 {
                let Some(current) = at else { break };
                owner = own(current);
                if owner.is_some() {
                    break;
                }
                at = by_pid.get(&current.ppid).copied();
            }
            (node.pid, owner.unwrap_or("other").to_owned())
        })
        .collect()
}

/// `systemctl list-units --plain --no-legend` lines: unit, active and sub
/// state, description.
pub fn units(text: &str) -> Vec<(String, String, String, String)> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let unit = fields.next()?.to_owned();
            let _load = fields.next()?;
            let active = fields.next()?.to_owned();
            let sub = fields.next()?.to_owned();
            Some((unit, active, sub, fields.collect::<Vec<_>>().join(" ")))
        })
        .collect()
}

/// A `Key:   123 kB` line of `/proc/meminfo` or `/proc/<pid>/status`.
pub fn kb(text: &str, key: &str) -> u64 {
    text.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .and_then(|value| value.split_whitespace().next()?.parse().ok())
        .unwrap_or(0)
}

/// A `name value` line of `/proc/vmstat`.
pub fn vmstat(text: &str, key: &str) -> u64 {
    text.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(' '))
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0)
}

/// Sectors read and written on whole disks (`mmcblkN`, `sdX`) in
/// `/proc/diskstats`; partitions would count twice.
pub fn disk_sectors(diskstats: &str) -> (u64, u64) {
    diskstats
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let name = *fields.get(2)?;
            let whole = name
                .strip_prefix("mmcblk")
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
                || (name.len() == 3 && name.starts_with("sd"));
            whole.then(|| {
                let read = fields.get(5).and_then(|v| v.parse().ok()).unwrap_or(0);
                let written = fields.get(9).and_then(|v| v.parse().ok()).unwrap_or(0);
                (read, written)
            })
        })
        .fold((0, 0), |(r, w), (read, written): (u64, u64)| {
            (r + read, w + written)
        })
}

/// `app_launcher -S` lines (`\t  org.tizen.hbbtv (26704)`): (app id, pid).
pub fn running_apps(text: &str) -> Vec<(String, i32)> {
    text.lines()
        .filter_map(|line| {
            let (app, pid) = line.trim().rsplit_once(" (")?;
            Some((app.to_owned(), pid.strip_suffix(')')?.parse().ok()?))
        })
        .collect()
}

/// NPU time (microseconds) each request has run so far, from a Trinity
/// core's `stat/app_status_kernel` table (`| PID | Req ID | Model ID | Prio
/// | Status | # Runs | Avg. Lat (us) |`), by `pid/req/model`.
pub fn npu_requests(text: &str) -> Vec<(String, u64)> {
    text.lines()
        .filter_map(|line| {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            // A row splits into ["", pid, req, model, prio, status, runs, lat, ""].
            let [_, pid, req, model, _, _, runs, latency, _] = cells[..] else {
                return None;
            };
            let runs = runs.parse::<u64>().ok()?;
            let latency = latency.parse::<u64>().ok()?;
            Some((format!("{pid}/{req}/{model}"), runs * latency))
        })
        .collect()
}

/// The value in `buxton2ctl get` output: `[system] <key> = String: <value>`.
pub fn buxton_string(text: &str) -> Option<&str> {
    let (_, value) = text.split_once(" = String: ")?;
    Some(value.trim_end_matches('\n'))
}

/// The privilege in `buxton2ctl get-write-priv` / `get-read-priv` output:
/// `[system] <key> - Write: '<privilege>'`.
pub fn buxton_privilege(text: &str) -> Option<&str> {
    let (_, rest) = text.trim().rsplit_once(": '")?;
    rest.strip_suffix('\'')
}

/// A service unit name tv-blockd passes to systemctl: no options, globs or
/// paths.
pub fn unit_name_ok(name: &str) -> bool {
    name.len() <= 256
        && name.ends_with(".service")
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"@._:-\\".contains(&byte))
}

/// `systemctl show` output: one map per unit (they are separated by an
/// empty line).
pub fn show_properties(text: &str) -> Vec<BTreeMap<String, String>> {
    text.split("\n\n")
        .map(|unit| {
            unit.lines()
                .filter_map(|line| line.split_once('='))
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect::<BTreeMap<_, _>>()
        })
        .filter(|unit| !unit.is_empty())
        .collect()
}

/// The command line in `systemctl show`'s `ExecStart` value
/// (`{ path=... ; argv[]=/usr/bin/avocd -x ; ignore_errors=no ; ... }`).
pub fn exec_argv(exec_start: &str) -> Option<&str> {
    let rest = exec_start.split_once("argv[]=")?.1;
    Some(rest.split_once(" ; ").map_or(rest, |(argv, _)| argv).trim())
}

/// Whether an open file is a log worth showing: a `.log` file in the
/// places services write theirs (not a LevelDB journal in an app's data).
pub fn is_log_path(path: &str) -> bool {
    let log = path.ends_with(".log") || path.contains(".log.");
    let place = ["/tmp/", "/run/", "/var/log/", "/opt/var/log/"]
        .iter()
        .any(|place| path.starts_with(place));
    log && place && !path.contains("leveldb")
}

/// A package or app id that may go into a SQL string literal.
pub fn app_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_text() {
        assert_eq!(
            cpu_times("cpu  100 5 50 800 40 3 2 0 0 0\ncpu0 1 2 3 4\nintr 5\n"),
            vec![[1000, 840, 55], [10, 4, 3]]
        );
        let stat = "1234 (Web Content (x)) S 77 2 3 4 5 6 7 8 9 10 70 30 0 0 20 0 9 0 4321 9";
        assert_eq!(
            process_stat(stat),
            Some(Stat {
                comm: "Web Content (x)".into(),
                state: 'S',
                ppid: 77,
                ticks: 100,
                threads: 9,
                started: 4321
            })
        );
        let status = "Name:\tacr\nVmRSS:\t   45000 kB\nVmSwap:\t  1200 kB\n";
        assert_eq!((kb(status, "VmRSS"), kb(status, "VmSwap")), (45000, 1200));
        assert_eq!(kb(status, "VmPeak"), 0);
        let npu = "+-------+--------+----------+------+----------+------------+---------------+\n\
                   |  PID  | Req ID | Model ID | Prio |  Status  |   # Runs   | Avg. Lat (us) |\n\
                   +-------+--------+----------+------+----------+------------+---------------+\n\
                   |  1458 |      1 | 0x1e0001 | High |  Pending |          0 |             0 |\n\
                   |  1458 |      2 | 0x2e0003 | High |  Running |        300 |          2500 |\n";
        assert_eq!(
            npu_requests(npu),
            vec![
                ("1458/1/0x1e0001".into(), 0),
                ("1458/2/0x2e0003".into(), 750_000)
            ]
        );
        assert_eq!(vmstat("pswpin 10\npswpout 20\n", "pswpout"), 20);
        let disks = "179 0 mmcblk0 1 2 100 4 5 6 200 8\n179 1 mmcblk0p1 1 2 50 4 5 6 70 8\n\
                     8 0 sda 1 2 10 4 5 6 20 8\n254 0 zram0 1 2 999 4 5 6 999 8\n";
        assert_eq!(disk_sectors(disks), (110, 220));
        assert_eq!(
            running_apps("\t  com.samsung.tv.csfs (414)\n\t  org.tizen.hbbtv (26704)\njunk\n"),
            vec![
                ("com.samsung.tv.csfs".into(), 414),
                ("org.tizen.hbbtv".into(), 26704)
            ]
        );
        assert_eq!(
            buxton_privilege(
                "[system] db/was/preload_by_country - Write: \
                 'http://tizen.org/privilege/internal/default/public'\n"
            ),
            Some("http://tizen.org/privilege/internal/default/public")
        );
        assert_eq!(buxton_privilege("Error: no such key\n"), None);
        assert_eq!(
            buxton_string("[system] db/was/preload_by_country = String: false\n"),
            Some("false")
        );
        assert_eq!(buxton_string("[system] db/x = Int32: 1\n"), None);
    }

    #[test]
    fn reads_systemctl_show() {
        assert!(unit_name_ok("avocd-launcher.service"));
        assert!(unit_name_ok("getty@tty1.service"));
        for bad in [
            "--all.service",
            "a b.service",
            "*.service",
            "../x.service",
            "x.socket",
            "",
        ] {
            assert!(!unit_name_ok(bad), "{bad}");
        }
        let text = "Id=a.service\nResult=start-limit-hit\nNRestarts=10\n\nId=b.service\nDescription=B = b\n";
        let units = show_properties(text);
        assert_eq!(units.len(), 2);
        assert_eq!(units[0]["NRestarts"], "10");
        assert_eq!(units[1]["Description"], "B = b");
        assert_eq!(
            exec_argv(
                "{ path=/usr/bin/avocd ; argv[]=/usr/bin/avocd -d 1 ; ignore_errors=no ; pid=0 }"
            ),
            Some("/usr/bin/avocd -d 1")
        );
        assert_eq!(exec_argv(""), None);
        assert!(app_id_ok("com.samsung.tv.home-media_2"));
        assert!(is_log_path("/tmp/ira_issue_report_agent_1071.log"));
        assert!(is_log_path("/opt/var/log/appfw/alarmmgr_log/alarmmgr.log"));
        assert!(!is_log_path(
            "/opt/usr/home/owner/apps_rw/x/data/Local Storage/leveldb/000003.log"
        ));
        assert!(!is_log_path("/dev/null"));
        assert!(!app_id_ok("x'; DROP TABLE y"));
    }

    #[test]
    fn groups_processes_by_owner() {
        let cgroup = "8:name=resourced_cgroup:/\n1:name=systemd:/user.slice/user-5001.slice/scim.service/init.scope\n0::/x\n";
        assert_eq!(cgroup_service(cgroup), Some("scim.service"));
        assert_eq!(cgroup_service("1:name=systemd:/init.scope\n"), None);
        let node = |pid, ppid, service, app| Node {
            pid,
            ppid,
            service,
            app,
        };
        let nodes = [
            node(1, 0, None, None),
            node(2, 0, None, None),
            node(586, 2, None, None),
            node(490, 1, Some("avocd-launcher.service"), None),
            node(343, 1, None, None),
            node(2729, 343, None, Some("ug-hbbtv-efl")),
            node(3530, 2729, None, None),
            // A parent that is gone.
            node(9000, 8999, None, None),
        ];
        let owners = owners(&nodes);
        let of = |pid| owners[&pid].as_str();
        assert_eq!(
            [
                of(1),
                of(2),
                of(586),
                of(490),
                of(343),
                of(2729),
                of(3530),
                of(9000)
            ],
            [
                "other",
                "kernel",
                "kernel",
                "avocd-launcher.service",
                "other",
                "ug-hbbtv-efl",
                "ug-hbbtv-efl",
                "other"
            ]
        );
        assert_eq!(
            units("ac.service   loaded active running Start Application Management Daemon\nbad\n"),
            vec![(
                "ac.service".into(),
                "active".into(),
                "running".into(),
                "Start Application Management Daemon".into()
            )]
        );
    }
}
