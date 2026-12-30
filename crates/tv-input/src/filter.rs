//! Pure remote-button rules, device matching and evdev packet filtering
//! (host-tested without Linux input devices).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

/// Samsung TV `XF86Home` Linux evdev keycode (`tizen_key_layout.txt`).
pub const HOME_CODE: u16 = 63;
/// The TV suite's dock app id (`org.tvauth.ui`'s second app).
pub const DOCK_APP: &str = "org.tvauth.home";
/// How long a `hold` button must be held before its original key is sent.
pub const HOLD_DURATION: Duration = Duration::from_millis(600);

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const SYN_REPORT: u16 = 0x00;

/// One known shortcut button on Samsung TV remotes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Button {
    /// Stable config key (stored in `buttons.json`).
    pub id: &'static str,
    /// Human-readable label shown in the UI.
    pub label: &'static str,
    /// Linux `evdev` keycode (`tizen_key_layout.txt`).
    pub code: u16,
    /// Tizen XKB keysym name.
    pub keysym: &'static str,
}

/// Known dedicated app buttons on Samsung TV remotes, in UI display order.
pub const BUTTONS: &[Button] = &[
    Button {
        id: "netflix",
        label: "Netflix",
        code: 226,
        keysym: "XF86Netflix",
    },
    Button {
        id: "tvplus",
        label: "Samsung TV Plus",
        code: 560,
        keysym: "XF86KeyTVPlus",
    },
    Button {
        id: "prime",
        label: "Prime Video",
        code: 221,
        keysym: "XF86Amazon",
    },
    Button {
        id: "youtube",
        label: "YouTube",
        code: 529,
        keysym: "XF86KeyYouTube",
    },
    Button {
        id: "disney",
        label: "Disney+",
        code: 626,
        keysym: "XF86Disney",
    },
    Button {
        id: "www",
        label: "Browser (WWW)",
        code: 150,
        keysym: "XF86WWW",
    },
    Button {
        id: "app1",
        label: "Extra app 1",
        code: 499,
        keysym: "XF86LaunchApp1",
    },
    Button {
        id: "app2",
        label: "Extra app 2",
        code: 500,
        keysym: "XF86LaunchApp2",
    },
];

/// Look up a named button by its stable id.
pub fn button(id: &str) -> Option<&'static Button> {
    BUTTONS.iter().find(|entry| entry.id == id)
}

/// Resolve a config key (`"netflix"`, `"tvplus"`, ... or `"key:<u16>"`) to a
/// Linux `evdev` keycode. `HOME_CODE` is reserved for the `custom_home` switch.
pub fn parse_button_code(key: &str) -> Result<u16, String> {
    if let Some(entry) = button(key) {
        return Ok(entry.code);
    }
    if let Some(raw) = key.strip_prefix("key:") {
        let code: u16 = raw
            .parse()
            .map_err(|_| format!("invalid key code: {key}"))?;
        if code == 0 || code >= 768 {
            return Err(format!("key code out of range: {key}"));
        }
        if code == HOME_CODE {
            return Err("Home key is controlled by Custom Home".into());
        }
        return Ok(code);
    }
    Err(format!("unknown button: {key}"))
}

/// What an overridden button does when pressed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Swallow the button completely.
    Disabled,
    /// Swallow brief presses; forward the original key once held for
    /// [`HOLD_DURATION`].
    Hold,
    /// Open or hide the TV suite dock (`org.tvauth.home`).
    Dock,
    /// Launch this Tizen app id.
    App(String),
}

impl Action {
    /// Parse a config value (`"disabled"`, `"hold"`, `"dock"`, `"app:<id>"`,
    /// or `"default"` / `""` -> `None`).
    pub fn parse(value: &str) -> Result<Option<Self>, String> {
        match value.trim() {
            "" | "default" => Ok(None),
            "disabled" => Ok(Some(Self::Disabled)),
            "hold" => Ok(Some(Self::Hold)),
            "dock" => Ok(Some(Self::Dock)),
            other => {
                if let Some(app_id) = other.strip_prefix("app:") {
                    if !is_valid_app_id(app_id) {
                        return Err(format!("invalid app id: {app_id}"));
                    }
                    Ok(Some(Self::App(app_id.to_owned())))
                } else {
                    Err(format!("unknown button action: {other}"))
                }
            }
        }
    }

