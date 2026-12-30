//! Host-testable policy of `tv-blockd`: what to block, what never to touch,
//! the firmware update lock's lists, the `changes.json` record, and the
//! suite's own updates. The daemon (`main.rs`) applies it on the TV.

pub mod policy;

pub mod record;

pub mod self_update;

pub mod sysinfo;

pub mod update;
