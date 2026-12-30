use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};
use tv_input::{normalize_config, Router, BUTTONS};
use tv_tizen::peer::{listen, wait_readable};
use tv_tweak::{load_json, log, run as run_command, save_json, Switches, Tweak, STATE};

/// Each tweak's id and whether it is on.
type Config = BTreeMap<String, bool>;
/// Each overridden remote button's id and its action (`disabled`, `hold`,
/// `dock`, `app:<app_id>`).
type Buttons = BTreeMap<String, String>;
type Tweaks = fn(Router) -> io::Result<Vec<Box<dyn Tweak>>>;

const CONFIG: &str = "/opt/tv-suite/etc/patchd.json";
const BUTTONS_CONFIG: &str = "/opt/tv-suite/etc/buttons.json";
const RUN_DIR: &str = "/run/tv-suite";
const SOCKET: &str = "/run/tv-suite/patchd.sock";
const APP_LAUNCHER: &str = "/usr/bin/app_launcher";

const UI_LABEL: &str = "User::Pkg::org.tvauth.ui";
const UI_UID: u32 = 5001;

const TICK: Duration = Duration::from_secs(60);

/// `tweaks` starts them; client commands never call it.
pub fn main(tweaks: Tweaks) {
    if let Err(error) = run(tweaks) {
        log(&format!("fatal: {error}"));
        eprintln!("tv-patchd: {error}");
        std::process::exit(1);
    }
}

fn run(tweaks: Tweaks) -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let client = |request| tv_proto::call_and_print(SOCKET, &request);
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => {}
        [method @ ("status" | "undo" | "update")] => return client(json!({"method": method})),
        ["set", config] => {
            let config: Value = serde_json::from_str(config)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            return client(json!({"method": "set", "config": config}));
        }
        ["buttons", buttons] => {
            let buttons: Value = serde_json::from_str(buttons)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            return client(json!({"method": "set_buttons", "buttons": buttons}));
        }
        _ => {
            println!(
                "usage: tv-patchd                run the daemon\n\
                 \x20      tv-patchd status         print config and state\n\
                 \x20      tv-patchd set JSON       replace the tweak switches, e.g. '{{\"<tweak>\":true}}'\n\
                 \x20      tv-patchd buttons JSON   replace remote button overrides, e.g. '{{\"netflix\":\"disabled\"}}'\n\
                 \x20      tv-patchd undo           switch everything off and put the TV back\n\
                 \x20      tv-patchd update         install the newest release of what the tweaks use\n\
                 config: {CONFIG}, {BUTTONS_CONFIG}; control socket: {SOCKET}"
            );
            return Ok(());
        }
    }
    fs::create_dir_all(RUN_DIR)?;
    fs::create_dir_all(Path::new(CONFIG).parent().unwrap())?;
    fs::create_dir_all(STATE)?;
    fs::set_permissions(STATE, fs::Permissions::from_mode(0o700))?;

    let router = Router::start(launch_app, log);
    let raw_buttons: Buttons = load_json(BUTTONS_CONFIG);
    let mut buttons = match normalize_config(&raw_buttons) {
        Ok(clean) => clean,
        Err(error) => {
            log(&format!("buttons config invalid ({error}); ignoring"));
            Buttons::new()
        }
    };
    if let Err(error) = router.set_buttons(&buttons) {
        log(&format!("buttons init: {error}"));
    }

    let mut switches = Switches::new(tweaks(router.clone())?, &load_json(CONFIG));
    let listener = listen(SOCKET)?;
    log("started");

    switches.reconcile();
    let mut next = Instant::now() + TICK;
    loop {
        let timeout = next.saturating_duration_since(Instant::now());
        if wait_readable(&listener, timeout) {
            if let Ok((stream, _)) = listener.accept() {
                if let Err(error) = serve(&mut switches, &router, &mut buttons, stream) {
                    log(&format!("client: {error}"));
                }
            }
        }
        if Instant::now() >= next {
            switches.reconcile();
            next = Instant::now() + TICK;
        }
    }
}