    pub fn to_config_value(&self) -> String {
        match self {
            Self::Disabled => "disabled".into(),
            Self::Hold => "hold".into(),
            Self::Dock => "dock".into(),
            Self::App(app_id) => format!("app:{app_id}"),
        }
    }
}

fn is_valid_app_id(app_id: &str) -> bool {
    !app_id.is_empty()
        && app_id.len() <= 128
        && app_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

/// Normalize and validate a `buttons.json` map (button id -> action string).
/// Drops entries set to `"default"` or `""`.
pub fn normalize_config(
    raw: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, String> {
    let mut clean = BTreeMap::new();
    for (key, value) in raw {
        let _ = parse_button_code(key)?;
        if let Some(action) = Action::parse(value)? {
            clean.insert(key.clone(), action.to_config_value());
        }
    }
    Ok(clean)
}

/// Compile `custom_home` + validated button rules into a keycode -> [`Action`]
/// lookup table.
pub fn compile_rules(
    home_dock: bool,
    buttons: &BTreeMap<String, String>,
) -> Result<BTreeMap<u16, Action>, String> {
    let mut rules = BTreeMap::new();
    if home_dock {
        rules.insert(HOME_CODE, Action::Dock);
    }
    for (key, value) in buttons {
        let code = parse_button_code(key)?;
        if let Some(action) = Action::parse(value)? {
            rules.insert(code, action);
        }
    }
    Ok(rules)
}

/// Test whether `bit` is set in an `EVIOCGBIT` byte array (little-endian bits
/// per byte, as returned by Linux).
pub fn bit_set(bits: &[u8], bit: u16) -> bool {
    let index = (bit / 8) as usize;
    let mask = 1u8 << (bit % 8);
    bits.get(index).is_some_and(|byte| (byte & mask) != 0)
}

/// Keys that identify a Samsung TV remote control device (Home + OTT keys).
const REMOTE_SIGNATURE_KEYS: &[u16] = &[HOME_CODE, 221, 226, 529, 560, 626];

/// Decide whether a `/dev/input/eventN` device should be grabbed.
///
/// Matches Samsung's physical IR (`wt61p807 rc device`, `Smart Control`) and
/// Bluetooth Smart Control bridge (`Smart Control 2016`) nodes while rejecting:
/// - panel buttons (`wt61p807 panel key device`),
/// - standard HID keyboard/mouse interfaces (`Smart Control 2016 Keyboard` / `Mouse`),
/// - synthetic daemon uinput devices (`AUTO_MODE_DEVICE`, `Context-manager Device`,
///   `SMART_VIEW`, `virtual key device`, `bt_headset`, `gamepad-service`, etc.),
///   all of which set every key bit (`0xff`) across the keymap.
pub fn should_grab_device(name: &str, key_bits: &[u8]) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("panel")
        || lower.contains("mouse")
        || lower.contains("keyboard")
        || lower.contains("gamepad")
        || lower.contains("headset")
    {
        return false;
    }
    let known_name = name == "wt61p807 rc device"
        || name == "Smart Control"
        || name.starts_with("Smart Control ");
    if !known_name {
        return false;
    }
    // Synthetic uinput devices on Samsung TVs enable almost all 768 key bits.
    let set_count: u32 = key_bits.iter().map(|byte| byte.count_ones()).sum();
    if set_count >= 500 {
        return false;
    }
    // Must advertise at least two Samsung TV remote keys (Home / OTT keys).
    let sig_hits = REMOTE_SIGNATURE_KEYS
        .iter()
        .filter(|&&code| bit_set(key_bits, code))
        .count();
    sig_hits >= 2
}

/// A minimal platform-independent `input_event` payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawEvent {
    pub type_: u16,
    pub code: u16,
    pub value: i32,
}

