//! The System tab, from tv-blockd's `system` snapshot: what the TV is doing,
//! by purpose. The overview has a row per purpose group ([`Group`]) with
//! what it uses; a group's page explains each program in a sentence
//! ([`programs`]) and has the tweaks that switch parts of it off; a
//! program's page says what it does, then the details (unit, what starts it,
//! command, unit file, processes, log, from tv-blockd's `unit`). Under
//! "Advanced": the htop-style process table and the services that are not
//! running.

use crate::page::{Block, Chip, Column, Control, Meter, Row, TableRow, Tone};
use crate::programs::{self, Group};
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
    /// A purpose group's page.
    OpenGroup(Group),
    /// A program's page: a service unit, an app, `kernel`, `other`.
    Open(String),
    /// The process table.
    AllProcesses,
    /// The services that are not running.
    Stopped,
    Sort(Sort),
    /// Show or hide kernel threads in the table.
    Kernel,
    /// Show or hide a unit's file.
    File,
    /// A tv-blockd option's switch (main applies it).
    Tweak(String),
    /// A process (nothing happens on OK).
    Process(i64),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Screen {
    #[default]
    Overview,
    Group(Group),
    Detail(String),
    Processes,
    Stopped,
}

/// Where the tab is and how it shows things; kept while the app runs.
#[derive(Debug, Default)]
pub struct View {
    pub screen: Screen,
    /// The pages BACK returns to, each with the row that left it.
    history: Vec<(Screen, Action)>,
    pub sort: Sort,
    pub kernel: bool,
    pub file: bool,
}

impl View {
    /// Whether `action` opens another page.
    pub fn opens(action: &Action) -> bool {
        matches!(
            action,
            Action::OpenGroup(_) | Action::Open(_) | Action::AllProcesses | Action::Stopped
        )
    }

    pub fn act(&mut self, action: &Action) {
        let next = match action {
            Action::OpenGroup(group) => Screen::Group(*group),
            Action::Open(key) => Screen::Detail(key.clone()),
            Action::AllProcesses => Screen::Processes,
            Action::Stopped => Screen::Stopped,
            Action::Sort(sort) => return self.sort = *sort,
            Action::Kernel => return self.kernel = !self.kernel,
            Action::File => return self.file = !self.file,
            Action::Tweak(_) | Action::Process(_) => return,
        };
        let previous = std::mem::replace(&mut self.screen, next);
        self.history.push((previous, action.clone()));
        self.file = false;
    }

    /// BACK: the previous page, with the row that left it to focus there;
    /// `None` on the overview.
    pub fn back(&mut self) -> Option<Action> {
        let (screen, row) = self.history.pop()?;
        self.screen = screen;
        self.file = false;
        Some(row)
    }

    /// The overview, forgetting the way there (a tab switch).
    pub fn reset(&mut self) {
        *self = Self {
            sort: self.sort,
            kernel: self.kernel,
            ..Self::default()
        };
    }

    /// The unit whose details (tv-blockd's `unit`) the page shows.
    pub fn unit(&self) -> Option<&str> {
        match &self.screen {
            Screen::Detail(key) if key.ends_with(".service") => Some(key),
            _ => None,
        }
    }
}

