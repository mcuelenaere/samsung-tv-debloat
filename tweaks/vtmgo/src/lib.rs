//! Skips ads in VTM GO. Its app is only a page on samsung.vtmgo.be: that name
//! is redirected to a listener of ours, which adds `vtmgo.js` to the page
//! (see the README).

// Links the TV's libraries, so the tests leave it out.
#[cfg(all(target_os = "linux", not(test)))]
mod tweak;
#[cfg(all(target_os = "linux", not(test)))]
pub use tweak::VtmGo;

/// The app opens `/release/index.html`.
pub fn is_html_path(target: &str) -> bool {
    let path = target.split(['?', '#']).next().unwrap_or_default();
    path.ends_with('/') || path.ends_with(".html")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_matching() {
        assert!(is_html_path("/release/index.html?a=1"));
        assert!(is_html_path("/release/"));
        assert!(!is_html_path("/release/app.js?x=/"));
    }

    #[test]
    fn script() {
        let test = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vtmgo.test.js");
        match std::process::Command::new("node").arg(test).status() {
            Ok(status) => assert!(status.success()),
            Err(error) => eprintln!("skipped, no node: {error}"),
        }
    }
}
