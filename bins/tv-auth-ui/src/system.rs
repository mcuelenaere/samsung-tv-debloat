//! The System tab, from tv-blockd's `system` snapshot: what runs on the TV
//! as people would describe it. An overview lists services (failed ones
//! first, then TV suite's, then Samsung's, by memory) and apps with what
//! they use; OK opens one: what systemd says about it in words, its
//! processes, command, unit file and, for TV suite's daemons, their log
//! (from tv-blockd's `unit`). The htop-style process table is still there,
//! under "All processes".

use crate::page::{Block, Chip, Column, Meter, Row, TableRow, Tone};
use serde_json::Value;
use std::cmp::Ordering;
use tv_proto::markup::escape;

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
    /// The details of an owner: a service unit, an app, `kernel`, `other`.
    Open(String),
    /// Show or hide the services that are not running.
    Stopped,
    /// Show all Samsung services, or only the largest.
    AllServices,
    /// Show all apps, or only the largest.
    AllApps,
    /// The process table.
    AllProcesses,
    Sort(Sort),
    /// Show or hide kernel threads in the table.
    Kernel,
    /// Show or hide a unit's file.
    File,
    /// A process (nothing happens on OK yet).
    Process(i64),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Screen {
    #[default]
    Overview,
    Detail(String),
    Processes,
}

/// Where the tab is and how it shows things; kept while the app runs.
#[derive(Debug, Default)]
pub struct View {
    pub screen: Screen,
    pub sort: Sort,
    pub kernel: bool,
    pub stopped: bool,
    pub file: bool,
    pub all_services: bool,
    pub all_apps: bool,
}

impl View {
    pub fn act(&mut self, action: &Action) {
        match action {
            Action::Open(key) => {
                self.screen = Screen::Detail(key.clone());
                self.file = false;
            }
            Action::Stopped => self.stopped = !self.stopped,
            Action::AllServices => self.all_services = !self.all_services,
            Action::AllApps => self.all_apps = !self.all_apps,
            Action::AllProcesses => self.screen = Screen::Processes,
            Action::Sort(sort) => self.sort = *sort,
            Action::Kernel => self.kernel = !self.kernel,
            Action::File => self.file = !self.file,
            Action::Process(_) => {}
        }
    }

    /// BACK: from a detail page or the table to the overview, with the row
    /// that opened it to focus there; `None` on the overview.
    pub fn back(&mut self) -> Option<Action> {
        match std::mem::take(&mut self.screen) {
            Screen::Overview => None,
            Screen::Detail(key) => Some(Action::Open(key)),
            Screen::Processes => Some(Action::AllProcesses),
        }
    }

    /// The unit whose details (tv-blockd's `unit`) the page shows.
    pub fn unit(&self) -> Option<&str> {
        match &self.screen {
            Screen::Detail(key) if key.ends_with(".service") => Some(key),
            _ => None,
        }
    }
}

/// The page for the screen: its title, the line under it and its blocks.
pub struct Page<A> {
    pub title: String,
    pub status: String,
    pub blocks: Vec<Block<A>>,
}

struct Process<'a> {
    pid: i64,
    name: &'a str,
    state: &'a str,
    cpu: f64,
    rss_kb: u64,
    swap_kb: u64,
    time: f64,
    started_s: u64,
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
            started_s: value["started_s"].as_u64().unwrap_or(0),
            owner: value["owner"].as_str().unwrap_or("other"),
        }
    }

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

/// (CPU, memory with swap, CPU time, pid, name).
type Key<'a> = (f64, u64, f64, i64, &'a str);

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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// TV suite's own daemons (`tv-*.service`).
    Suite,
    Service,
    App,
    Kernel,
    Other,
}

/// What runs under one owner, summed.
struct Owner<'a> {
    key: &'a str,
    kind: Kind,
    processes: Vec<&'a Process<'a>>,
    rss_kb: u64,
    swap_kb: u64,
    cpu: f64,
    /// Seconds after boot its first process started.
    started_s: u64,
}

fn kind(key: &str) -> Kind {
    match key {
        "kernel" => Kind::Kernel,
        "other" => Kind::Other,
        key if key.starts_with("tv-") && key.ends_with(".service") => Kind::Suite,
        key if key.ends_with(".service") => Kind::Service,
        _ => Kind::App,
    }
}

