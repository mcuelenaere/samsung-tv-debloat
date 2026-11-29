//! The System tab, htop-style, from tv-blockd's `system` snapshot: meters
//! for each core, memory, swap and the GPU, then a table of processes or of
//! their owners (systemd service, app, kernel threads, the rest) with the
//! service units' states.

use crate::page::{Block, Chip, Column, Meter, TableRow, Tone};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Cpu,
    Memory,
    Time,
    Pid,
    Name,
}

/// What a focusable part of the System tab does on OK.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Show owners (`true`) or processes.
    Groups(bool),
    Sort(Sort),
    /// Show or hide kernel threads (processes view).
    Kernel,
    /// Show or hide units without processes (groups view).
    Stopped,
    /// A process line (nothing happens on OK yet).
    Process(i64),
    /// Open or close an owner's processes.
    Group(String),
}

/// How the table is shown; kept while the app runs.
#[derive(Debug, Default)]
pub struct View {
    pub groups: bool,
    pub sort: Sort,
    pub kernel: bool,
    pub stopped: bool,
    pub open: BTreeSet<String>,
}

impl View {
    pub fn act(&mut self, action: &Action) {
        match action {
            Action::Groups(groups) => self.groups = *groups,
            Action::Sort(sort) => self.sort = *sort,
            Action::Kernel => self.kernel = !self.kernel,
            Action::Stopped => self.stopped = !self.stopped,
            Action::Process(_) => {}
            Action::Group(key) => {
                if !self.open.remove(key) {
                    self.open.insert(key.clone());
                }
            }
        }
    }
}

struct Process<'a> {
    pid: i64,
    name: &'a str,
    state: &'a str,
    cpu: f64,
    rss_kb: u64,
    swap_kb: u64,
    time: f64,
    owner: &'a str,
}

impl<'a> Process<'a> {
    fn from(value: &'a Value) -> Self {
        Self {
            pid: value["pid"].as_i64().unwrap_or(0),
            name: value["name"].as_str().unwrap_or("?"),
            state: value["state"].as_str().unwrap_or("?"),
            cpu: value["cpu"].as_f64().unwrap_or(0.0),
            rss_kb: value["rss_kb"].as_u64().unwrap_or(0),
            swap_kb: value["swap_kb"].as_u64().unwrap_or(0),
            time: value["time"].as_f64().unwrap_or(0.0),
            owner: value["owner"].as_str().unwrap_or("other"),
        }
    }
}

impl<'a> Process<'a> {
    fn key(&self) -> Key<'a> {
        (
            self.cpu,
            self.rss_kb + self.swap_kb,
            self.time,
            self.pid,
            self.name,
        )
    }
}

/// An owner's processes, summed.
struct Group<'a> {
    key: &'a str,
    processes: Vec<&'a Process<'a>>,
    cpu: f64,
    rss_kb: u64,
    swap_kb: u64,
    time: f64,
}

/// (CPU, memory with swap, CPU time, pid, name) of a process or a group.
type Key<'a> = (f64, u64, f64, i64, &'a str);

impl<'a> Group<'a> {
    fn key(&self) -> Key<'a> {
        (
            self.cpu,
            self.rss_kb + self.swap_kb,
            self.time,
            self.processes.iter().map(|p| p.pid).min().unwrap_or(0),
            self.key,
        )
    }
}

/// Largest first, except PID and name, which go up.
fn order(sort: Sort, a: Key, b: Key) -> Ordering {
    match sort {
        Sort::Cpu => b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)),
        Sort::Memory => b.1.cmp(&a.1),
        Sort::Time => b.2.total_cmp(&a.2),
        Sort::Pid => a.3.cmp(&b.3),
        Sort::Name => a.4.to_lowercase().cmp(&b.4.to_lowercase()),
    }
    .then(a.3.cmp(&b.3))
}

/// htop's sizes: `640K`, `41M`, `1.6G`.
pub fn size(kb: u64) -> String {
    match kb {
        0..1024 => format!("{kb}K"),
        1024..1_048_576 => format!("{}M", (kb + 512) / 1024),
        _ => format!("{:.1}G", kb as f64 / 1_048_576.0),
    }
}

/// htop's TIME+: `41:02.11`, or `3h05:12` past an hour.
pub fn cpu_time(seconds: f64) -> String {
    if seconds < 3600.0 {
        format!("{}:{:05.2}", (seconds / 60.0) as u64, seconds % 60.0)
    } else {
        let whole = seconds as u64;
        format!("{}h{:02}:{:02}", whole / 3600, whole / 60 % 60, whole % 60)
    }
}

