//! Standing between an app and its own site: a listener for the app's
//! connections, TLS with a certificate of ours towards the app and the TV's
//! verifying TLS towards the site, and a script added to the site's pages.

pub mod http;
// Links the TV's libssl, so the tests leave it out.
#[cfg(all(target_os = "linux", not(test)))]
pub mod proxy;
