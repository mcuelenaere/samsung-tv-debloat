//! Standing between an app and its own site: a listener for the app's
//! connections, TLS with a certificate of ours towards the app and the TV's
//! verifying TLS towards the site, and a script added to the site's pages.
//!
//! An app gets here through its own proxy setting, or through [`redirect`]
//! and `trust`; `webapp` does all of that for apps that are only a page.

pub mod dns;
pub mod http;
pub mod redirect;
// These link the TV's libraries, so the tests leave them out.
#[cfg(all(target_os = "linux", not(test)))]
pub mod proxy;
#[cfg(all(target_os = "linux", not(test)))]
pub mod trust;
#[cfg(all(target_os = "linux", not(test)))]
pub mod webapp;