/// The pages within the tab that lead to the one on screen, outermost
/// first, by their titles (none on the overview).
pub fn trail(system: &Value, view: &View) -> Vec<String> {
    view.history
        .iter()
        .map(|(screen, _)| screen)
        .chain([&view.screen])
        .filter_map(|screen| match screen {
            Screen::Overview => None,
            Screen::Group(group) => Some(group.title().to_owned()),
            Screen::Detail(key) => Some(info(system, key).1),
            Screen::Processes => Some("All processes".to_owned()),
            Screen::Stopped => Some("Not running".to_owned()),
        })
        .collect()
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

/// What runs under one owner, summed.
struct Owner<'a> {
    key: &'a str,
    processes: Vec<&'a Process<'a>>,
    rss_kb: u64,
    swap_kb: u64,
    cpu: f64,
    /// Seconds after boot its first process started.
    started_s: u64,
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
        "home_preload" => "Don't preload Samsung Home",
        "disable_hbbtv" => "Disable HbbTV",
        "disable_acr" => "Disable ACR",
        "disable_ads" => "Disable targeted ads",
        "disable_voice" => "Turn off voice and Bixby",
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

/// A program's group, name and one sentence on what it does: from
/// [`programs`], else from what systemd or the package database say.
fn info(system: &Value, key: &str) -> (Group, String, String) {
    if let Some(known) = programs::lookup(key) {
        return (known.group, known.name.into(), known.what.into());
    }
    if key.ends_with(".service") {
        let description = unit_entry(system, key)
            .and_then(|unit| unit["description"].as_str())
            .unwrap_or("");
        let group = if key.starts_with("tv-") {
            Group::Suite
        } else {
            Group::System
        };
        let bare = key.strip_suffix(".service").unwrap_or(key);
        let what = if description.is_empty() || description == key || description == bare {
            "A Samsung service; Samsung does not say what it is for.".into()
        } else {
            format!(
                "A Samsung service; Samsung only calls it \u{201c}{}\u{201d}.",
                description.trim_end_matches('.')
            )
        };
        return (group, unit_title(key, description), what);
    }
    (
        Group::Apps,
        app_title(key, &system["labels"]),
        "An app.".into(),
    )
}

/// What something uses, for people: memory (with what is in swap) and the
/// CPU only when it is busy.
fn uses(rss_kb: u64, swap_kb: u64, cpu: f64) -> String {
    let busy = (cpu >= 5.0).then(|| format!("{cpu:.0}% CPU"));
    if rss_kb + swap_kb == 0 {
        return busy.unwrap_or_else(|| "no memory of its own".into());
    }
    let memory = megabytes(rss_kb + swap_kb);
    match busy {
        Some(busy) => format!("{memory} \u{00b7} {busy}"),
        None => memory,
    }
}

/// The tab's page for `view`. `unit` is tv-blockd's `unit` answer for the
/// unit on screen, `config` tv-blockd's settings (for the switches), `now`
/// the unix time.
pub fn page<A: Clone>(
    system: &Value,
    unit: Option<&Value>,
    config: Option<&Value>,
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
        Screen::Overview => overview(system, &processes, &wrap),
        Screen::Group(group) => group_page(system, &processes, *group, config, &wrap),
        Screen::Detail(key) => detail(system, &processes, key, unit, view, now, &wrap),
        Screen::Processes => table(system, &processes, view, &wrap),
        Screen::Stopped => stopped(system, &processes, &wrap),
    }
}

/// A meter for a processor's load (percent), when tv-blockd measured it.
fn load(label: &str, percent: Option<f64>) -> Option<Meter> {
    percent.map(|percent| Meter {
        label: label.into(),
        segments: vec![((percent / 100.0) as f32, Tone::Primary)],
        text: format!("{percent:.0}%"),
    })
}

/// CPU (user and system), memory (used, then cache), then GPU and NPU.
fn meters<A>(system: &Value) -> Block<A> {
    let kb = |key: &str| system[key].as_u64().unwrap_or(0);
    let gb = |kb: u64| format!("{:.1} GB", kb as f64 / 1_048_576.0);
    let busy = system["cpu"].as_f64().unwrap_or(0.0);
    let kernel = system["cpu_system"].as_f64().unwrap_or(0.0).min(busy);
    let total = kb("mem_total_kb");
    let cache = kb("buffers_kb") + kb("cached_kb");
    let used = total.saturating_sub(kb("mem_free_kb") + cache);
    let share = |part: u64| part as f32 / total.max(1) as f32;
    let mut meters = vec![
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
            segments: vec![(share(used), Tone::Primary), (share(cache), Tone::Normal)],
            text: format!("{} of {} in use", gb(used), gb(total)),
        },
    ];
    meters.extend(load("GPU", system["gpu"].as_f64()));
    meters.extend(load("NPU", system["npu"].as_f64()));
    Block::Meters { columns: 2, meters }
}

