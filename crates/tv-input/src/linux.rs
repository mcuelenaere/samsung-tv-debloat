//! Linux `evdev` + `/dev/uinput` implementation of [`Router`].

use crate::filter::{
    bit_set, compile_rules, should_grab_device, Action, DeviceFilter, Output, RawEvent,
    RouterStatus, EV_KEY, EV_SYN, SYN_REPORT,
};
use std::collections::{BTreeMap, HashSet};
use std::ffi::{CStr, CString};
use std::fs;
use std::mem::{size_of, zeroed};
use std::os::raw::{c_int, c_void};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

// Linux evdev / uinput ioctl numbers (same across ARM32 and x86_64).
const EVIOCGID: libc::Ioctl = 0x8008_4502_u32 as libc::Ioctl;
const EVIOCGRAB: libc::Ioctl = 0x4004_4590_u32 as libc::Ioctl;
const UI_DEV_CREATE: libc::Ioctl = 0x0000_5501_u32 as libc::Ioctl;
const UI_DEV_DESTROY: libc::Ioctl = 0x0000_5502_u32 as libc::Ioctl;
const UI_DEV_SETUP: libc::Ioctl = 0x405c_5503_u32 as libc::Ioctl;
const UI_SET_EVBIT: libc::Ioctl = 0x4004_5564_u32 as libc::Ioctl;
const UI_SET_KEYBIT: libc::Ioctl = 0x4004_5565_u32 as libc::Ioctl;
const UI_SET_RELBIT: libc::Ioctl = 0x4004_5566_u32 as libc::Ioctl;
const UI_SET_MSCBIT: libc::Ioctl = 0x4004_5568_u32 as libc::Ioctl;
const UI_SET_PROPBIT: libc::Ioctl = 0x4004_556e_u32 as libc::Ioctl;

const EV_REL: u16 = 0x02;
const EV_MSC: u16 = 0x04;
const EV_MAX: usize = 0x1f;
const KEY_MAX: usize = 0x2ff;
const REL_MAX: usize = 0x0f;
const MSC_MAX: usize = 0x07;
const INPUT_PROP_MAX: usize = 0x1f;

const fn ioc_read(kind: u8, nr: u8, size: usize) -> libc::Ioctl {
    ((2u32 << 30) | ((size as u32) << 16) | ((kind as u32) << 8) | (nr as u32)) as libc::Ioctl
}

const fn eviocgname(len: usize) -> libc::Ioctl {
    ioc_read(b'E', 0x06, len)
}

const fn eviocgprop(len: usize) -> libc::Ioctl {
    ioc_read(b'E', 0x09, len)
}

const fn eviocgbit(ev: u8, len: usize) -> libc::Ioctl {
    ioc_read(b'E', 0x20 + ev, len)
}

const fn ui_get_sysname(len: usize) -> libc::Ioctl {
    ioc_read(b'U', 44, len)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
struct UinputSetup {
    id: InputId,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InputEvent {
    time: libc::timeval,
    type_: u16,
    code: u16,
    value: i32,
}

struct Shared {
    state: Mutex<State>,
    wake_tx: c_int,
}

struct State {
    home_dock: bool,
    buttons: BTreeMap<String, String>,
    rules: BTreeMap<u16, Action>,
    status: RouterStatus,
}

/// Shared handle to the background `evdev` + `/dev/uinput` router thread.
#[derive(Clone)]
pub struct Router {
    shared: Arc<Shared>,
}

impl Router {
    /// Start the router and its non-blocking app-launch worker.
    pub fn start<F>(on_launch: F, log: fn(&str)) -> Self
    where
        F: Fn(String) + Send + 'static,
    {
        let mut pipe_fds = [-1 as c_int; 2];
        let rc = unsafe { libc::pipe2(pipe_fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) };
        let (wake_rx, wake_tx) = if rc == 0 {
            (pipe_fds[0], pipe_fds[1])
        } else {
            log(&format!(
                "tv-input: pipe2 failed: {}",
                std::io::Error::last_os_error()
            ));
            (-1, -1)
        };

        let (launch_tx, launch_rx) = mpsc::channel::<String>();
        thread::spawn(move || {
            while let Ok(app_id) = launch_rx.recv() {
                on_launch(app_id);
            }
        });

        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                home_dock: false,
                buttons: BTreeMap::new(),
                rules: BTreeMap::new(),
                status: RouterStatus::default(),
            }),
            wake_tx,
        });

        let runner = shared.clone();
        thread::spawn(move || run_loop(runner, wake_rx, launch_tx, log));

        Self { shared }
    }

    /// Enable or disable Home (`XF86Home`, 63) -> TV suite dock interception.
    pub fn set_home_dock(&self, on: bool) {
        let mut state = self.lock();
        if state.home_dock == on {
            return;
        }
        state.home_dock = on;
        if let Ok(rules) = compile_rules(state.home_dock, &state.buttons) {
            state.rules = rules;
        }
        drop(state);
        self.wake();
    }

    /// Replace the configured shortcut-button rules.
    pub fn set_buttons(&self, buttons: &BTreeMap<String, String>) -> Result<(), String> {
        let mut state = self.lock();
        let rules = compile_rules(state.home_dock, buttons)?;
        state.buttons = buttons.clone();
        state.rules = rules;
        drop(state);
        self.wake();
        Ok(())
    }

    /// Current grabbed devices and errors.
    pub fn status(&self) -> RouterStatus {
        self.lock().status.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn wake(&self) {
        if self.shared.wake_tx >= 0 {
            let byte = 1u8;
            unsafe {
                libc::write(self.shared.wake_tx, (&byte as *const u8).cast(), 1);
            }
        }
    }
}

