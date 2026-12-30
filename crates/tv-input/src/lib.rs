//! Linux `evdev` + `/dev/uinput` remote button interceptor for Samsung Tizen TVs.
//!
//! Grabs physical remote input nodes (`EVIOCGRAB`) only while at least one
//! button rule is active, clones each node through `/dev/uinput` with its
//! original name and capabilities so `enlightenment`'s keyrouter treats normal
//! keys identically, and swallows / holds / remaps configured keys.

pub mod filter;
#[cfg(target_os = "linux")]
mod linux;

pub use filter::{
    button, compile_rules, normalize_config, parse_button_code, should_grab_device, Action, Button,
    RouterStatus, BUTTONS, DOCK_APP, HOLD_DURATION, HOME_CODE,
};
#[cfg(target_os = "linux")]
pub use linux::Router;