/// Side effect produced by [`DeviceFilter`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// Forward these events verbatim to the cloned `uinput` device.
    Forward(Vec<RawEvent>),
    /// Inject a synthetic key event (`value`: 1 press, 0 release) + `SYN_REPORT`.
    InjectKey(u16, i32),
    /// Launch this Tizen app id.
    Launch(String),
}

#[derive(Clone, Copy, Debug)]
struct PendingHold {
    deadline: Instant,
    fired: bool,
}

/// Per-device evdev packet buffer and hold-timer state machine.
#[derive(Default)]
pub struct DeviceFilter {
    packet: Vec<RawEvent>,
    holds: HashMap<u16, PendingHold>,
}

impl DeviceFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one event from the grabbed physical device. Returns any outputs to
    /// perform immediately.
    pub fn push(
        &mut self,
        event: RawEvent,
        now: Instant,
        rules: &BTreeMap<u16, Action>,
    ) -> Vec<Output> {
        self.packet.push(event);
        if event.type_ != EV_SYN || event.code != SYN_REPORT {
            // Guard against a pathological stream with no SYN_REPORT.
            if self.packet.len() > 64 {
                return vec![Output::Forward(std::mem::take(&mut self.packet))];
            }
            return Vec::new();
        }
        let packet = std::mem::take(&mut self.packet);
        self.process_packet(packet, now, rules)
    }

    fn process_packet(
        &mut self,
        packet: Vec<RawEvent>,
        now: Instant,
        rules: &BTreeMap<u16, Action>,
    ) -> Vec<Output> {
        // Look for any EV_KEY event in this SYN_REPORT frame that matches a
        // rule (or an active hold started before a rule change).
        let intercepted = packet.iter().any(|ev| {
            ev.type_ == EV_KEY
                && (rules.contains_key(&ev.code) || self.holds.contains_key(&ev.code))
        });
        if !intercepted {
            return vec![Output::Forward(packet)];
        }

        let mut outputs = Vec::new();
        let mut passthrough = Vec::new();
        for ev in &packet {
            if ev.type_ != EV_KEY {
                continue;
            }
            if let Some(action) = rules.get(&ev.code) {
                match action {
                    Action::Disabled => {}
                    Action::Dock => {
                        if ev.value == 1 {
                            outputs.push(Output::Launch(DOCK_APP.to_owned()));
                        }
                    }
                    Action::App(app_id) => {
                        if ev.value == 1 {
                            outputs.push(Output::Launch(app_id.clone()));
                        }
                    }
                    Action::Hold => match ev.value {
                        1 => {
                            self.holds.insert(
                                ev.code,
                                PendingHold {
                                    deadline: now + HOLD_DURATION,
                                    fired: false,
                                },
                            );
                        }
                        2 => {}
                        0 => {
                            if let Some(hold) = self.holds.remove(&ev.code) {
                                if hold.fired {
                                    outputs.push(Output::InjectKey(ev.code, 0));
                                }
                            }
                        }
                        _ => {}
                    },
                }
            } else if let Some(hold) = self.holds.get(&ev.code).copied() {
                // Rule was removed while this key was held: finish cleanly.
                if ev.value == 0 {
                    self.holds.remove(&ev.code);
                    if hold.fired {
                        outputs.push(Output::InjectKey(ev.code, 0));
                    }
                }
            } else {
                // Unrelated EV_KEY sharing the same SYN frame: keep it.
                passthrough.push(*ev);
            }
        }
        if !passthrough.is_empty() {
            passthrough.push(RawEvent {
                type_: EV_SYN,
                code: SYN_REPORT,
                value: 0,
            });
            outputs.push(Output::Forward(passthrough));
        }
        outputs
    }

    /// Earliest deadline among currently held `Action::Hold` keys.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.holds
            .values()
            .filter(|hold| !hold.fired)
            .map(|hold| hold.deadline)
            .min()
    }

    /// Fire any `Action::Hold` keys whose deadline has passed.
    pub fn poll_expired(&mut self, now: Instant) -> Vec<Output> {
        let mut outputs = Vec::new();
        for (&code, hold) in &mut self.holds {
            if !hold.fired && now >= hold.deadline {
                hold.fired = true;
                outputs.push(Output::InjectKey(code, 1));
            }
        }
        outputs
    }

    /// Release any fired holds (e.g. if the rule set is cleared while held).
    pub fn release_all(&mut self) -> Vec<Output> {
        let mut outputs = Vec::new();
        for (code, hold) in self.holds.drain() {
            if hold.fired {
                outputs.push(Output::InjectKey(code, 0));
            }
        }
        outputs
    }
}