struct GrabbedDevice {
    event_name: String,
    dev_name: String,
    fd: c_int,
    uinput_fd: c_int,
    own_sysname: String,
    filter: DeviceFilter,
}

impl GrabbedDevice {
    fn write_raw(&self, events: &[RawEvent]) {
        if events.is_empty() {
            return;
        }
        let mut wire = Vec::with_capacity(events.len());
        let zero_time = libc::timeval {
            tv_sec: 0,
            tv_usec: 0,
        };
        for ev in events {
            wire.push(InputEvent {
                time: zero_time,
                type_: ev.type_,
                code: ev.code,
                value: ev.value,
            });
        }
        let bytes = wire.len() * size_of::<InputEvent>();
        unsafe {
            libc::write(self.uinput_fd, wire.as_ptr().cast(), bytes);
        }
    }

    fn emit_key(&self, code: u16, value: i32) {
        self.write_raw(&[
            RawEvent {
                type_: EV_KEY,
                code,
                value,
            },
            RawEvent {
                type_: EV_SYN,
                code: SYN_REPORT,
                value: 0,
            },
        ]);
    }

    fn dispatch(&self, outputs: Vec<Output>, launch_tx: &Sender<String>) {
        for output in outputs {
            match output {
                Output::Forward(events) => self.write_raw(&events),
                Output::InjectKey(code, value) => self.emit_key(code, value),
                Output::Launch(app_id) => {
                    let _ = launch_tx.send(app_id);
                }
            }
        }
    }
}

impl Drop for GrabbedDevice {
    fn drop(&mut self) {
        unsafe {
            if self.fd >= 0 {
                libc::ioctl(self.fd, EVIOCGRAB, 0 as c_int);
                libc::close(self.fd);
            }
            if self.uinput_fd >= 0 {
                libc::ioctl(self.uinput_fd, UI_DEV_DESTROY);
                libc::close(self.uinput_fd);
            }
        }
    }
}