/// The owners of `processes`, largest in memory first.
fn owners<'a>(processes: &'a [Process<'a>]) -> Vec<Owner<'a>> {
    let mut owners: Vec<Owner> = Vec::new();
    for process in processes {
        let at = match owners.iter().position(|owner| owner.key == process.owner) {
            Some(at) => at,
            None => {
                owners.push(Owner {
                    key: process.owner,
                    kind: kind(process.owner),
                    processes: Vec::new(),
                    rss_kb: 0,
                    swap_kb: 0,
                    cpu: 0.0,
                    started_s: u64::MAX,
                });
                owners.len() - 1
            }
        };
        let owner = &mut owners[at];
        owner.processes.push(process);
        owner.rss_kb += process.rss_kb;
        owner.swap_kb += process.swap_kb;
        owner.cpu += process.cpu;
        owner.started_s = owner.started_s.min(process.started_s);
    }
    owners.sort_by(|a, b| {
        (b.rss_kb + b.swap_kb)
            .cmp(&(a.rss_kb + a.swap_kb))
            .then(a.key.cmp(b.key))
    });
    owners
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

/// "40 s", "12 min", "2 h 5 min", "3 d 4 h".
fn duration(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{seconds} s"),
        (0, 0, _) => format!("{minutes} min"),
        (0, _, 0) => format!("{hours} h"),
        (0, _, _) => format!("{hours} h {minutes} min"),
        _ => format!("{days} d {hours} h"),
    }
}

/// How long something has run: "since boot" when it started with the TV.
fn running(started_s: u64, uptime_s: u64) -> String {
    if started_s <= 120 {
        "since boot".into()
    } else {
        format!("for {}", duration(uptime_s.saturating_sub(started_s)))
    }
}

fn megabytes(kb: u64) -> String {
    if kb < 1024 {
        format!("{kb} KB")
    } else {
        format!("{} MB", (kb + 512) / 1024)
    }
}

/// "11 MB + 3 MB swap · 1.2% CPU" (swap and CPU only when they matter).
fn usage(rss_kb: u64, swap_kb: u64, cpu: f64) -> String {
    if rss_kb + swap_kb == 0 {
        // Kernel threads: no memory of their own.
        return format!("{cpu:.1}% CPU");
    }
    let mut text = megabytes(rss_kb);
    if swap_kb >= 1024 {
        text += &format!(" + {} swap", megabytes(swap_kb));
    }
    if cpu >= 0.5 {
        text += &format!(" \u{00b7} {cpu:.1}% CPU");
    }
    text
}

/// `text` with a capital first letter, unless its first word is a name
/// (`tv-auth`, `iPhone`, `dlog2`).
fn capitalized(text: &str) -> String {
    let first = text.split_whitespace().next().unwrap_or_default();
    if !first.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return text.to_owned();
    }
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A name as words: `avocd-launcher.service` → "Avocd launcher",
/// `com.samsung.tv.aov-service` → "Aov service".
fn words(name: &str) -> String {
    let name = name.strip_suffix(".service").unwrap_or(name);
    let last = name.rsplit('.').next().unwrap_or(name);
    capitalized(&last.replace(['-', '_'], " "))
}

/// A unit's title: its description, unless that only repeats the name;
/// without a leading "Start (the)" and a final full stop.
fn unit_title(unit: &str, description: &str) -> String {
    let bare = unit.strip_suffix(".service").unwrap_or(unit);
    if description.is_empty() || description == unit || description == bare {
        return words(unit);
    }
    let rest = ["Start the ", "Start "]
        .iter()
        .find_map(|prefix| description.strip_prefix(prefix))
        .unwrap_or(description);
    capitalized(rest.trim_end_matches('.'))
}

/// An app's title: its label from the package database, or its id as words.
fn app_title(app: &str, labels: &Value) -> String {
    match labels[app].as_str() {
        Some(label) if label != app => capitalized(label),
        _ => words(app),
    }
}

/// The tweak behind a tv-blockd option key.
fn tweak(key: &str) -> &'static str {
    match key {
        "telemetry" => "Stop telemetry services",
        "airplay" => "Turn off the AirPlay receiver",
        "multiview_preload" => "Don't preload Multi View",
        "app_preload" => "Don't preload streaming apps",
        "disable_hbbtv" => "Disable HbbTV",
        "disable_acr" => "Disable ACR",
        "disable_ads" => "Disable targeted ads",
        _ => "a tweak",
    }
}

fn signal(number: &str) -> String {
    match number {
        "4" => "illegal instruction".into(),
        "6" => "abort".into(),
        "7" => "bus error".into(),
        "9" => "killed".into(),
        "11" => "segmentation fault".into(),
        "15" => "terminated".into(),
        other => format!("signal {other}"),
    }
}

/// Why a unit failed, from systemd's `Result`, restart count and main
/// process exit (`ExecMainCode` 1 exited, 2 killed, 3 dumped core).
fn failure(result: &str, restarts: u64, code: &str, status: &str) -> String {
    match result {
        "start-limit-hit" if restarts > 0 => {
            format!("kept stopping soon after it started ({restarts} restarts), so systemd gave up")
        }
        "start-limit-hit" => "started too often in a short time, so systemd gave up".into(),
        "exit-code" => format!("quit with error code {status}"),
        "signal" if code == "2" => format!("was stopped by a signal ({})", signal(status)),
        "signal" | "core-dump" => format!("crashed ({})", signal(status)),
        "timeout" => "did not finish starting in time".into(),
        "watchdog" => "stopped responding".into(),
        "oom-kill" => "was killed for using too much memory".into(),
        "resources" => "could not get what it needs to start".into(),
        "" | "success" => "failed".into(),
        other => format!("failed ({other})"),
    }
}

/// A unit from the snapshot's `units`.
fn unit_entry<'a>(system: &'a Value, unit: &str) -> Option<&'a Value> {
    system["units"]
        .as_array()?
        .iter()
        .find(|entry| entry["unit"] == unit)
}

/// What a unit with no process is doing, in words.
fn idle_state(unit: &Value) -> String {
    let field = |key: &str| unit[key].as_str().unwrap_or_default();
    if let Some(key) = unit["stopped_by"].as_str() {
        return format!("stopped by TV suite (\u{201c}{}\u{201d})", tweak(key));
    }
    match (field("active"), field("sub")) {
        ("failed", _) => failure(
            field("result"),
            unit["restarts"].as_u64().unwrap_or(0),
            field("exit_code"),
            field("exit_status"),
        ),
        ("active", "exited") => "ran at start and finished".into(),
        ("inactive", _) => "not running".into(),
        (_, "auto-restart") => "waiting to restart".into(),
        ("activating", _) => "starting".into(),
        ("deactivating", _) => "stopping".into(),
        (active, sub) => format!("{active} ({sub})"),
    }
}