/// Runtime status reported by the input router.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouterStatus {
    pub grabbed: Vec<String>,
    pub active_rules: usize,
    pub errors: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decode a `/proc/bus/input/devices` 32-bit-word `KEY=` hex string into
    /// an `EVIOCGBIT`-format byte array (little-endian bits per byte).
    fn bits_from_proc_hex(hex_words: &str) -> Vec<u8> {
        let words: Vec<u32> = hex_words
            .split_whitespace()
            .map(|word| u32::from_str_radix(word, 16).unwrap())
            .rev()
            .collect();
        let mut bytes = Vec::with_capacity(words.len() * 4);
        for word in words {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn matches_real_tv_remotes_and_ignores_synthetic_and_hid_devices() {
        // Real snapshots from tv-living (T-PTMDEUC, Tizen 6.5).
        let ir_rc = bits_from_proc_hex(
            "3fff01 20783 30000 4820408 7fa001f c0000000 0 4000048 f33fffff 0 0 0 \
             1fe01ff 737fef07 f9ffc3d7 bfdc75b7 b01e1680 83a0001f f8000000 10001ffe",
        );
        let bt_sc = bits_from_proc_hex(
            "f1000 10380 30000 60400 3fa0007 0 0 7f80000 2000000 0 0 10000 385027 \
             33610700 994241c0 10425014 a0101680 180001f f8000000 10001ffe",
        );
        let hid_kbd = bits_from_proc_hex("e080ffdf 1cfffff ffffffff fffffffe");
        let panel = bits_from_proc_hex("8800000 2028 200000 100000 0 0 0");
        let all_ones = vec![0xffu8; 96];

        assert!(should_grab_device("wt61p807 rc device", &ir_rc));
        assert!(should_grab_device("Smart Control", &ir_rc));
        assert!(should_grab_device("Smart Control 2016", &bt_sc));

        assert!(!should_grab_device("wt61p807 panel key device", &panel));
        assert!(!should_grab_device("Smart Control 2016 Keyboard", &hid_kbd));
        assert!(!should_grab_device("Smart Control 2016 Mouse", &hid_kbd));
        assert!(!should_grab_device("AUTO_MODE_DEVICE", &all_ones));
        assert!(!should_grab_device("Context-manager Device", &all_ones));
        assert!(!should_grab_device("SMART_VIEW", &all_ones));
        assert!(!should_grab_device("Smart Control 2016", &all_ones));
    }

    #[test]
    fn validates_and_compiles_rules() {
        let mut raw = BTreeMap::new();
        raw.insert("netflix".into(), "disabled".into());
        raw.insert("prime".into(), "hold".into());
        raw.insert("tvplus".into(), "app:org.xbmc.kodi".into());
        raw.insert("youtube".into(), "default".into());
        raw.insert("key:245".into(), "dock".into());

        let clean = normalize_config(&raw).unwrap();
        assert!(!clean.contains_key("youtube"));
        assert_eq!(clean["netflix"], "disabled");

        let rules = compile_rules(true, &clean).unwrap();
        assert_eq!(rules[&HOME_CODE], Action::Dock);
        assert_eq!(rules[&226], Action::Disabled);
        assert_eq!(rules[&221], Action::Hold);
        assert_eq!(rules[&560], Action::App("org.xbmc.kodi".into()));
        assert_eq!(rules[&245], Action::Dock);

        assert!(parse_button_code("bogus").is_err());
        assert!(parse_button_code("key:63").is_err());
        assert!(Action::parse("app:bad id; rm -rf /").is_err());
        assert!(Action::parse("explode").is_err());
    }

    fn key_frame(code: u16, value: i32) -> [RawEvent; 3] {
        [
            RawEvent {
                type_: 0x04, // EV_MSC
                code: 0x04,  // MSC_SCAN
                value: 0x1234,
            },
            RawEvent {
                type_: EV_KEY,
                code,
                value,
            },
            RawEvent {
                type_: EV_SYN,
                code: SYN_REPORT,
                value: 0,
            },
        ]
    }

    #[test]
    fn disables_swallows_frame_and_forwards_other_keys() {
        let mut rules = BTreeMap::new();
        rules.insert(226, Action::Disabled);
        rules.insert(HOME_CODE, Action::Dock);
        let mut filter = DeviceFilter::new();
        let t0 = Instant::now();

        // Disabled Netflix key: entire MSC + KEY + SYN frame is swallowed.
        for ev in key_frame(226, 1) {
            assert!(filter.push(ev, t0, &rules).is_empty());
        }
        for ev in key_frame(226, 0) {
            assert!(filter.push(ev, t0, &rules).is_empty());
        }

        // Home key: launches dock on press only, swallows release.
        let mut out = Vec::new();
        for ev in key_frame(HOME_CODE, 1) {
            out.extend(filter.push(ev, t0, &rules));
        }
        assert_eq!(out, [Output::Launch(DOCK_APP.into())]);
        for ev in key_frame(HOME_CODE, 0) {
            assert!(filter.push(ev, t0, &rules).is_empty());
        }

        // Normal key (Up = 103): forwarded verbatim with MSC + KEY + SYN.
        let frame = key_frame(103, 1);
        let mut out = Vec::new();
        for ev in frame {
            out.extend(filter.push(ev, t0, &rules));
        }
        assert_eq!(out, [Output::Forward(frame.to_vec())]);
    }

    #[test]
    fn hold_action_ignores_brief_tap_and_fires_after_threshold() {
        let mut rules = BTreeMap::new();
        rules.insert(221, Action::Hold);
        let mut filter = DeviceFilter::new();
        let t0 = Instant::now();

        // Brief tap (200 ms): completely ignored.
        for ev in key_frame(221, 1) {
            assert!(filter.push(ev, t0, &rules).is_empty());
        }
        assert_eq!(filter.next_deadline(), Some(t0 + HOLD_DURATION));
        assert!(filter
            .poll_expired(t0 + Duration::from_millis(200))
            .is_empty());
        for ev in key_frame(221, 0) {
            assert!(filter
                .push(ev, t0 + Duration::from_millis(200), &rules)
                .is_empty());
        }
        assert_eq!(filter.next_deadline(), None);

        // Long press (700 ms): fires key-down at 600 ms and key-up on release.
        for ev in key_frame(221, 1) {
            assert!(filter.push(ev, t0, &rules).is_empty());
        }
        assert_eq!(
            filter.poll_expired(t0 + HOLD_DURATION),
            [Output::InjectKey(221, 1)]
        );
        // Repeat while held does nothing extra.
        for ev in key_frame(221, 2) {
            assert!(filter
                .push(ev, t0 + Duration::from_millis(650), &rules)
                .is_empty());
        }
        let mut out = Vec::new();
        for ev in key_frame(221, 0) {
            out.extend(filter.push(ev, t0 + Duration::from_millis(700), &rules));
        }
        assert_eq!(out, [Output::InjectKey(221, 0)]);
    }
}