fn launch_app(app_id: String) {
    if let Err(error) = tv_tizen::app::reset_screensaver() {
        log(&format!("screensaver reset: {error}"));
    }
    if let Err(error) = run_command(Command::new(APP_LAUNCHER).args(["-s", &app_id])) {
        log(&format!("launch {app_id}: {error}"));
    }
}

fn serve(
    switches: &mut Switches,
    router: &Router,
    buttons: &mut Buttons,
    stream: UnixStream,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let (uid, label) = tv_tizen::peer::credentials(&stream)?;
    let mut writer = stream.try_clone()?;
    if !(uid == 0 || (uid == UI_UID && label == UI_LABEL)) {
        log(&format!("refused uid={uid} label={label}"));
        return tv_proto::write_json(&mut writer, &json!({"status": "denied"}));
    }
    let line = tv_proto::read_message(&mut BufReader::new(stream), 64 * 1024)?;
    let request: Value = serde_json::from_slice(&line)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let response = match request["method"].as_str() {
        Some("status") => status_response(switches, router, buttons, None),
        Some("set") => match serde_json::from_value::<Config>(request["config"].clone()) {
            Ok(config) => {
                log(&format!("config set by uid={uid} label={label}"));
                let message = switches.set(&config, save);
                status_response(
                    switches,
                    router,
                    buttons,
                    (!message.is_empty()).then_some(&message),
                )
            }
            Err(error) => json!({"status": "error", "error": error.to_string()}),
        },
        Some("set_buttons") => {
            match serde_json::from_value::<Buttons>(request["buttons"].clone()) {
                Ok(raw) => match normalize_config(&raw) {
                    Ok(clean) => match router.set_buttons(&clean) {
                        Ok(()) => {
                            log(&format!("buttons set by uid={uid} label={label}"));
                            *buttons = clean;
                            save_buttons(buttons);
                            let message = if buttons.is_empty() {
                                "Remote buttons reset to default."
                            } else {
                                "Remote button overrides updated."
                            };
                            status_response(switches, router, buttons, Some(message))
                        }
                        Err(error) => json!({"status": "error", "error": error}),
                    },
                    Err(error) => json!({"status": "error", "error": error}),
                },
                Err(error) => json!({"status": "error", "error": error.to_string()}),
            }
        }
        Some("undo") => {
            log(&format!("undo by uid={uid} label={label}"));
            buttons.clear();
            save_buttons(buttons);
            let _ = router.set_buttons(buttons);
            switches.set(&Config::new(), save);
            status_response(switches, router, buttons, None)
        }
        // `tweak`: only that one.
        Some("update") => match switches.update(request["tweak"].as_str()) {
            Ok(message) => status_response(switches, router, buttons, Some(&message)),
            Err(error) => json!({"status": "error", "error": error}),
        },
        _ => json!({"status": "error", "error": "unknown method"}),
    };
    tv_proto::write_json(&mut writer, &response)
}

fn status_response(
    switches: &Switches,
    router: &Router,
    buttons: &Buttons,
    message: Option<&str>,
) -> Value {
    let mut response = switches.status(message);
    let rstatus = router.status();
    if !rstatus.errors.is_empty() {
        if let Some(errors) = response["report"]["errors"].as_array_mut() {
            for error in &rstatus.errors {
                errors.push(json!(format!("remote buttons: {error}")));
            }
        }
    }
    let known: Vec<Value> = BUTTONS
        .iter()
        .map(|entry| {
            json!({
                "id": entry.id,
                "label": entry.label,
                "code": entry.code,
            })
        })
        .collect();
    response["buttons"] = json!({
        "rules": buttons,
        "grabbed": rstatus.grabbed,
        "errors": rstatus.errors,
        "known": known,
    });
    response
}

fn save(config: &Config) {
    if let Err(error) = save_json(CONFIG, config) {
        log(&format!("config save: {error}"));
    }
}

fn save_buttons(buttons: &Buttons) {
    if let Err(error) = save_json(BUTTONS_CONFIG, buttons) {
        log(&format!("buttons save: {error}"));
    }
}