/// "3 min ago" for unix time `at`.
pub fn ago(at: i64, now: i64) -> String {
    match (now - at).max(0) {
        0..60 => "just now".into(),
        seconds @ 60..3600 => format!("{} min ago", seconds / 60),
        seconds @ 3600..86_400 => format!("{} h ago", seconds / 3600),
        seconds => format!("{} d ago", seconds / 86_400),
    }
}

fn uptime(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} h {minutes} min"),
        _ => format!("{days} d {hours} h"),
    }
}

/// The line under the title: load, uptime, tasks, failed units and IO.
pub fn summary(system: &Value) -> String {
    let processes = system["processes"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let running = processes
        .iter()
        .filter(|process| process["state"] == "R")
        .count();
    let failed = system["units"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|unit| unit["active"] == "failed")
        .count();
    let kbs = |key: &str| format!("{:.0}", system[key].as_f64().unwrap_or(0.0));
    let mut parts = vec![
        format!("load {}", system["load"].as_str().unwrap_or("?")),
        format!("up {}", uptime(system["uptime_s"].as_u64().unwrap_or(0))),
        format!("{} tasks, {running} running", processes.len()),
    ];
    if failed > 0 {
        parts.push(format!(
            "{failed} failed unit{}",
            if failed == 1 { "" } else { "s" }
        ));
    }
    parts.push(format!(
        "disk {} / {} KB/s",
        kbs("disk_read_kbs"),
        kbs("disk_write_kbs")
    ));
    parts.push(format!(
        "swap {} / {} KB/s",
        kbs("swap_in_kbs"),
        kbs("swap_out_kbs")
    ));
    match system["npu_per_s"].as_f64() {
        None => {}
        Some(0.0) => parts.push("NPU idle".into()),
        Some(rate) => parts.push(format!("NPU {rate:.0} irq/s")),
    }
    parts.join(" \u{00b7} ")
}

/// The System tab's blocks; `wrap` turns its actions into the page's.
pub fn page<A: Clone>(system: &Value, view: &View, wrap: impl Fn(Action) -> A) -> Vec<Block<A>> {
    let kb = |key: &str| system[key].as_u64().unwrap_or(0);
    let gb = |kb: u64| format!("{:.1}G", kb as f64 / 1_048_576.0);
    let share = |part: u64, whole: u64| part as f32 / whole.max(1) as f32;
    let cores: Vec<Meter> = system["cpus"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, core)| {
            let busy = core["busy"].as_f64().unwrap_or(0.0);
            let system = core["system"].as_f64().unwrap_or(0.0).min(busy);
            Meter {
                label: format!("CPU{index}"),
                segments: vec![
                    (((busy - system) / 100.0) as f32, Tone::Primary),
                    ((system / 100.0) as f32, Tone::Danger),
                ],
                text: format!("{busy:.0}%"),
            }
        })
        .collect();
    let total = kb("mem_total_kb");
    let cache = kb("buffers_kb") + kb("cached_kb");
    let used = total.saturating_sub(kb("mem_free_kb") + cache);
    let swap_used = kb("swap_total_kb").saturating_sub(kb("swap_free_kb"));
    let gpu = system["gpu"].as_u64();
    let mut blocks = Vec::new();
    if !cores.is_empty() {
        blocks.push(Block::Meters {
            columns: cores.len().min(4) as i32,
            meters: cores,
        });
    }
    blocks.push(Block::Meters {
        columns: 3,
        meters: vec![
            Meter {
                label: "Mem".into(),
                segments: vec![
                    (share(used, total), Tone::Primary),
                    (share(cache, total), Tone::Normal),
                ],
                text: format!("{} / {}", gb(used), gb(total)),
            },
            Meter {
                label: "Swap".into(),
                segments: vec![(share(swap_used, kb("swap_total_kb")), Tone::Primary)],
                text: format!("{} / {}", size(swap_used), size(kb("swap_total_kb"))),
            },
            Meter {
                label: "GPU".into(),
                segments: vec![(gpu.unwrap_or(0) as f32 / 100.0, Tone::Primary)],
                text: gpu.map_or("?".into(), |gpu| format!("{gpu}%")),
            },
        ],
    });
    let chip = |label: &str, on: bool, action: Action| Chip {
        label: label.into(),
        on,
        action: wrap(action),
    };
    let mut chips = vec![
        chip("Processes", !view.groups, Action::Groups(false)),
        chip("Groups", view.groups, Action::Groups(true)),
    ];
    for (label, sort) in [
        ("by CPU", Sort::Cpu),
        ("by memory", Sort::Memory),
        ("by time", Sort::Time),
        ("by PID", Sort::Pid),
        ("by name", Sort::Name),
    ] {
        chips.push(chip(label, view.sort == sort, Action::Sort(sort)));
    }
    chips.push(if view.groups {
        chip("Stopped units", view.stopped, Action::Stopped)
    } else {
        chip("Kernel threads", view.kernel, Action::Kernel)
    });
    blocks.push(Block::Chips(chips));

    let values: Vec<Process> = system["processes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(Process::from)
        .collect();
    let percent = |value: f64| format!("{value:.1}");
    let mem = |kb: u64| percent(100.0 * kb as f64 / total.max(1) as f64);
    let numbers = |cpu: f64, rss_kb: u64, swap_kb: u64, time: f64| {
        [
            percent(cpu),
            mem(rss_kb),
            size(rss_kb),
            size(swap_kb),
            cpu_time(time),
        ]
    };
    let mut rows = Vec::new();
    let columns = if view.groups {
        let units: BTreeMap<&str, &Value> = system["units"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|unit| Some((unit["unit"].as_str()?, unit)))
            .collect();
        let mut groups: BTreeMap<&str, Group> = BTreeMap::new();
        for process in &values {
            let group = groups.entry(process.owner).or_insert_with(|| Group {
                key: process.owner,
                processes: Vec::new(),
                cpu: 0.0,
                rss_kb: 0,
                swap_kb: 0,
                time: 0.0,
            });
            group.processes.push(process);
            group.cpu += process.cpu;
            group.rss_kb += process.rss_kb;
            group.swap_kb += process.swap_kb;
            group.time += process.time;
        }
        let mut groups: Vec<Group> = groups.into_values().collect();
        let sort = if view.sort == Sort::Pid {
            Sort::Name
        } else {
            view.sort
        };
        groups.sort_by(|a, b| order(sort, a.key(), b.key()));
        // With "Stopped units": units without a process (oneshots,
        // inactive and failed ones). Failed ones go first, the rest last.
        let mut stopped: (Vec<TableRow<A>>, Vec<TableRow<A>>) = (Vec::new(), Vec::new());
        if view.stopped {
            for (name, unit) in &units {
                if groups.iter().any(|group| group.key == *name) {
                    continue;
                }
                let failed = unit["active"] == "failed";
                let row = TableRow {
                    cells: vec![
                        "0".into(),
                        String::new(),
                        String::new(),
                        String::new(),
                        String::new(),
                        String::new(),
                        unit["sub"].as_str().unwrap_or("?").into(),
                        format!("  {name}"),
                        unit["description"].as_str().unwrap_or("").into(),
                    ],
                    action: wrap(Action::Group((*name).to_owned())),
                    dim: !failed,
                    warn: failed,
                };
                if failed {
                    stopped.0.push(row);
                } else {
                    stopped.1.push(row);
                }
            }
        }
        rows.append(&mut stopped.0);
        for group in &groups {
            let unit = units.get(group.key);
            let (state, description) = match (group.key, unit) {
                (_, Some(unit)) => (
                    unit["sub"].as_str().unwrap_or("?"),
                    unit["description"].as_str().unwrap_or(""),
                ),
                ("kernel", None) => ("kernel", "Kernel threads"),
                ("other", None) => (
                    "",
                    "launchpad, boot scripts and other processes outside a service",
                ),
                (key, None) if key.ends_with(".service") => ("user", "User service"),
                _ => ("app", "App"),
            };
            let open = view.open.contains(group.key);
            let [cpu, mem, res, swap, time] =
                numbers(group.cpu, group.rss_kb, group.swap_kb, group.time);
            rows.push(TableRow {
                cells: vec![
                    group.processes.len().to_string(),
                    cpu,
                    mem,
                    res,
                    swap,
                    time,
                    state.into(),
                    format!(
                        "{} {}",
                        if open { "\u{2304}" } else { "\u{203a}" },
                        group.key
                    ),
                    description.into(),
                ],
                action: wrap(Action::Group(group.key.to_owned())),
                dim: false,
                warn: state == "failed",
            });
            if !open {
                continue;
            }
            let mut members = group.processes.clone();
            members.sort_by(|a, b| order(view.sort, a.key(), b.key()));
            for process in members {
                let [cpu, mem, res, swap, time] =
                    numbers(process.cpu, process.rss_kb, process.swap_kb, process.time);
                rows.push(TableRow {
                    cells: vec![
                        String::new(),
                        cpu,
                        mem,
                        res,
                        swap,
                        time,
                        process.state.into(),
                        format!("     {}  {}", process.pid, process.name),
                        String::new(),
                    ],
                    action: wrap(Action::Process(process.pid)),
                    dim: false,
                    warn: false,
                });
            }
        }
        rows.extend(stopped.1);
        let mut description = Column::new("DESCRIPTION", 0, false);
        description.muted = true;
        vec![
            Column::new("TASKS", 70, true),
            Column::new("CPU%", 80, true),
            Column::new("MEM%", 80, true),
            Column::new("RES", 90, true),
            Column::new("SWAP", 90, true),
            Column::new("TIME+", 120, true),
            Column::new("STATE", 100, false),
            Column::new("NAME", 360, false),
            description,
        ]
    } else {
        let mut shown: Vec<&Process> = values
            .iter()
            .filter(|process| view.kernel || process.owner != "kernel")
            .collect();
        shown.sort_by(|a, b| order(view.sort, a.key(), b.key()));
        for process in shown {
            let [cpu, mem, res, swap, time] =
                numbers(process.cpu, process.rss_kb, process.swap_kb, process.time);
            rows.push(TableRow {
                cells: vec![
                    process.pid.to_string(),
                    process.state.into(),
                    cpu,
                    mem,
                    res,
                    swap,
                    time,
                    process.name.into(),
                    // An app's own process: its id is already the name.
                    if process.owner == process.name {
                        "app".into()
                    } else {
                        process.owner.into()
                    },
                ],
                action: wrap(Action::Process(process.pid)),
                dim: false,
                warn: false,
            });
        }
        let mut owner = Column::new("OWNER", 0, false);
        owner.muted = true;
        vec![
            Column::new("PID", 90, true),
            Column::new("S", 24, false),
            Column::new("CPU%", 80, true),
            Column::new("MEM%", 80, true),
            Column::new("RES", 90, true),
            Column::new("SWAP", 90, true),
            Column::new("TIME+", 120, true),
            Column::new("NAME", 360, false),
            owner,
        ]
    };
    blocks.push(Block::Table { columns, rows });
    blocks
}

/// What a Tweaks option's processes use now, or freed when stopped, from
/// the `system` snapshot's `options`.
pub fn tweak_usage(config: &Value, system: &Value, key: &str, now: i64) -> String {
    let mb = |kb: &Value| format!("{} MB", (kb.as_u64().unwrap_or(0) + 512) / 1024);
    let option = &system["options"][key];
    if option["processes"].as_u64().unwrap_or(0) > 0 {
        format!(
            "{} running: {} + {} swap, {}% CPU",
            option["processes"],
            mb(&option["rss_kb"]),
            mb(&option["swap_kb"]),
            option["cpu"]
        )
    } else if option["freed"].is_object() {
        let freed = &option["freed"];
        format!(
            "stopped; freed {} + {} swap {}",
            mb(&freed["rss_kb"]),
            mb(&freed["swap_kb"]),
            ago(freed["at"].as_i64().unwrap_or(0), now)
        )
    } else if config[key] == true {
        "stopped (not measured yet)".into()
    } else {
        "nothing running".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot() -> Value {
        let process = |pid: i64, name: &str, cpu: f64, rss_kb: u64, owner: &str| {
            json!({"pid": pid, "name": name, "state": "S", "cpu": cpu, "rss_kb": rss_kb,
                   "swap_kb": 0, "time": 61.5, "owner": owner})
        };
        json!({
            "cpus": [{"busy": 30.0, "system": 10.0}, {"busy": 5.0, "system": 1.0}],
            "mem_total_kb": 2_000_000, "mem_free_kb": 500_000, "buffers_kb": 100_000,
            "cached_kb": 400_000, "swap_total_kb": 1_048_576, "swap_free_kb": 524_288,
            "gpu": 11, "load": "1.0 0.5 0.2", "uptime_s": 90_000,
            "processes": [
                process(490, "avocd", 2.6, 10_000, "avocd-launcher.service"),
                process(491, "avocd-helper", 0.1, 30_000, "avocd-launcher.service"),
                process(586, "kworker/2:2", 1.1, 0, "kernel"),
                process(2016, "com.samsung.tv.home.media", 0.9, 64_000, "com.samsung.tv.home.media"),
            ],
            "units": [
                {"unit": "avocd-launcher.service", "active": "active", "sub": "running", "description": "AVOC"},
                {"unit": "rct-service.service", "active": "failed", "sub": "failed", "description": "RCT"},
                {"unit": "accounts.service", "active": "inactive", "sub": "dead", "description": "Accounts"},
            ],
        })
    }

    fn table(blocks: &[Block<Action>]) -> &Vec<TableRow<Action>> {
        match blocks.last() {
            Some(Block::Table { rows, .. }) => rows,
            _ => panic!("no table"),
        }
    }

    #[test]
    fn formats_like_htop() {
        assert_eq!(size(640), "640K");
        assert_eq!(size(41_000), "40M");
        assert_eq!(size(1_700_000), "1.6G");
        assert_eq!(cpu_time(2462.11), "41:02.11");
        assert_eq!(cpu_time(5.0), "0:05.00");
        assert_eq!(cpu_time(11_112.0), "3h05:12");
        assert_eq!(uptime(90_000), "1 d 1 h");
        assert_eq!(uptime(1_700), "28 min");
        let line = summary(&snapshot());
        assert!(line.contains("up 1 d 1 h"), "{line}");
        assert!(line.contains("4 tasks, 0 running"), "{line}");
        assert!(line.contains("1 failed unit \u{00b7}"), "{line}");
    }

    #[test]
    fn processes_sort_and_hide_kernel_threads() {
        let system = snapshot();
        let mut view = View::default();
        let blocks = page(&system, &view, |action| action);
        let Block::Meters { columns, meters } = &blocks[0] else {
            panic!("no core meters");
        };
        assert_eq!((*columns, meters.len()), (2, 2));
        assert_eq!(meters[0].text, "30%");
        let rows = table(&blocks);
        let pids: Vec<&str> = rows.iter().map(|row| row.cells[0].as_str()).collect();
        assert_eq!(pids, ["490", "2016", "491"]);
        assert_eq!(rows[0].cells[6], "1:01.50");
        assert_eq!(rows[0].action, Action::Process(490));
        assert_eq!(rows[0].cells[8], "avocd-launcher.service");
        assert_eq!(rows[1].cells[8], "app");
        view.act(&Action::Kernel);
        view.act(&Action::Sort(Sort::Memory));
        let rows = table(&page(&system, &view, |action| action)).clone();
        let pids: Vec<&str> = rows.iter().map(|row| row.cells[0].as_str()).collect();
        assert_eq!(pids, ["2016", "491", "490", "586"]);
    }

    #[test]
    fn groups_sum_open_and_list_stopped_units() {
        let system = snapshot();
        let mut view = View {
            groups: true,
            ..View::default()
        };
        let rows = table(&page(&system, &view, |action| action)).clone();
        let names: Vec<&str> = rows.iter().map(|row| row.cells[7].as_str()).collect();
        assert_eq!(
            names,
            [
                "\u{203a} avocd-launcher.service",
                "\u{203a} kernel",
                "\u{203a} com.samsung.tv.home.media"
            ]
        );
        assert_eq!(rows[0].cells[0], "2");
        assert_eq!(rows[0].cells[1], "2.7");
        assert_eq!(rows[0].cells[6], "running");
        assert_eq!(rows[2].cells[6], "app");
        view.act(&Action::Group("avocd-launcher.service".into()));
        view.act(&Action::Stopped);
        let rows = table(&page(&system, &view, |action| action)).clone();
        let names: Vec<&str> = rows.iter().map(|row| row.cells[7].trim()).collect();
        assert_eq!(
            names,
            [
                "rct-service.service",
                "\u{2304} avocd-launcher.service",
                "490  avocd",
                "491  avocd-helper",
                "\u{203a} kernel",
                "\u{203a} com.samsung.tv.home.media",
                "accounts.service"
            ]
        );
        assert!(rows[0].warn && !rows[0].dim);
        assert!(rows[6].dim && !rows[6].warn);
    }
}
