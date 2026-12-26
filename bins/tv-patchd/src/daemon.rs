use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::io::{self, BufReader};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};
use tv_tweak::{load_json, log, save_json, Switches, Tweak, STATE};

/// Each tweak's id and whether it is on.
type Config = BTreeMap<String, bool>;
type Tweaks = fn() -> io::Result<Vec<Box<dyn Tweak>>>;

const CONFIG: &str = "/opt/tv-suite/etc/patchd.json";
const RUN_DIR: &str = "/run/tv-suite";
const SOCKET: &str = "/run/tv-suite/patchd.sock";

const UI_LABEL: &str = "User::Pkg::org.tvauth.ui";
const UI_UID: u32 = 5001;
const USERS_GID: u32 = 100;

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
        _ => {
            println!(
                "usage: tv-patchd            run the daemon\n\
                 \x20      tv-patchd status     print config and state\n\
                 \x20      tv-patchd set JSON   replace the config, e.g. '{{\"<tweak>\":true}}'\n\
                 \x20      tv-patchd undo       switch everything off and put the TV back\n\
                 \x20      tv-patchd update     install the newest release of what the tweaks use\n\
                 config: {CONFIG}; control socket: {SOCKET}"
            );
            return Ok(());
        }
    }
    fs::create_dir_all(RUN_DIR)?;
    fs::create_dir_all(Path::new(CONFIG).parent().unwrap())?;
    fs::create_dir_all(STATE)?;
    fs::set_permissions(STATE, fs::Permissions::from_mode(0o700))?;
    let mut switches = Switches::new(tweaks()?, &load_json(CONFIG));
    let _ = fs::remove_file(SOCKET);
    let listener = UnixListener::bind(SOCKET)?;
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o660))?;
    let path = CString::new(SOCKET).unwrap();
    unsafe { libc::chown(path.as_ptr(), 0, USERS_GID) };
    log("started");

    switches.reconcile();
    let mut next = Instant::now() + TICK;
    loop {
        let timeout = next.saturating_duration_since(Instant::now());
        if wait_readable(&listener, timeout) {
            if let Ok((stream, _)) = listener.accept() {
                if let Err(error) = serve(&mut switches, stream) {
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

/// Client mode: one request over the control socket, response to stdout.
fn client(request: Value) -> io::Result<()> {
    let response = tv_proto::call(SOCKET, &request)?;
    let value: Value = serde_json::from_slice(&response)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&value).unwrap_or_default()
    );
    if value["status"] == "ok" {
        Ok(())
    } else {
        Err(io::Error::other(
            value["error"].as_str().unwrap_or("failed").to_owned(),
        ))
    }
}

fn wait_readable(listener: &UnixListener, timeout: Duration) -> bool {
    let mut poll = libc::pollfd {
        fd: listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
    unsafe { libc::poll(&mut poll, 1, millis) > 0 }
}

fn serve(switches: &mut Switches, stream: UnixStream) -> io::Result<()> {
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
        Some("status") => switches.status(None),
        Some("set") => match serde_json::from_value::<Config>(request["config"].clone()) {
            Ok(config) => {
                log(&format!("config set by uid={uid} label={label}"));
                let message = switches.set(&config, save);
                switches.status((!message.is_empty()).then_some(&message))
            }
            Err(error) => json!({"status": "error", "error": error.to_string()}),
        },
        Some("undo") => {
            log(&format!("undo by uid={uid} label={label}"));
            switches.set(&Config::new(), save);
            switches.status(None)
        }
        // `tweak`: only that one.
        Some("update") => match switches.update(request["tweak"].as_str()) {
            Ok(message) => switches.status(Some(&message)),
            Err(error) => json!({"status": "error", "error": error}),
        },
        _ => json!({"status": "error", "error": "unknown method"}),
    };
    tv_proto::write_json(&mut writer, &response)
}

fn save(config: &Config) {
    if let Err(error) = save_json(CONFIG, config) {
        log(&format!("config save: {error}"));
    }
}
