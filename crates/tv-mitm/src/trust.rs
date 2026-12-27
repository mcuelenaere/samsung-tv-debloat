//! Makes web apps trust a CA of ours. Tizen's web engine ignores `/etc/ssl`;
//! it trusts the CAs in one NSS database in the owner's home, **which all web
//! apps share**. So constrain the CA to the one name it is for, and delete its
//! key once it has signed.
//!
//! NSS wants a process of its own, so tv-patchd runs itself for it: see
//! [`run_if_child`].

use std::fs;
use std::io;
use std::process::Command;
use std::time::SystemTime;
use tv_tweak::log;

const DATABASE: &str = "/opt/usr/home/owner/.pki/nssdb";
const CERTIFICATES: &str = "/opt/usr/home/owner/.pki/nssdb/cert9.db";
const CHILD: &str = "nss-trust";
const OWNER_UID: u32 = 5001;
const USERS_GID: u32 = 100;

/// One CA, known in the database by its nickname.
pub struct Trust {
    nickname: &'static str,
    /// The database, as last seen with this CA in it.
    seen: Option<SystemTime>,
}

impl Trust {
    pub const fn new(nickname: &'static str) -> Self {
        Self {
            nickname,
            seen: None,
        }
    }

    /// Have the CA in the file `der` trusted; `changed` = it is a new one.
    /// Does nothing while the database stays as it was. The web engine
    /// recreates it after some firmware updates.
    pub fn add(&mut self, der: &str, changed: bool) -> Result<(), String> {
        let modified = || fs::metadata(CERTIFICATES).and_then(|metadata| metadata.modified());
        let now = modified().map_err(|error| format!("{CERTIFICATES}: {error}"))?;
        if changed || self.seen != Some(now) {
            run_child(&[self.nickname, der])?;
            log(&format!("web apps trust \"{}\"", self.nickname));
            self.seen = modified().ok();
        }
        Ok(())
    }

    pub fn remove(&mut self) -> Result<(), String> {
        self.seen = None;
        if fs::metadata(CERTIFICATES).is_ok() {
            run_child(&[self.nickname])?;
            log(&format!("web apps no longer trust \"{}\"", self.nickname));
        }
        Ok(())
    }
}

fn run_child(args: &[&str]) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    tv_tweak::run(Command::new(program).arg(CHILD).args(args))
}

/// First thing in tv-patchd's `main`: when this process is the one
/// [`Trust`] started, do its work and exit.
pub fn run_if_child() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        [CHILD, nickname] => child(nickname, None),
        [CHILD, nickname, der] => child(nickname, Some(der)),
        _ => return,
    };
    if let Err(error) = result {
        eprintln!("{CHILD}: {error}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn child(nickname: &str, der: Option<&str>) -> io::Result<()> {
    let ca = der.map(fs::read).transpose()?;
    become_owner("User")?;
    tv_tizen::nss::set_ca(DATABASE, nickname, ca.as_deref()).map_err(io::Error::other)
}

/// Continue as the owner user with this SMACK label, for good. Apps can write
/// to the folders their certificates are in, so root must not follow what is
/// in them; new files also get the right owner.
pub fn become_owner(label: &str) -> io::Result<()> {
    fs::write("/proc/self/attr/current", label)?;
    unsafe {
        if libc::setgroups(0, std::ptr::null()) != 0
            || libc::setgid(USERS_GID) != 0
            || libc::setuid(OWNER_UID) != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