fn run_loop(shared: Arc<Shared>, wake_rx: c_int, launch_tx: Sender<String>, log: fn(&str)) {
    let inotify_fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if inotify_fd >= 0 {
        let dir = CString::new("/dev/input").unwrap();
        let mask = libc::IN_CREATE | libc::IN_ATTRIB | libc::IN_DELETE;
        unsafe { libc::inotify_add_watch(inotify_fd, dir.as_ptr(), mask) };
    }

    let mut devices: Vec<GrabbedDevice> = Vec::new();
    let mut own_sysnames: HashSet<String> = HashSet::new();
    let mut rescan_at: Option<Instant> = Some(Instant::now());

    loop {
        let rules = shared
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .rules
            .clone();

        if rules.is_empty() {
            if !devices.is_empty() {
                for dev in &mut devices {
                    let outputs = dev.filter.release_all();
                    dev.dispatch(outputs, &launch_tx);
                }
                devices.clear();
                own_sysnames.clear();
                log("tv-input: released all remote grabs");
            }
            update_status(&shared, &devices, 0, Vec::new());
            rescan_at = None;
        } else if rescan_at.is_some_and(|at| Instant::now() >= at) || devices.is_empty() {
            rescan_at = None;
            let errors = sync_devices(&mut devices, &mut own_sysnames, log);
            update_status(&shared, &devices, rules.len(), errors);
        } else {
            // Keep active_rules count current even when grabbed set is unchanged.
            let mut state = shared
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            state.status.active_rules = rules.len();
        }

        // Build pollfd set: [wake_rx, inotify_fd (when active), device fds...]
        let mut fds: Vec<libc::pollfd> = Vec::with_capacity(2 + devices.len());
        if wake_rx >= 0 {
            fds.push(libc::pollfd {
                fd: wake_rx,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let inotify_idx = if !rules.is_empty() && inotify_fd >= 0 {
            let idx = fds.len();
            fds.push(libc::pollfd {
                fd: inotify_fd,
                events: libc::POLLIN,
                revents: 0,
            });
            Some(idx)
        } else {
            None
        };
        let dev_start = fds.len();
        for dev in &devices {
            fds.push(libc::pollfd {
                fd: dev.fd,
                events: libc::POLLIN,
                revents: 0,
            });
        }

        // Compute nearest wake deadline (pending hold timer or hotplug rescan).
        let mut deadline = rescan_at;
        for dev in &devices {
            if let Some(hold_due) = dev.filter.next_deadline() {
                deadline = Some(deadline.map_or(hold_due, |cur| cur.min(hold_due)));
            }
        }
        let timeout_ms: c_int = match deadline {
            None => -1,
            Some(at) => at
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(c_int::MAX as u128) as c_int,
        };

        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                log(&format!("tv-input: poll error: {err}"));
                thread::sleep(Duration::from_millis(200));
            }
            continue;
        }

        // Drain wakeup pipe.
        if wake_rx >= 0 && !fds.is_empty() && (fds[0].revents & libc::POLLIN) != 0 {
            let mut buf = [0u8; 64];
            while unsafe { libc::read(wake_rx, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
            // Re-sync devices on config changes in case a remote appeared.
            if !shared
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .rules
                .is_empty()
            {
                rescan_at = Some(Instant::now());
            }
        }

        // Drain inotify events and schedule a brief debounced rescan so udev
        // finishes creating the node before we inspect it.
        if let Some(idx) = inotify_idx {
            if (fds[idx].revents & libc::POLLIN) != 0 {
                let mut buf = [0u8; 1024];
                while unsafe { libc::read(inotify_fd, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
                rescan_at = Some(Instant::now() + Duration::from_millis(150));
            }
        }

        // Snapshot latest rules before processing events.
        let rules = shared
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .rules
            .clone();
        let now = Instant::now();

        let mut dropped = Vec::new();
        for (i, dev) in devices.iter_mut().enumerate() {
            let revents = fds[dev_start + i].revents;
            if (revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
                dropped.push(i);
                continue;
            }
            if (revents & libc::POLLIN) != 0 {
                let mut events = [InputEvent {
                    time: libc::timeval {
                        tv_sec: 0,
                        tv_usec: 0,
                    },
                    type_: 0,
                    code: 0,
                    value: 0,
                }; 32];
                loop {
                    let n = unsafe {
                        libc::read(
                            dev.fd,
                            events.as_mut_ptr().cast(),
                            events.len() * size_of::<InputEvent>(),
                        )
                    };
                    if n <= 0 {
                        if n < 0 {
                            let err = std::io::Error::last_os_error();
                            if err.raw_os_error() == Some(libc::ENODEV) {
                                dropped.push(i);
                            }
                        }
                        break;
                    }
                    let count = (n as usize) / size_of::<InputEvent>();
                    for ev in &events[..count] {
                        let outputs = dev.filter.push(
                            RawEvent {
                                type_: ev.type_,
                                code: ev.code,
                                value: ev.value,
                            },
                            now,
                            &rules,
                        );
                        dev.dispatch(outputs, &launch_tx);
                    }
                }
            }
            let expired = dev.filter.poll_expired(now);
            dev.dispatch(expired, &launch_tx);
        }

        if !dropped.is_empty() {
            dropped.sort_unstable();
            dropped.dedup();
            for idx in dropped.into_iter().rev() {
                let dev = devices.remove(idx);
                own_sysnames.remove(&dev.own_sysname);
                log(&format!(
                    "tv-input: detached {} ({})",
                    dev.event_name, dev.dev_name
                ));
            }
            update_status(&shared, &devices, rules.len(), Vec::new());
            rescan_at = Some(Instant::now() + Duration::from_millis(250));
        }
    }
}

fn update_status(
    shared: &Shared,
    devices: &[GrabbedDevice],
    active_rules: usize,
    errors: Vec<String>,
) {
    let mut state = shared
        .state
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    state.status = RouterStatus {
        grabbed: devices.iter().map(|dev| dev.dev_name.clone()).collect(),
        active_rules,
        errors,
    };
}

/// Scan `/dev/input/event*` and grab any matching physical remote not already
/// grabbed (never grabbing our own `uinput` clones).
fn sync_devices(
    devices: &mut Vec<GrabbedDevice>,
    own_sysnames: &mut HashSet<String>,
    log: fn(&str),
) -> Vec<String> {
    let mut errors = Vec::new();
    let Ok(entries) = fs::read_dir("/dev/input") else {
        return vec!["could not read /dev/input".into()];
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.starts_with("event").then_some(name)
        })
        .collect();
    names.sort();

    for event_name in names {
        if devices.iter().any(|dev| dev.event_name == event_name) {
            continue;
        }
        // Check sysfs parent inputNN to ensure we never grab our own uinput device.
        if let Some(sysname) = event_sysname(&event_name) {
            if own_sysnames.contains(&sysname) {
                continue;
            }
        }
        match try_grab(&event_name) {
            Ok(Some(dev)) => {
                log(&format!(
                    "tv-input: grabbed /dev/input/{} ({}) -> virtual {}",
                    dev.event_name, dev.dev_name, dev.own_sysname
                ));
                own_sysnames.insert(dev.own_sysname.clone());
                devices.push(dev);
            }
            Ok(None) => {}
            Err(error) => {
                log(&format!("tv-input: /dev/input/{event_name}: {error}"));
                errors.push(format!("{event_name}: {error}"));
            }
        }
    }
    errors
}

fn event_sysname(event_name: &str) -> Option<String> {
    let link = fs::read_link(format!("/sys/class/input/{event_name}/device")).ok()?;
    link.file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

fn try_grab(event_name: &str) -> Result<Option<GrabbedDevice>, String> {
    let path = CString::new(format!("/dev/input/{event_name}")).unwrap();
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Ok(None);
    }

    let mut name_buf = [0u8; 80];
    let name_len = unsafe { libc::ioctl(fd, eviocgname(name_buf.len()), name_buf.as_mut_ptr()) };
    if name_len < 0 {
        unsafe { libc::close(fd) };
        return Ok(None);
    }
    let dev_name = unsafe { CStr::from_ptr(name_buf.as_ptr().cast()) }
        .to_string_lossy()
        .into_owned();

    let mut ev_bits = [0u8; (EV_MAX / 8) + 1];
    if unsafe { libc::ioctl(fd, eviocgbit(0, ev_bits.len()), ev_bits.as_mut_ptr()) } < 0
        || !bit_set(&ev_bits, EV_KEY)
    {
        unsafe { libc::close(fd) };
        return Ok(None);
    }

    let mut key_bits = [0u8; (KEY_MAX / 8) + 1];
    if unsafe {
        libc::ioctl(
            fd,
            eviocgbit(EV_KEY as u8, key_bits.len()),
            key_bits.as_mut_ptr(),
        )
    } < 0
    {
        unsafe { libc::close(fd) };
        return Ok(None);
    }

    if !should_grab_device(&dev_name, &key_bits) {
        unsafe { libc::close(fd) };
        return Ok(None);
    }

    let mut id = InputId::default();
    let _ = unsafe { libc::ioctl(fd, EVIOCGID, &mut id as *mut InputId as *mut c_void) };

    let mut rel_bits = [0u8; (REL_MAX / 8) + 1];
    let has_rel = bit_set(&ev_bits, EV_REL)
        && unsafe {
            libc::ioctl(
                fd,
                eviocgbit(EV_REL as u8, rel_bits.len()),
                rel_bits.as_mut_ptr(),
            )
        } >= 0;

    let mut msc_bits = [0u8; (MSC_MAX / 8) + 1];
    let has_msc = bit_set(&ev_bits, EV_MSC)
        && unsafe {
            libc::ioctl(
                fd,
                eviocgbit(EV_MSC as u8, msc_bits.len()),
                msc_bits.as_mut_ptr(),
            )
        } >= 0;

    let mut prop_bits = [0u8; (INPUT_PROP_MAX / 8) + 1];
    let has_props =
        unsafe { libc::ioctl(fd, eviocgprop(prop_bits.len()), prop_bits.as_mut_ptr()) } >= 0;

    // Create matching /dev/uinput clone before grabbing the physical node so
    // the virtual device is ready to accept events immediately.
    let (uinput_fd, own_sysname) = match create_uinput_clone(
        &dev_name,
        id,
        &key_bits,
        has_rel.then_some(&rel_bits),
        has_msc.then_some(&msc_bits),
        has_props.then_some(&prop_bits),
    ) {
        Ok(pair) => pair,
        Err(error) => {
            unsafe { libc::close(fd) };
            return Err(error);
        }
    };

    if unsafe { libc::ioctl(fd, EVIOCGRAB, 1 as c_int) } < 0 {
        let error = format!("EVIOCGRAB failed: {}", std::io::Error::last_os_error());
        unsafe {
            libc::ioctl(uinput_fd, UI_DEV_DESTROY);
            libc::close(uinput_fd);
            libc::close(fd);
        }
        return Err(error);
    }

    Ok(Some(GrabbedDevice {
        event_name: event_name.to_owned(),
        dev_name,
        fd,
        uinput_fd,
        own_sysname,
        filter: DeviceFilter::new(),
    }))
}

fn create_uinput_clone(
    dev_name: &str,
    id: InputId,
    key_bits: &[u8],
    rel_bits: Option<&[u8]>,
    msc_bits: Option<&[u8]>,
    prop_bits: Option<&[u8]>,
) -> Result<(c_int, String), String> {
    let uinput_path = CString::new("/dev/uinput").unwrap();
    let ufd = unsafe {
        libc::open(
            uinput_path.as_ptr(),
            libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if ufd < 0 {
        return Err(format!(
            "open /dev/uinput: {}",
            std::io::Error::last_os_error()
        ));
    }

    let fail = |msg: &str, fd: c_int| -> Result<(c_int, String), String> {
        let err = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        Err(format!("{msg}: {err}"))
    };

    // Intentionally skip EV_REP: source repeat events (value == 2) are
    // forwarded verbatim, so enabling EV_REP on uinput would double-fire them.
    if unsafe { libc::ioctl(ufd, UI_SET_EVBIT, EV_SYN as c_int) } < 0
        || unsafe { libc::ioctl(ufd, UI_SET_EVBIT, EV_KEY as c_int) } < 0
    {
        return fail("UI_SET_EVBIT(EV_KEY)", ufd);
    }
    for code in 0..=(KEY_MAX as u16) {
        if bit_set(key_bits, code) {
            let _ = unsafe { libc::ioctl(ufd, UI_SET_KEYBIT, code as c_int) };
        }
    }
    if let Some(rel) = rel_bits {
        if unsafe { libc::ioctl(ufd, UI_SET_EVBIT, EV_REL as c_int) } == 0 {
            for code in 0..=(REL_MAX as u16) {
                if bit_set(rel, code) {
                    let _ = unsafe { libc::ioctl(ufd, UI_SET_RELBIT, code as c_int) };
                }
            }
        }
    }
    if let Some(msc) = msc_bits {
        if unsafe { libc::ioctl(ufd, UI_SET_EVBIT, EV_MSC as c_int) } == 0 {
            for code in 0..=(MSC_MAX as u16) {
                if bit_set(msc, code) {
                    let _ = unsafe { libc::ioctl(ufd, UI_SET_MSCBIT, code as c_int) };
                }
            }
        }
    }
    if let Some(props) = prop_bits {
        for prop in 0..=(INPUT_PROP_MAX as u16) {
            if bit_set(props, prop) {
                let _ = unsafe { libc::ioctl(ufd, UI_SET_PROPBIT, prop as c_int) };
            }
        }
    }

    let mut setup: UinputSetup = unsafe { zeroed() };
    setup.id = id;
    let bytes = dev_name.as_bytes();
    let copy_len = bytes.len().min(setup.name.len() - 1);
    setup.name[..copy_len].copy_from_slice(&bytes[..copy_len]);

    if unsafe {
        libc::ioctl(
            ufd,
            UI_DEV_SETUP,
            &setup as *const UinputSetup as *const c_void,
        )
    } < 0
    {
        return fail("UI_DEV_SETUP", ufd);
    }
    if unsafe { libc::ioctl(ufd, UI_DEV_CREATE) } < 0 {
        return fail("UI_DEV_CREATE", ufd);
    }

    let mut sysbuf = [0u8; 64];
    let sysname =
        if unsafe { libc::ioctl(ufd, ui_get_sysname(sysbuf.len()), sysbuf.as_mut_ptr()) } >= 0 {
            unsafe { CStr::from_ptr(sysbuf.as_ptr().cast()) }
                .to_string_lossy()
                .into_owned()
        } else {
            let _ = unsafe { libc::ioctl(ufd, UI_DEV_DESTROY) };
            return fail("UI_GET_SYSNAME", ufd);
        };

    Ok((ufd, sysname))
}