/// A running program: its owner, name and what it does.
type Member<'a> = (&'a Owner<'a>, String, String);

/// The running programs of each group, largest first.
fn grouped<'a>(system: &Value, owners: &'a [Owner<'a>]) -> Vec<(Group, Vec<Member<'a>>)> {
    let mut groups: Vec<(Group, Vec<Member>)> = Vec::new();
    for owner in owners {
        let (group, name, what) = info(system, owner.key);
        match groups.iter_mut().find(|(other, _)| *other == group) {
            Some((_, members)) => members.push((owner, name, what)),
            None => groups.push((group, vec![(owner, name, what)])),
        }
    }
    let size = |members: &[Member]| -> u64 {
        members
            .iter()
            .map(|(owner, ..)| owner.rss_kb + owner.swap_kb)
            .sum()
    };
    // The system itself is the rest: it goes last, whatever its size.
    groups.sort_by(|a, b| {
        (a.0 == Group::System)
            .cmp(&(b.0 == Group::System))
            .then(size(&b.1).cmp(&size(&a.1)))
            .then(a.0.cmp(&b.0))
    });
    groups
}

fn overview<A: Clone>(
    system: &Value,
    processes: &[Process],
    wrap: &impl Fn(Action) -> A,
) -> Page<A> {
    let owners = owners(processes);
    let rows = grouped(system, &owners)
        .into_iter()
        .map(|(group, members)| {
            let (rss_kb, swap_kb, cpu) = members.iter().fold((0, 0, 0.0), |sum, (owner, ..)| {
                (
                    sum.0 + owner.rss_kb,
                    sum.1 + owner.swap_kb,
                    sum.2 + owner.cpu,
                )
            });
            let names: Vec<&str> = members
                .iter()
                .take(3)
                .map(|(_, name, _)| name.as_str())
                .collect();
            let more = match members.len().saturating_sub(names.len()) {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            // The rest's names say nothing; say what it is instead.
            let what = if group == Group::System {
                "Starting apps, the screen, sound, security, and Samsung services that do not \
                 say what they are for"
                    .to_owned()
            } else {
                format!("{}{more}", names.join(", "))
            };
            Row::link(
                group.title(),
                format!("{what} \u{00b7} {}", uses(rss_kb, swap_kb, cpu)),
                wrap(Action::OpenGroup(group)),
            )
        })
        .collect();
    let idle = idle_units(system, &owners).len();
    let blocks = vec![
        meters(system),
        Block::Section("What's using your TV".into()),
        Block::Rows(rows),
        Block::Section("Advanced".into()),
        Block::Rows(vec![
            Row::link(
                "All processes",
                format!(
                    "Every process, sortable like htop \u{00b7} {}",
                    processes.len()
                ),
                wrap(Action::AllProcesses),
            ),
            Row::link(
                "Services that are not running",
                format!("{idle} services, including the ones TV suite stopped"),
                wrap(Action::Stopped),
            ),
        ]),
    ];
    Page {
        title: "System".into(),
        status: format!(
            "Up {} \u{00b7} {} programs running",
            duration(system["uptime_s"].as_u64().unwrap_or(0)),
            owners.len()
        ),
        blocks,
    }
}

/// A tweak's switch title and what switching it on does.
fn tweak_switch(key: &str) -> (&'static str, &'static str) {
    match key {
        "app_preload" => (
            "Don't preload streaming apps",
            "Frees memory; YouTube, Netflix, Prime Video and Apple TV start a little slower",
        ),
        "home_preload" => (
            "Don't preload Samsung Home",
            "Frees memory; Samsung Home opens a little slower. Best with Custom Home on",
        ),
        "multiview_preload" => (
            "Don't preload Multi View",
            "Frees memory; Multi View starts a little slower the first time",
        ),
        "disable_hbbtv" => (
            "Disable HbbTV (permanent)",
            "Turns off red-button apps; may stop Samsung TV Plus",
        ),
        "airplay" => (
            "Turn off the AirPlay receiver",
            "Frees memory; iPhones and Macs can no longer cast to the TV",
        ),
        "telemetry" => (
            "Stop telemetry services",
            "Samsung's log, crash and analytics services, again after every boot",
        ),
        "disable_acr" => (
            "Disable ACR (permanent)",
            "Stops reporting what is on screen to Samsung",
        ),
        "disable_ads" => (
            "Disable targeted ads (permanent)",
            "Samsung's ad-targeting service",
        ),
        "disable_voice" => (
            "Turn off voice and Bixby (permanent)",
            "Frees memory; the microphone button stops working; Voice Guide keeps talking",
        ),
        "otn_lock" => (
            "Keep automatic updates off",
            "Stops Samsung's update services, again after every boot; USB and manual updates may not work",
        ),
        _ => ("A tweak", ""),
    }
}

/// Units with no process: stopped by a tweak, finished or not running;
/// the tweaks' first, then by name.
fn idle_units<'a>(system: &'a Value, owners: &[Owner]) -> Vec<&'a Value> {
    let mut idle: Vec<&Value> = system["units"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|unit| {
            let name = unit["unit"].as_str().unwrap_or_default();
            !owners.iter().any(|owner| owner.key == name)
        })
        .collect();
    idle.sort_by_key(|unit| {
        (
            unit["stopped_by"].is_null(),
            unit["unit"].as_str().unwrap_or_default().to_owned(),
        )
    });
    idle
}

