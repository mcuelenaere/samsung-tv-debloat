//! `tv-patchd`: runs the suite's tweaks to apps and to the TV (`tweaks/`),
//! each behind a switch of its own, plus remote shortcut-button overrides.
//!
//! Configured in `/opt/tv-suite/etc/patchd.json` and
//! `/opt/tv-suite/etc/buttons.json`; root and the `org.tvauth.ui` manager
//! control it over `/run/tv-suite/patchd.sock`.

// The daemon uses Linux-only interfaces.
#[cfg(target_os = "linux")]
mod daemon;

/// Every tweak, in the order the TV suite app lists them.
#[cfg(target_os = "linux")]
fn tweaks(router: tv_input::Router) -> std::io::Result<Vec<Box<dyn tv_tweak::Tweak>>> {
    use tv_mitm::webapp::Patched;
    Ok(vec![
        Box::new(tweak_youtube::Youtube::start()?),
        Box::new(Patched::start(&tweak_vtmgo::APP)?),
        Box::new(Patched::start(&tweak_vrtmax::APP)?),
        Box::new(Patched::start(&tweak_play::APP)?),
        Box::new(tweak_custom_home::CustomHome::start(router)),
    ])
}

fn main() {
    #[cfg(target_os = "linux")]
    {
        tv_mitm::trust::run_if_child();
        tweak_youtube::cobalt::run_if_child();
        daemon::main(tweaks);
    }
    #[cfg(not(target_os = "linux"))]
    eprintln!("tv-patchd runs on the TV (Linux) only");
}
