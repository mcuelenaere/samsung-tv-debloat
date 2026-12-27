//! TizenTube inside Samsung's own YouTube app, without installing anything:
//! a [`tv_mitm::webapp`] like VTM GO, except that YouTube is Cobalt, with CAs
//! of its own, and that the script is downloaded (see the README).

#[cfg(any(target_os = "linux", test))]
pub mod cobalt;
#[cfg(any(target_os = "linux", test))]
mod flags;

// Links the TV's libraries, so the tests leave it out.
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