/// The tab's page for `view`; `unit` is tv-blockd's `unit` answer for the
/// unit on screen, `now` the unix time.
pub fn page<A: Clone>(
    system: &Value,
    unit: Option<&Value>,
    view: &View,
    now: i64,
    wrap: impl Fn(Action) -> A,
) -> Page<A> {
    let processes: Vec<Process> = system["processes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(Process::from)
        .collect();
    match &view.screen {
        Screen::Overview => overview(system, &processes, view, &wrap),
        Screen::Detail(key) => detail(system, &processes, key, unit, view, now, &wrap),
        Screen::Processes => table(system, &processes, view, &wrap),
    }
}

/// CPU (user and system), memory (used and cache), swap and GPU.
fn meters<A>(system: &Value) -> Block<A> {
    let kb = |key: &str| system[key].as_u64().unwrap_or(0);
    let gb = |kb: u64| format!("{:.1} GB", kb as f64 / 1_048_576.0);
    let share = |part: u64, whole: u64| part as f32 / whole.max(1) as f32;
    let busy = system["cpu"].as_f64().unwrap_or(0.0);
    let kernel = system["cpu_system"].as_f64().unwrap_or(0.0).min(busy);
    let total = kb("mem_total_kb");
    let cache = kb("buffers_kb") + kb("cached_kb");
    let used = total.saturating_sub(kb("mem_free_kb") + cache);
    let swap_total = kb("swap_total_kb");
    let swap_used = swap_total.saturating_sub(kb("swap_free_kb"));
    let gpu = system["gpu"].as_u64();
    Block::Meters {
        columns: 4,
        meters: vec![
            Meter {
                label: "CPU".into(),
                segments: vec![
                    (((busy - kernel) / 100.0) as f32, Tone::Primary),
                    ((kernel / 100.0) as f32, Tone::Danger),
                ],
                text: format!("{busy:.0}%"),
            },
            Meter {
                label: "Memory".into(),
                segments: vec![
                    (share(used, total), Tone::Primary),
                    (share(cache, total), Tone::Normal),
                ],
                text: format!("{} of {}", gb(used), gb(total)),
            },
            Meter {
                label: "Swap".into(),
                segments: vec![(share(swap_used, swap_total), Tone::Primary)],
                text: format!("{} of {}", gb(swap_used), gb(swap_total)),
            },
            Meter {
                label: "GPU".into(),
                segments: vec![(gpu.unwrap_or(0) as f32 / 100.0, Tone::Primary)],
                text: gpu.map_or("?".into(), |gpu| format!("{gpu}%")),
            },
        ],
    }
}

/// How many services and apps the overview shows before "All ...".
const SHOWN: usize = 10;

/// The [`SHOWN`] largest of `rows`, then a row that shows the rest; with
/// `all`, that row stays in the same place (so focus does) and the rest
/// follow it.
fn shorten<A>(rows: &mut Vec<Row<A>>, all: bool, what: &str, toggle: A) {
    let total = rows.len();
    if total <= SHOWN {
        return;
    }
    let row = if all {
        Row::link(
            format!("Only the {SHOWN} largest {what}"),
            format!("All {total} are below, largest in memory first"),
            toggle,
        )
    } else {
        rows.truncate(SHOWN);
        Row::link(
            format!("All {total} {what}"),
            format!("{} more, using less memory", total - SHOWN),
            toggle,
        )
    };
    rows.insert(SHOWN, row);
}

fn overview<A: Clone>(
    system: &Value,
    processes: &[Process],
    view: &View,
    wrap: &impl Fn(Action) -> A,
) -> Page<A> {
    let uptime = system["uptime_s"].as_u64().unwrap_or(0);
    let labels = &system["labels"];
    let owners = owners(processes);
    let units: &[Value] = system["units"].as_array().map_or(&[], Vec::as_slice);
    let mut blocks = vec![meters(system)];

    let failed: Vec<Row<A>> = units
        .iter()
        .filter(|unit| unit["active"] == "failed" && unit["stopped_by"].is_null())
        .map(|unit| {
            let name = unit["unit"].as_str().unwrap_or("?");
            let mut row = Row::link(
                unit_title(name, unit["description"].as_str().unwrap_or("")),
                format!("{name} \u{00b7} {}", idle_state(unit)),
                wrap(Action::Open(name.into())),
            );
            row.dim = false;
            row
        })
        .collect();
    let needs_attention = failed.len();
    if !failed.is_empty() {
        blocks.push(Block::Section("Needs attention".into()));
        blocks.push(Block::Rows(failed));
    }

    let service_row = |owner: &Owner| {
        let unit = unit_entry(system, owner.key);
        let description = unit
            .and_then(|unit| unit["description"].as_str())
            .unwrap_or("");
        let mut facts = vec![owner.key.to_owned()];
        if owner.processes.len() > 1 {
            facts.push(format!("{} processes", owner.processes.len()));
        }
        facts.push(usage(owner.rss_kb, owner.swap_kb, owner.cpu));
        match unit.and_then(|unit| unit["sub"].as_str()) {
            Some("running") | None => {
                facts.push(format!("running {}", running(owner.started_s, uptime)))
            }
            Some(_) => facts.push(idle_state(unit.unwrap_or(&Value::Null))),
        }
        Row::link(
            unit_title(owner.key, description),
            facts.join(" \u{00b7} "),
            wrap(Action::Open(owner.key.into())),
        )
    };
    for (title, kind) in [
        ("TV suite", Kind::Suite),
        ("Samsung services", Kind::Service),
    ] {
        let mut rows: Vec<Row<A>> = owners
            .iter()
            .filter(|owner| owner.kind == kind)
            .map(service_row)
            .collect();
        if kind == Kind::Service {
            shorten(
                &mut rows,
                view.all_services,
                "services",
                wrap(Action::AllServices),
            );
        }
        if !rows.is_empty() {
            blocks.push(Block::Section(title.into()));
            blocks.push(Block::Rows(rows));
        }
    }
    let apps: Vec<Row<A>> = owners
        .iter()
        .filter(|owner| owner.kind == Kind::App)
        .map(|owner| {
            Row::link(
                app_title(owner.key, labels),
                format!(
                    "{} \u{00b7} {} \u{00b7} running {}",
                    owner.key,
                    usage(owner.rss_kb, owner.swap_kb, owner.cpu),
                    running(owner.started_s, uptime)
                ),
                wrap(Action::Open(owner.key.into())),
            )
        })
        .collect();
    let app_count = apps.len();
    let mut apps = apps;
    shorten(&mut apps, view.all_apps, "apps", wrap(Action::AllApps));
    if !apps.is_empty() {
        blocks.push(Block::Section("Apps".into()));
        blocks.push(Block::Rows(apps));
    }

    // Units with no process: stopped by a tweak, finished, not running.
    let mut idle: Vec<&Value> = units
        .iter()
        .filter(|unit| {
            let name = unit["unit"].as_str().unwrap_or_default();
            !owners.iter().any(|owner| owner.key == name)
                && !(unit["active"] == "failed" && unit["stopped_by"].is_null())
        })
        .collect();
    idle.sort_by_key(|unit| {
        (
            unit["stopped_by"].is_null(),
            unit["sub"] != "exited",
            unit["unit"].as_str().unwrap_or_default().to_owned(),
        )
    });
    let by_tweaks = idle
        .iter()
        .filter(|unit| !unit["stopped_by"].is_null())
        .count();
    let finished = idle.iter().filter(|unit| unit["sub"] == "exited").count();
    let group = |key: &str, title: &str, what: &str| {
        owners.iter().find(|owner| owner.key == key).map(|owner| {
            Row::link(
                title,
                format!(
                    "{what} \u{00b7} {} \u{00b7} {}",
                    match (key, owner.processes.len()) {
                        ("kernel", 1) => "1 thread".to_owned(),
                        ("kernel", count) => format!("{count} threads"),
                        (_, 1) => "1 process".to_owned(),
                        (_, count) => format!("{count} processes"),
                    },
                    usage(owner.rss_kb, owner.swap_kb, owner.cpu)
                ),
                wrap(Action::Open(key.into())),
            )
        })
    };
    let mut more = vec![Row::link(
        "All processes",
        format!(
            "The full table, sortable like htop \u{00b7} {} processes",
            processes.len()
        ),
        wrap(Action::AllProcesses),
    )];
    more.extend(group("kernel", "Kernel threads", "Run by the Linux kernel"));
    more.extend(group(
        "other",
        "Other processes",
        "The app launcher, boot scripts and others outside a service",
    ));
    more.push(Row::link(
        "Stopped services",
        format!(
            "{} not running \u{00b7} {by_tweaks} stopped by TV suite \u{00b7} {finished} ran at start and finished",
            idle.len()
        ),
        wrap(Action::Stopped),
    ));
    blocks.push(Block::Section("More".into()));
    blocks.push(Block::Rows(more));
    if view.stopped {
        blocks.push(Block::Rows(
            idle.iter()
                .map(|unit| {
                    let name = unit["unit"].as_str().unwrap_or("?");
                    let mut row = Row::link(
                        unit_title(name, unit["description"].as_str().unwrap_or("")),
                        format!("{name} \u{00b7} {}", idle_state(unit)),
                        wrap(Action::Open(name.into())),
                    );
                    row.dim = unit["stopped_by"].is_null();
                    row
                })
                .collect(),
        ));
    }

    let services = owners
        .iter()
        .filter(|owner| matches!(owner.kind, Kind::Suite | Kind::Service))
        .count();
    let mut status = vec![
        format!("Up {}", duration(uptime)),
        format!("{services} services and {app_count} apps running"),
    ];
    if needs_attention > 0 {
        status.push(format!("{needs_attention} need attention"));
    }
    status.push(format!(
        "storage {:.0} KB/s read, {:.0} KB/s written",
        system["disk_read_kbs"].as_f64().unwrap_or(0.0),
        system["disk_write_kbs"].as_f64().unwrap_or(0.0)
    ));
    Page {
        title: "System".into(),
        status: status.join(" \u{00b7} "),
        blocks,
    }
}

fn detail<A: Clone>(
    system: &Value,
    processes: &[Process],
    key: &str,
    unit: Option<&Value>,
    view: &View,
    now: i64,
    wrap: &impl Fn(Action) -> A,
) -> Page<A> {
    let uptime = system["uptime_s"].as_u64().unwrap_or(0);
    let owners = owners(processes);
    let owner = owners.iter().find(|owner| owner.key == key);
    let entry = unit_entry(system, key);
    let properties = unit.map(|unit| &unit["properties"]);
    let property = |name: &str| {
        properties
            .and_then(|properties| properties[name].as_str())
            .unwrap_or_default()
    };
    let kind = kind(key);
    let description = entry
        .and_then(|entry| entry["description"].as_str())
        .or(properties.and_then(|properties| properties["Description"].as_str()))
        .unwrap_or("");
    let title = match kind {
        Kind::Suite | Kind::Service => unit_title(key, description),
        Kind::App => app_title(key, &system["labels"]),
        Kind::Kernel => "Kernel threads".into(),
        Kind::Other => "Other processes".into(),
    };
    let restart = match property("Restart") {
        "always" => Some("restarts automatically"),
        "on-failure" => Some("restarts if it fails"),
        "on-abnormal" | "on-abort" | "on-watchdog" => Some("restarts if it crashes"),
        "no" => Some("not restarted when it stops"),
        _ => None,
    };
    let state = match (owner, entry) {
        (Some(owner), _) => format!("running {}", running(owner.started_s, uptime)),
        (None, Some(entry)) => idle_state(entry),
        (None, None) => "not running".into(),
    };
    let status = match kind {
        Kind::Suite | Kind::Service => {
            let mut parts = vec![key.to_owned(), state.clone()];
            parts.extend(restart.map(str::to_owned));
            parts.join(" \u{00b7} ")
        }
        Kind::App => format!("{key} \u{00b7} app \u{00b7} {state}"),
        Kind::Kernel => "Threads of the Linux kernel itself".into(),
        Kind::Other => "The app launcher, boot scripts and others outside a service".into(),
    };

    let mut blocks = Vec::new();
    let (rss_kb, swap_kb, cpu, count) = owner.map_or((0, 0, 0.0, 0), |owner| {
        (
            owner.rss_kb,
            owner.swap_kb,
            owner.cpu,
            owner.processes.len(),
        )
    });
    let mut tiles = vec![
        (
            megabytes(rss_kb),
            if swap_kb >= 1024 {
                format!("memory, + {} in swap", megabytes(swap_kb))
            } else {
                "memory".into()
            },
        ),
        (format!("{cpu:.1}%"), "CPU".into()),
        (
            count.to_string(),
            if count == 1 { "process" } else { "processes" }.into(),
        ),
        (
            owner.map_or("\u{2014}".into(), |owner| {
                if owner.started_s <= 120 {
                    "boot".into()
                } else {
                    duration(uptime.saturating_sub(owner.started_s))
                }
            }),
            owner.map_or("not running".into(), |owner| {
                if owner.started_s <= 120 {
                    "running since".into()
                } else {
                    "running for".into()
                }
            }),
        ),
    ];
    if matches!(kind, Kind::Suite | Kind::Service) {
        tiles.push((
            properties.map_or("\u{2026}".into(), |_| property("NRestarts").to_owned()),
            "restarts".into(),
        ));
    }
    // Nothing running: the tiles would only say zero.
    if owner.is_some() {
        blocks.push(Block::Tiles(tiles));
    }

    if matches!(kind, Kind::Suite | Kind::Service) {
        let mut sentences = Vec::new();
        match (owner, entry) {
            (_, Some(entry)) if !entry["stopped_by"].is_null() => sentences.push(format!(
                "Stopped by TV suite while \u{201c}{}\u{201d} is on in Tweaks.",
                tweak(entry["stopped_by"].as_str().unwrap_or_default())
            )),
            (Some(owner), _) => sentences.push(format!(
                "Running normally {}.",
                running(owner.started_s, uptime)
            )),
            (None, Some(entry)) if entry["active"] == "failed" => {
                sentences.push(format!("Failed: it {}.", idle_state(entry)))
            }
            (None, Some(entry)) => sentences.push(format!("{}.", capitalized(&idle_state(entry)))),
            (None, None) => sentences.push("Not running.".into()),
        }
        if properties.is_some() {
            let list = |name: &str| {
                property(name)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            if !property("TriggeredBy").is_empty() {
                sentences.push(format!("Started when {} needs it.", list("TriggeredBy")));
            } else if !property("WantedBy").is_empty() {
                sentences.push(format!("Started at boot as part of {}.", list("WantedBy")));
            } else if !property("RequiredBy").is_empty() {
                sentences.push(format!(
                    "Started for {}, which needs it.",
                    list("RequiredBy")
                ));
            } else {
                sentences.push(
                    "Nothing starts it at boot; another service or app starts it when needed."
                        .into(),
                );
            }
            match property("Restart") {
                "always" => sentences.push("systemd restarts it whenever it stops.".into()),
                "on-failure" => sentences.push("systemd restarts it if it fails.".into()),
                "on-abnormal" | "on-abort" | "on-watchdog" => {
                    sentences.push("systemd restarts it if it crashes.".into())
                }
                _ => sentences.push("systemd does not restart it when it stops.".into()),
            }
            if property("UnitFileState").starts_with("masked") {
                sentences.push("It is masked: systemd will not start it.".into());
            }
        } else {
            sentences.push("Asking systemd\u{2026}".into());
        }
        blocks.push(Block::Section("Status".into()));
        blocks.push(Block::Paragraph {
            markup: escape(&sentences.join(" ")),
            size: 24,
        });
    }

    if let Some(owner) = owner {
        let mut members = owner.processes.clone();
        members.sort_by(|a, b| order(Sort::Memory, a.key(), b.key()));
        blocks.push(Block::Section(if kind == Kind::Kernel {
            "Threads".into()
        } else {
            "Processes".into()
        }));
        blocks.push(Block::Rows(
            members
                .iter()
                .map(|process| {
                    Row::item(
                        process.name,
                        format!(
                            "{} \u{00b7} running {}",
                            usage(process.rss_kb, process.swap_kb, process.cpu),
                            running(process.started_s, uptime)
                        ),
                        wrap(Action::Process(process.pid)),
                    )
                })
                .collect(),
        ));
    }

    if matches!(kind, Kind::Suite | Kind::Service) {
        let loading = || -> String {
            if properties.is_some() {
                "unknown".into()
            } else {
                "\u{2026}".into()
            }
        };
        let or_loading = |value: &str| {
            if value.is_empty() {
                loading()
            } else {
                value.to_owned()
            }
        };
        blocks.push(Block::Section("Details".into()));
        blocks.push(Block::Rows(vec![
            Row::text("Command", or_loading(property("ExecStart"))),
            Row::link(
                if view.file {
                    "Unit file (shown below)"
                } else {
                    "Unit file"
                },
                or_loading(property("FragmentPath")),
                wrap(Action::File),
            ),
        ]));
        if view.file {
            let file = unit.and_then(|unit| unit["file"].as_str()).unwrap_or("");
            blocks.push(Block::Paragraph {
                markup: escape(file.trim_end()).replace('\n', "<br/>"),
                size: 22,
            });
        }
        blocks.push(Block::Section("Log".into()));
        let markup = match unit.map(|unit| &unit["log"]) {
            Some(Value::String(log)) if !log.trim().is_empty() => log
                .lines()
                .rev()
                .map(|line| match line.split_once(' ') {
                    Some((at, rest))
                        if at.len() == 10 && at.bytes().all(|b| b.is_ascii_digit()) =>
                    {
                        format!(
                            "<muted>{}</muted>  {}",
                            ago(at.parse().unwrap_or(0), now),
                            escape(rest)
                        )
                    }
                    _ => escape(line),
                })
                .collect::<Vec<_>>()
                .join("<br/>"),
            Some(Value::String(_)) => "<muted>Its log is empty.</muted>".into(),
            Some(_) => "<muted>Samsung's firmware keeps no log for this service: journald is off \
                        and its output goes to /dev/null.</muted>"
                .into(),
            None => "<muted>\u{2026}</muted>".into(),
        };
        blocks.push(Block::Paragraph { markup, size: 22 });
    }
    if owner.is_none() && !matches!(kind, Kind::Suite | Kind::Service) {
        blocks.push(Block::Paragraph {
            markup: "<muted>Nothing of it is running now.</muted>".into(),
            size: 24,
        });
    }
    Page {
        title,
        status,
        blocks,
    }
}

/// The line over the process table: load, uptime, tasks and IO.
fn table_summary(system: &Value, processes: &[Process]) -> String {
    let running = processes
        .iter()
        .filter(|process| process.state == "R")
        .count();
    let kbs = |key: &str| format!("{:.0}", system[key].as_f64().unwrap_or(0.0));
    let mut parts = vec![
        format!("load {}", system["load"].as_str().unwrap_or("?")),
        format!("up {}", duration(system["uptime_s"].as_u64().unwrap_or(0))),
        format!("{} tasks, {running} running", processes.len()),
        format!(
            "disk {} / {} KB/s",
            kbs("disk_read_kbs"),
            kbs("disk_write_kbs")
        ),
        format!("swap {} / {} KB/s", kbs("swap_in_kbs"), kbs("swap_out_kbs")),
    ];
    match system["npu_per_s"].as_f64() {
        None => {}
        Some(0.0) => parts.push("NPU idle".into()),
        Some(rate) => parts.push(format!("NPU {rate:.0} irq/s")),
    }
    parts.join(" \u{00b7} ")
}

/// The htop-style table: per-core meters, sort chips, every process.
fn table<A: Clone>(
    system: &Value,
    processes: &[Process],
    view: &View,
    wrap: &impl Fn(Action) -> A,
) -> Page<A> {
    let mut blocks = Vec::new();
    let cores: Vec<Meter> = system["cpus"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, core)| {
            let busy = core["busy"].as_f64().unwrap_or(0.0);
            let kernel = core["system"].as_f64().unwrap_or(0.0).min(busy);
            Meter {
                label: format!("CPU{index}"),
                segments: vec![
                    (((busy - kernel) / 100.0) as f32, Tone::Primary),
                    ((kernel / 100.0) as f32, Tone::Danger),
                ],
                text: format!("{busy:.0}%"),
            }
        })
        .collect();
    if !cores.is_empty() {
        blocks.push(Block::Meters {
            columns: cores.len().min(4) as i32,
            meters: cores,
        });
    }
    let chip = |label: &str, on: bool, action: Action| Chip {
        label: label.into(),
        on,
        action: wrap(action),
    };
    let mut chips: Vec<Chip<A>> = [
        ("by CPU", Sort::Cpu),
        ("by memory", Sort::Memory),
        ("by time", Sort::Time),
        ("by PID", Sort::Pid),
        ("by name", Sort::Name),
    ]
    .into_iter()
    .map(|(label, sort)| chip(label, view.sort == sort, Action::Sort(sort)))
    .collect();
    chips.push(chip("Kernel threads", view.kernel, Action::Kernel));
    blocks.push(Block::Chips(chips));
    let total = system["mem_total_kb"].as_u64().unwrap_or(0).max(1);
    let mut shown: Vec<&Process> = processes
        .iter()
        .filter(|process| view.kernel || process.owner != "kernel")
        .collect();
    shown.sort_by(|a, b| order(view.sort, a.key(), b.key()));
    let rows = shown
        .iter()
        .map(|process| TableRow {
            cells: vec![
                process.pid.to_string(),
                process.state.into(),
                format!("{:.1}", process.cpu),
                format!("{:.1}", 100.0 * process.rss_kb as f64 / total as f64),
                size(process.rss_kb),
                size(process.swap_kb),
                cpu_time(process.time),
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
        })
        .collect();
    let mut owner = Column::new("OWNER", 0, false);
    owner.muted = true;
    blocks.push(Block::Table {
        columns: vec![
            Column::new("PID", 90, true),
            Column::new("S", 24, false),
            Column::new("CPU%", 80, true),
            Column::new("MEM%", 80, true),
            Column::new("RES", 90, true),
            Column::new("SWAP", 90, true),
            Column::new("TIME+", 120, true),
            Column::new("NAME", 360, false),
            owner,
        ],
        rows,
    });
    Page {
        title: "All processes".into(),
        status: table_summary(system, processes),
        blocks,
    }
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
        let process = |pid: i64, name: &str, cpu: f64, rss_kb: u64, owner: &str, started_s: u64| {
            json!({"pid": pid, "name": name, "state": "S", "cpu": cpu, "rss_kb": rss_kb,
                   "swap_kb": 3000, "time": 61.5, "owner": owner, "started_s": started_s})
        };
        json!({
            "cpu": 30.0, "cpu_system": 10.0,
            "cpus": [{"busy": 30.0, "system": 10.0}, {"busy": 5.0, "system": 1.0}],
            "mem_total_kb": 2_000_000, "mem_free_kb": 500_000, "buffers_kb": 100_000,
            "cached_kb": 400_000, "swap_total_kb": 1_048_576, "swap_free_kb": 524_288,
            "gpu": 11, "load": "1.0 0.5 0.2", "uptime_s": 7_500,
            "labels": {"com.samsung.tv.home.media": "HomeMedia"},
            "processes": [
                process(490, "avocd", 2.6, 10_000, "avocd-launcher.service", 1),
                process(491, "avocd-helper", 0.1, 30_000, "avocd-launcher.service", 2),
                process(586, "kworker/2:2", 1.1, 0, "kernel", 0),
                process(2933, "tv-blockd", 1.0, 4_000, "tv-blockd.service", 6_000),
                process(2016, "DN_v.home.media", 0.9, 64_000, "com.samsung.tv.home.media", 300),
            ],
            "units": [
                {"unit": "avocd-launcher.service", "active": "active", "sub": "running",
                 "description": "AvoutputControl-launcher service"},
                {"unit": "tv-blockd.service", "active": "active", "sub": "running",
                 "description": "tv-blockd ad, tracking and update blocker"},
                {"unit": "rct-service.service", "active": "failed", "sub": "failed",
                 "description": "Listening and parsing RCT table in the stream.",
                 "result": "start-limit-hit", "restarts": 10, "exit_code": "1", "exit_status": "0"},
                {"unit": "adagent-service.service", "active": "failed", "sub": "failed",
                 "description": "adagent-service.service", "stopped_by": "telemetry",
                 "result": "exit-code", "restarts": 0, "exit_code": "1", "exit_status": "255"},
                {"unit": "boot-setup.service", "active": "active", "sub": "exited",
                 "description": "Start the boot setup"},
                {"unit": "accounts.service", "active": "inactive", "sub": "dead",
                 "description": "Accounts service"},
            ],
        })
    }

    fn rows(blocks: &[Block<Action>], section: &str) -> Vec<(String, String)> {
        let at = blocks
            .iter()
            .position(|block| *block == Block::Section(section.into()))
            .unwrap_or_else(|| panic!("no section {section}"));
        match &blocks[at + 1] {
            Block::Rows(rows) => rows
                .iter()
                .map(|row| (row.title.clone(), row.subtitle.clone()))
                .collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn words_for_people() {
        assert_eq!(size(41_000), "40M");
        assert_eq!(cpu_time(2462.11), "41:02.11");
        assert_eq!(cpu_time(11_112.0), "3h05:12");
        assert_eq!(duration(40), "40 s");
        assert_eq!(duration(1_700), "28 min");
        assert_eq!(duration(7_200), "2 h");
        assert_eq!(duration(90_000), "1 d 1 h");
        assert_eq!(running(30, 9_000), "since boot");
        assert_eq!(running(1_800, 9_000), "for 2 h");
        assert_eq!(usage(10_000, 3_000, 0.2), "10 MB + 3 MB swap");
        assert_eq!(usage(600, 0, 1.25), "600 KB \u{00b7} 1.2% CPU");
        assert_eq!(
            unit_title("adagent-service.service", "adagent-service.service"),
            "Adagent service"
        );
        assert_eq!(
            unit_title("x.service", "Start the TV service daemon"),
            "TV service daemon"
        );
        assert_eq!(
            unit_title("aov.service", "start of aov service"),
            "Start of aov service"
        );
        assert_eq!(
            unit_title("tv-x.service", "tv-auth prompt overlay"),
            "tv-auth prompt overlay"
        );
        assert_eq!(
            unit_title("rct.service", "Listening and parsing RCT."),
            "Listening and parsing RCT"
        );
        assert_eq!(words("com.samsung.tv.aov-service.service"), "Aov service");
        assert_eq!(
            failure("start-limit-hit", 10, "1", "0"),
            "kept stopping soon after it started (10 restarts), so systemd gave up"
        );
        assert_eq!(
            failure("exit-code", 0, "1", "255"),
            "quit with error code 255"
        );
        assert_eq!(
            failure("core-dump", 0, "3", "11"),
            "crashed (segmentation fault)"
        );
    }

    #[test]
    fn long_lists_show_the_largest_first() {
        let list = || {
            (0..13)
                .map(|i| Row::link(i.to_string(), "", 0))
                .collect::<Vec<_>>()
        };
        let titles =
            |rows: &[Row<i32>]| rows.iter().map(|row| row.title.clone()).collect::<Vec<_>>();
        let mut rows = list();
        shorten(&mut rows, false, "apps", 1);
        assert_eq!(rows.len(), SHOWN + 1);
        assert_eq!(rows[SHOWN].title, "All 13 apps");
        let mut rows = list();
        shorten(&mut rows, true, "apps", 1);
        assert_eq!(
            titles(&rows)[SHOWN - 1..SHOWN + 2],
            ["9", "Only the 10 largest apps", "10"]
        );
        let mut rows: Vec<Row<i32>> = list().into_iter().take(SHOWN).collect();
        shorten(&mut rows, false, "apps", 1);
        assert_eq!(rows.len(), SHOWN);
    }

    #[test]
    fn overview_puts_services_first_in_words() {
        let system = snapshot();
        let mut view = View::default();
        let page = page(&system, None, &view, 0, |action| action);
        assert_eq!(page.title, "System");
        assert!(
            page.status.contains("2 services and 1 apps running"),
            "{}",
            page.status
        );
        assert!(page.status.contains("1 need attention"), "{}", page.status);
        let attention = rows(&page.blocks, "Needs attention");
        assert_eq!(attention.len(), 1, "a tweak's failed unit is not a problem");
        assert_eq!(
            attention[0].0,
            "Listening and parsing RCT table in the stream"
        );
        assert!(attention[0].1.contains("systemd gave up"));
        let suite = rows(&page.blocks, "TV suite");
        assert_eq!(suite[0].1, "tv-blockd.service \u{00b7} 4 MB + 3 MB swap \u{00b7} 1.0% CPU \u{00b7} running for 25 min");
        let samsung = rows(&page.blocks, "Samsung services");
        assert_eq!(samsung[0].0, "AvoutputControl-launcher service");
        assert!(samsung[0].1.contains("2 processes"), "{}", samsung[0].1);
        assert!(
            samsung[0].1.ends_with("running since boot"),
            "{}",
            samsung[0].1
        );
        assert!(!samsung[0].1.contains("490"), "no pids");
        let apps = rows(&page.blocks, "Apps");
        assert_eq!(apps[0].0, "HomeMedia");
        let more = rows(&page.blocks, "More");
        let titles: Vec<&str> = more.iter().map(|(title, _)| title.as_str()).collect();
        assert_eq!(
            titles,
            ["All processes", "Kernel threads", "Stopped services"]
        );
        assert!(more[2]
            .1
            .starts_with("3 not running \u{00b7} 1 stopped by TV suite \u{00b7} 1 ran at start"));

        view.act(&Action::Stopped);
        let page = super::page(&system, None, &view, 0, |action| action);
        let Some(Block::Rows(stopped)) = page.blocks.last() else {
            panic!("no stopped list");
        };
        let lines: Vec<(&str, &str)> = stopped
            .iter()
            .map(|row| (row.title.as_str(), row.subtitle.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (
                    "Adagent service",
                    "adagent-service.service \u{00b7} stopped by TV suite (\u{201c}Stop telemetry services\u{201d})"
                ),
                ("Boot setup", "boot-setup.service \u{00b7} ran at start and finished"),
                ("Accounts service", "accounts.service \u{00b7} not running"),
            ]
        );
        assert!(stopped[2].dim && !stopped[0].dim);
    }

    #[test]
    fn details_explain_a_unit_and_back_returns_to_its_row() {
        let system = snapshot();
        let mut view = View::default();
        view.act(&Action::Open("rct-service.service".into()));
        assert_eq!(view.unit(), Some("rct-service.service"));
        let waiting = page(&system, None, &view, 0, |action| action);
        let Block::Paragraph { markup, .. } = &waiting.blocks[1] else {
            panic!("no status");
        };
        assert!(markup.contains("Asking systemd"), "{markup}");
        let unit = json!({
            "properties": {"Restart": "always", "WantedBy": "multi-user.target", "NRestarts": "10",
                           "ExecStart": "/usr/apps/rct-service/bin/rct-service",
                           "FragmentPath": "/usr/lib/systemd/system/rct-service.service"},
            "file": "[Service]\nExecStart=/x <y>\n",
            "log": null,
        });
        view.act(&Action::File);
        let page = page(&system, Some(&unit), &view, 0, |action| action);
        assert_eq!(page.title, "Listening and parsing RCT table in the stream");
        assert!(page
            .status
            .starts_with("rct-service.service \u{00b7} kept stopping"));
        let Block::Paragraph { markup, .. } = &page.blocks[1] else {
            panic!("no status");
        };
        assert_eq!(
            markup,
            "Failed: it kept stopping soon after it started (10 restarts), so systemd gave up. \
             Started at boot as part of multi-user.target. systemd restarts it whenever it stops."
        );
        let text: Vec<String> = page
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph { markup, .. } => Some(markup.clone()),
                _ => None,
            })
            .collect();
        assert!(text
            .iter()
            .any(|markup| markup == "[Service]<br/>ExecStart=/x &lt;y&gt;"));
        assert!(text.last().unwrap().contains("keeps no log"));
        assert_eq!(
            view.back(),
            Some(Action::Open("rct-service.service".into()))
        );
        assert_eq!(view.back(), None);

        view.act(&Action::Open("tv-blockd.service".into()));
        let unit = json!({"properties": {}, "file": "", "log": "1000000000 started\nplain line"});
        let page = super::page(&system, Some(&unit), &view, 1_000_000_120, |action| action);
        let Some(Block::Paragraph { markup, .. }) = page.blocks.last() else {
            panic!("no log");
        };
        assert_eq!(markup, "plain line<br/><muted>2 min ago</muted>  started");
        let processes = rows(&page.blocks, "Processes");
        assert_eq!(processes[0].0, "tv-blockd");
    }

    #[test]
    fn the_table_sorts_and_hides_kernel_threads() {
        let system = snapshot();
        let mut view = View::default();
        view.act(&Action::AllProcesses);
        let table = |view: &View| {
            let page = page(&system, None, view, 0, |action| action);
            match page.blocks.last() {
                Some(Block::Table { rows, .. }) => rows
                    .iter()
                    .map(|row| row.cells[0].clone())
                    .collect::<Vec<_>>(),
                _ => panic!("no table"),
            }
        };
        assert_eq!(table(&view), ["490", "2933", "2016", "491"]);
        view.act(&Action::Kernel);
        view.act(&Action::Sort(Sort::Memory));
        assert_eq!(table(&view), ["2016", "491", "490", "2933", "586"]);
        assert_eq!(view.back(), Some(Action::AllProcesses));
    }
}
