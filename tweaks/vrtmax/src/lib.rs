//! Skips what VRT MAX plays before a programme: adds `vrtmax.js` to its page
//! (see the README).

// Links the TV's libraries, so the tests leave it out.
#[cfg(all(target_os = "linux", not(test)))]
pub static APP: tv_mitm::webapp::WebApp = tv_mitm::webapp::WebApp {
    id: "vrtmax",
    name: "VRT MAX",
    app: "hREVtvPUcS.VRTNU",
    host: "samsung-tv.vrt.be",
    address: "127.0.0.3",
    ca: "tv-suite VRT MAX CA",
    also_trust: None,
    site: tv_mitm::webapp::SITE,
    script: include_bytes!("vrtmax.js"),
    title: "Skip pre-rolls",
    subtitle: "No ads or opening clip before a programme in the VRT MAX app",
    switched: [
        "VRT MAX now skips pre-rolls. Open it to use it.",
        "VRT MAX is back to normal.",
    ],
};

#[cfg(test)]
#[test]
fn script() {
    let test = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vrtmax.test.js");
    match std::process::Command::new("node").arg(test).status() {
        Ok(status) => assert!(status.success()),
        Err(error) => eprintln!("skipped, no node: {error}"),
    }
}
