//! Host-testable policy of `tv-blockd`: what to block, what never to touch,
//! the firmware update lock's lists, and the `changes.json` record. The
//! daemon (`main.rs`) applies it on the TV.

pub mod policy;

pub mod record;

pub mod services;

pub mod sysinfo;

pub mod update;
