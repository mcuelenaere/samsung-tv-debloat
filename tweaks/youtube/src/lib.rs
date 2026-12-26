//! TizenTube inside Samsung's own YouTube app, without installing anything
//! (the approach of Vetro's YouTube plugin).
//!
//! - A local proxy on `127.0.0.2:8102` tunnels everything except
//!   www.youtube.com, which it opens with a certificate of its own to add
//!   TizenTube to the `/tv` page.
//! - Only Cobalt trusts that certificate: its CA is added to a copy of
//!   Cobalt's content folder (`--content`), never to the TV's trust store.
//! - Samsung's YouTube button gets the `--proxy`/`--content` flags through
//!   webappservice's database. The proxy list ends in `direct://`, so with
//!   tv-patchd gone YouTube still opens, unpatched.

pub mod cobalt;
pub mod local;
pub mod row;

// These link the TV's libraries, so the tests leave them out.
#[cfg(all(target_os = "linux", not(test)))]
mod proxy;
#[cfg(all(target_os = "linux", not(test)))]
mod tweak;
#[cfg(all(target_os = "linux", not(test)))]
pub use tweak::Youtube;

/// YouTube's TV start page: `/tv`, `/tv?...` or `/tv#...`, not `/tv_config`.
pub fn is_tv_page(target: &str) -> bool {
    target == "/tv" || target.starts_with("/tv?") || target.starts_with("/tv#")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tv_page_matching() {
        assert!(is_tv_page("/tv"));
        assert!(is_tv_page("/tv?x=1"));
        assert!(!is_tv_page("/tv_config"));
        assert!(!is_tv_page("/tvx"));
    }
}
