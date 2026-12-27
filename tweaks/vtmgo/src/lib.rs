//! Skips ads in VTM GO: adds `vtmgo.js` to its page (see the README).

// Links the TV's libraries, so the tests leave it out.
#[cfg(all(target_os = "linux", not(test)))]
pub static APP: tv_mitm::webapp::WebApp = tv_mitm::webapp::WebApp {
    id: "vtmgo",
    name: "VTM GO",
    app: "P32gyYud3Y.VTMGO",
    host: "samsung.vtmgo.be",
    address: "127.0.0.2",
    ca: "tv-suite VTM GO CA",
    also_trust: None,
    site: tv_mitm::webapp::SITE,
    script: include_bytes!("vtmgo.js"),
    title: "Skip ads",
    subtitle: "No ad breaks or pause ads in the VTM GO app, except on live TV",
    switched: [
        "VTM GO now skips ads. Open it to use it.",
        "VTM GO is back to normal.",
    ],
};

#[cfg(test)]
#[test]
fn script() {
    let test = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vtmgo.test.js");
    match std::process::Command::new("node").arg(test).status() {
        Ok(status) => assert!(status.success()),
        Err(error) => eprintln!("skipped, no node: {error}"),
    }
}
