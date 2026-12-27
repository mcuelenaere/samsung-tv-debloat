//! Skips ads in Play: adds `play.js` to its page (see the README).

// Links the TV's libraries, so the tests leave it out.
#[cfg(all(target_os = "linux", not(test)))]
pub static APP: tv_mitm::webapp::WebApp = tv_mitm::webapp::WebApp {
    id: "play",
    name: "Play",
    app: "v5nL9eupWh.GoPlay",
    host: "tv-apps.play.tv",
    address: "127.0.0.5",
    ca: "tv-suite Play CA",
    also_trust: None,
    site: tv_mitm::webapp::SITE,
    script: include_bytes!("play.js"),
    title: "Skip ads",
    subtitle: "No ad breaks in the Play app, except on live TV",
    switched: [
        "Play now skips ads. Open it to use it.",
        "Play is back to normal.",
    ],
};

#[cfg(test)]
#[test]
fn script() {
    let test = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/play.test.js");
    match std::process::Command::new("node").arg(test).status() {
        Ok(status) => assert!(status.success()),
        Err(error) => eprintln!("skipped, no node: {error}"),
    }
}