fn group_page<A: Clone>(
    system: &Value,
    processes: &[Process],
    group: Group,
    config: Option<&Value>,
    wrap: &impl Fn(Action) -> A,
) -> Page<A> {
    let owners = owners(processes);
    let members = grouped(system, &owners)
        .into_iter()
        .find(|(other, _)| *other == group)
        .map(|(_, members)| members)
        .unwrap_or_default();
    let mut blocks = Vec::new();
    if let Some(config) = config.filter(|_| !group.tweaks().is_empty()) {
        blocks.push(Block::Section("Switch off".into()));
        blocks.push(Block::Rows(
            group
                .tweaks()
                .iter()
                .map(|key| {
                    let (title, what) = tweak_switch(key);
                    let mut row = Row::text(title, what);
                    row.controls.push(Control::Switch {
                        on: config[*key] == true,
                        action: wrap(Action::Tweak((*key).into())),
                    });
                    row
                })
                .collect(),
        ));
    }
    if members.is_empty() {
        blocks.push(Block::Paragraph {
            markup: "<muted>Nothing of this is running.</muted>".into(),
            size: 24,
        });
    } else {
        blocks.push(Block::Section("Running".into()));
        blocks.push(Block::Rows(
            members
                .iter()
                .map(|(owner, name, what)| {
                    Row::link(
                        name.as_str(),
                        format!(
                            "{} \u{00b7} {}",
                            what.trim_end_matches('.'),
                            uses(owner.rss_kb, owner.swap_kb, owner.cpu)
                        ),
                        wrap(Action::Open(owner.key.into())),
                    )
                })
                .collect(),
        ));
    }
    // What a tweak keeps stopped, so the group says where it went.
    let stopped: Vec<Row<A>> = idle_units(system, &owners)
        .into_iter()
        .filter(|unit| !unit["stopped_by"].is_null())
        .filter_map(|unit| {
            let key = unit["unit"].as_str()?;
            let (unit_group, name, what) = info(system, key);
            (unit_group == group).then(|| {
                Row::link(
                    name,
                    format!(
                        "{} \u{00b7} stopped by \u{201c}{}\u{201d}",
                        what.trim_end_matches('.'),
                        tweak(unit["stopped_by"].as_str().unwrap_or_default())
                    ),
                    wrap(Action::Open(key.into())),
                )
            })
        })
        .collect();
    if !stopped.is_empty() {
        blocks.push(Block::Section("Stopped by TV suite".into()));
        blocks.push(Block::Rows(stopped));
    }
    let (rss_kb, swap_kb, cpu) = members.iter().fold((0, 0, 0.0), |sum, (owner, ..)| {
        (
            sum.0 + owner.rss_kb,
            sum.1 + owner.swap_kb,
            sum.2 + owner.cpu,
        )
    });
    Page {
        title: group.title().into(),
        status: format!(
            "{} \u{00b7} {}",
            group.about().trim_end_matches('.'),
            uses(rss_kb, swap_kb, cpu)
        ),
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
    let is_unit = key.ends_with(".service");
    let (_, name, what) = info(system, key);

    let mut blocks = Vec::new();
    if let Some(owner) = owner {
        let count = owner.processes.len();
        blocks.push(Block::Tiles(vec![
            (megabytes(owner.rss_kb + owner.swap_kb), "memory".into()),
            (format!("{:.1}%", owner.cpu), "CPU".into()),
            (
                count.to_string(),
                if count == 1 { "process" } else { "processes" }.into(),
            ),
        ]));
    }
    let state = match (owner, entry) {
        (_, Some(entry)) if !entry["stopped_by"].is_null() => format!(
            "Stopped by TV suite while \u{201c}{}\u{201d} is on.",
            tweak(entry["stopped_by"].as_str().unwrap_or_default())
        ),
        (Some(owner), _) => format!("Running {}.", running(owner.started_s, uptime)),
        (None, Some(entry)) if entry["active"] == "failed" => {
            format!("Not running: it {}.", idle_state(entry))
        }
        (None, Some(entry)) => format!("{}.", capitalized(&idle_state(entry))),
        (None, None) => "Not running.".into(),
    };
    blocks.push(Block::Paragraph {
        markup: escape(&state),
        size: 24,
    });

    {
        let loading = |value: &str| {
            if !value.is_empty() {
                value.to_owned()
            } else if properties.is_some() {
                "unknown".into()
            } else {
                "\u{2026}".into()
            }
        };
        let mut facts = vec![Row::text(if is_unit { "Unit" } else { "Id" }, key)];
        if let Some(path) = unit.and_then(|unit| unit["log_path"].as_str()) {
            facts.push(Row::text("Log file", path));
        }
        if is_unit {
            let list = |name: &str| {
                property(name)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let started = if properties.is_none() {
                "\u{2026}".to_owned()
            } else if !property("TriggeredBy").is_empty() {
                format!("When {} needs it", list("TriggeredBy"))
            } else if !property("WantedBy").is_empty() {
                format!("At boot, as part of {}", list("WantedBy"))
            } else if !property("RequiredBy").is_empty() {
                format!("For {}, which needs it", list("RequiredBy"))
            } else {
                "When another service or app asks for it".into()
            };
            let restarts = match property("Restart") {
                _ if properties.is_none() => "\u{2026}".to_owned(),
                "always" => "Whenever it stops".into(),
                "on-failure" => "If it fails".into(),
                "on-abnormal" | "on-abort" | "on-watchdog" => "If it crashes".into(),
                _ => "Never".into(),
            };
            let restarts = match property("NRestarts") {
                "" | "0" => restarts,
                count => format!("{restarts} \u{00b7} restarted {count} times since boot"),
            };
            facts.push(Row::text("Started", started));
            facts.push(Row::text("systemd restarts it", restarts));
            facts.push(Row::text("Command", loading(property("ExecStart"))));
            facts.push(Row::link(
                if view.file {
                    "Unit file (shown below)"
                } else {
                    "Unit file"
                },
                loading(property("FragmentPath")),
                wrap(Action::File),
            ));
        }
        blocks.push(Block::Section("Details".into()));
        blocks.push(Block::Rows(facts));
        if view.file {
            let file = unit.and_then(|unit| unit["file"].as_str()).unwrap_or("");
            blocks.push(Block::Paragraph {
                markup: escape(file.trim_end()).replace('\n', "<br/>"),
                size: 22,
            });
        }
        if let Some(owner) = owner {
            let mut members = owner.processes.clone();
            members.sort_by(|a, b| order(Sort::Memory, a.key(), b.key()));
            blocks.push(Block::Section("Processes".into()));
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
        // Only TV suite's daemons keep a log; Samsung's services log nowhere.
        if let Some(log) = unit.and_then(|unit| unit["log"].as_str()) {
            let markup = log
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
                .join("<br/>");
            blocks.push(Block::Section("Log".into()));
            blocks.push(Block::Paragraph {
                markup: if markup.is_empty() {
                    "<muted>Empty so far.</muted>".into()
                } else {
                    markup
                },
                size: 22,
            });
        }
    }
    Page {
        title: name,
        status: what,
        blocks,
    }
}

/// The services that are not running: the ones a tweak stopped first.
fn stopped<A: Clone>(
    system: &Value,
    processes: &[Process],
    wrap: &impl Fn(Action) -> A,
) -> Page<A> {
    let owners = owners(processes);
    let idle = idle_units(system, &owners);
    let by_tweaks = idle
        .iter()
        .filter(|unit| !unit["stopped_by"].is_null())
        .count();
    let rows = idle
        .iter()
        .filter_map(|unit| {
            let key = unit["unit"].as_str()?;
            let (_, name, _) = info(system, key);
            Some(Row::link(
                name,
                format!("{key} \u{00b7} {}", idle_state(unit)),
                wrap(Action::Open(key.into())),
            ))
        })
        .collect();
    Page {
        title: "Services that are not running".into(),
        status: format!(
            "{} services \u{00b7} {by_tweaks} stopped by TV suite \u{00b7} most only run when something needs them",
            idle.len()
        ),
        blocks: vec![Block::Rows(rows)],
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
    for (label, key) in [("GPU", "gpu"), ("NPU", "npu")] {
        if let Some(percent) = system[key].as_f64() {
            parts.push(format!("{label} {percent:.0}%"));
        }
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
            "gpu": 11, "npu": 40, "load": "1.0 0.5 0.2", "uptime_s": 7_500,
            "labels": {"com.samsung.tv.home.media": "HomeMedia", "org.example.kodi": "Kodi"},
            "processes": [
                process(490, "avocd", 2.6, 10_000, "avocd-launcher.service", 1),
                process(491, "avocd-helper", 0.1, 30_000, "avocd-launcher.service", 2),
                process(586, "kworker/2:2", 1.1, 0, "kernel", 0),
                process(2933, "tv-blockd", 6.0, 4_000, "tv-blockd.service", 6_000),
                process(2016, "DN_v.home.media", 0.9, 64_000, "com.samsung.tv.home.media", 300),
                process(700, "mystery-daemon", 0.2, 20_000, "mystery-daemon.service", 3),
                process(800, "kodi.bin", 1.0, 90_000, "org.example.kodi", 4_000),
            ],
            "units": [
                {"unit": "avocd-launcher.service", "active": "active", "sub": "running",
                 "description": "AvoutputControl-launcher service"},
                {"unit": "tv-blockd.service", "active": "active", "sub": "running",
                 "description": "tv-blockd blocker"},
                {"unit": "mystery-daemon.service", "active": "active", "sub": "running",
                 "description": "Mystery Middleware daemon"},
                {"unit": "rct-service.service", "active": "failed", "sub": "failed",
                 "description": "Listening and parsing RCT table in the stream.",
                 "result": "start-limit-hit", "restarts": 10, "exit_code": "1", "exit_status": "0"},
                {"unit": "adagent-service.service", "active": "failed", "sub": "failed",
                 "description": "adagent-service.service", "stopped_by": "telemetry",
                 "result": "exit-code", "restarts": 0, "exit_code": "1", "exit_status": "255"},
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

    fn page_of(view: &View, unit: Option<&Value>) -> Page<Action> {
        let config = json!({"telemetry": true, "disable_acr": false, "disable_ads": true});
        page(
            &snapshot(),
            unit,
            Some(&config),
            view,
            1_000_000_120,
            |action| action,
        )
    }

    #[test]
    fn words_for_people() {
        assert_eq!(size(41_000), "40M");
        assert_eq!(cpu_time(2462.11), "41:02.11");
        assert_eq!(duration(1_700), "28 min");
        assert_eq!(duration(90_000), "1 d 1 h");
        assert_eq!(running(30, 9_000), "since boot");
        assert_eq!(running(1_800, 9_000), "for 2 h");
        assert_eq!(uses(10_000, 3_000, 0.2), "13 MB");
        assert_eq!(uses(10_000, 0, 12.0), "10 MB \u{00b7} 12% CPU");
        assert_eq!(uses(0, 0, 1.0), "no memory of its own");
        assert_eq!(
            unit_title("x.service", "Start the TV service daemon"),
            "TV service daemon"
        );
        assert_eq!(
            unit_title("aov.service", "start of aov service"),
            "Start of aov service"
        );
        assert_eq!(
            failure("start-limit-hit", 10, "1", "0"),
            "kept stopping soon after it started (10 restarts), so systemd gave up"
        );
        let system = snapshot();
        assert_eq!(
            info(&system, "mystery-daemon.service"),
            (
                Group::System,
                "Mystery Middleware daemon".to_owned(),
                "A Samsung service; Samsung only calls it \u{201c}Mystery Middleware daemon\u{201d}."
                    .to_owned()
            )
        );
        assert_eq!(info(&system, "org.example.kodi").0, Group::Apps);
        assert_eq!(
            info(&system, "com.samsung.tv.home.media").1,
            "Home: Media page"
        );
    }

    #[test]
    fn the_overview_has_a_row_per_purpose() {
        let page = page_of(&View::default(), None);
        assert_eq!(page.title, "System");
        assert_eq!(page.status, "Up 2 h 5 min \u{00b7} 6 programs running");
        let groups = rows(&page.blocks, "What's using your TV");
        let titles: Vec<&str> = groups.iter().map(|(title, _)| title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Apps",
                "Home screen & menus",
                "Watching TV",
                "TV suite",
                "The system itself"
            ]
        );
        assert_eq!(groups[2].1, "Picture and sound output \u{00b7} 45 MB");
        assert!(groups[4].1.starts_with("Starting apps"), "{}", groups[4].1);
        let advanced = rows(&page.blocks, "Advanced");
        assert_eq!(advanced[0].0, "All processes");
        assert!(advanced[1].1.starts_with("3 services"), "{}", advanced[1].1);
    }

    #[test]
    fn a_group_explains_its_programs_and_offers_its_switches() {
        let mut view = View::default();
        view.act(&Action::OpenGroup(Group::Tracking));
        let page = page_of(&view, None);
        assert_eq!(page.title, "Ads, tracking & reports");
        let switches = rows(&page.blocks, "Switch off");
        assert_eq!(switches[0].0, "Stop telemetry services");
        let Some(Block::Rows(rows_with_switches)) = page.blocks.get(1) else {
            panic!("no switches");
        };
        assert_eq!(
            rows_with_switches[0].controls,
            [Control::Switch {
                on: true,
                action: Action::Tweak("telemetry".into())
            }]
        );
        let stopped = rows(&page.blocks, "Stopped by TV suite");
        assert_eq!(
            stopped,
            [(
                "Ad agent".to_owned(),
                "Samsung's advertising agent \u{00b7} stopped by \u{201c}Stop telemetry services\u{201d}"
                    .to_owned()
            )]
        );

        view.back();
        view.act(&Action::OpenGroup(Group::Tv));
        let page = page_of(&view, None);
        let running = rows(&page.blocks, "Running");
        assert_eq!(
            running,
            [(
                "Picture and sound output".to_owned(),
                "Controls the video and audio output \u{00b7} 45 MB".to_owned()
            )]
        );
    }

    #[test]
    fn a_program_says_what_it_does_then_its_details() {
        let mut view = View::default();
        view.act(&Action::OpenGroup(Group::Tv));
        view.act(&Action::Open("avocd-launcher.service".into()));
        assert_eq!(view.unit(), Some("avocd-launcher.service"));
        let page = page_of(&view, None);
        assert_eq!(page.title, "Picture and sound output");
        assert_eq!(page.status, "Controls the video and audio output.");
        assert!(page.blocks.iter().any(|block| matches!(
            block,
            Block::Paragraph { markup, .. } if markup == "Running since boot."
        )));
        assert!(page.blocks.contains(&Block::Section("Details".into())));

        view.act(&Action::File);
        let unit = json!({
            "properties": {"Restart": "always", "WantedBy": "multi-user.target", "NRestarts": "2",
                           "ExecStart": "/usr/bin/avocd",
                           "FragmentPath": "/usr/lib/systemd/system/avocd-launcher.service"},
            "file": "[Service]\nExecStart=/usr/bin/avocd <x>\n",
            "log": null,
        });
        let page = page_of(&view, Some(&unit));
        let facts = rows(&page.blocks, "Details");
        let facts: Vec<(&str, &str)> = facts
            .iter()
            .map(|(title, subtitle)| (title.as_str(), subtitle.as_str()))
            .collect();
        assert_eq!(
            facts,
            [
                ("Unit", "avocd-launcher.service"),
                ("Started", "At boot, as part of multi-user.target"),
                (
                    "systemd restarts it",
                    "Whenever it stops \u{00b7} restarted 2 times since boot"
                ),
                ("Command", "/usr/bin/avocd"),
                (
                    "Unit file (shown below)",
                    "/usr/lib/systemd/system/avocd-launcher.service"
                ),
            ]
        );
        assert!(page.blocks.contains(&Block::Paragraph {
            markup: "[Service]<br/>ExecStart=/usr/bin/avocd &lt;x&gt;".into(),
            size: 22
        }));
        assert_eq!(rows(&page.blocks, "Processes").len(), 2);
        assert!(!page.blocks.contains(&Block::Section("Log".into())));

        assert_eq!(
            trail(&snapshot(), &view),
            ["Watching TV", "Picture and sound output"]
        );
        // BACK retraces the way: the program's row, then the group's row.
        assert_eq!(
            view.back(),
            Some(Action::Open("avocd-launcher.service".into()))
        );
        assert_eq!(view.screen, Screen::Group(Group::Tv));
        assert_eq!(view.back(), Some(Action::OpenGroup(Group::Tv)));
        assert_eq!(view.back(), None);

        view.act(&Action::Open("tv-blockd.service".into()));
        let unit = json!({"properties": {}, "file": "", "log": "1000000000 started\nplain line"});
        let page = page_of(&view, Some(&unit));
        let Some(Block::Paragraph { markup, .. }) = page.blocks.last() else {
            panic!("no log");
        };
        assert_eq!(markup, "plain line<br/><muted>2 min ago</muted>  started");
    }

    #[test]
    fn stopped_services_put_the_tweaks_first() {
        let mut view = View::default();
        view.act(&Action::Stopped);
        let page = page_of(&view, None);
        let Some(Block::Rows(rows)) = page.blocks.first() else {
            panic!("no list");
        };
        let lines: Vec<(&str, &str)> = rows
            .iter()
            .map(|row| (row.title.as_str(), row.subtitle.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (
                    "Ad agent",
                    "adagent-service.service \u{00b7} stopped by TV suite (\u{201c}Stop telemetry services\u{201d})"
                ),
                ("Accounts service", "accounts.service \u{00b7} not running"),
                (
                    "Listening and parsing RCT table in the stream",
                    "rct-service.service \u{00b7} kept stopping soon after it started (10 restarts), so systemd gave up"
                ),
            ]
        );
    }

    #[test]
    fn the_table_sorts_and_hides_kernel_threads() {
        let mut view = View::default();
        view.act(&Action::AllProcesses);
        let table = |view: &View| {
            let page = page_of(view, None);
            match page.blocks.last() {
                Some(Block::Table { rows, .. }) => rows
                    .iter()
                    .map(|row| row.cells[0].clone())
                    .collect::<Vec<_>>(),
                _ => panic!("no table"),
            }
        };
        assert_eq!(table(&view), ["2933", "490", "800", "2016", "700", "491"]);
        view.act(&Action::Kernel);
        view.act(&Action::Sort(Sort::Memory));
        assert_eq!(table(&view)[0], "800");
        assert_eq!(table(&view).len(), 7);
        assert_eq!(view.back(), Some(Action::AllProcesses));
    }
}
