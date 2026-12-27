//! A daemon's control socket, and who is on the other end of it.
// ponytail: tv-authd has its own rustix-based copy; it is a static musl
// binary and does not link tv-tizen.

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{chown, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;

/// A socket at `path` that only root and the `users` group (100) can open.
pub fn listen(path: &str) -> io::Result<UnixListener> {
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    let _ = chown(path, Some(0), Some(100));
    Ok(listener)
}

/// Whether a client connected before `timeout`.
pub fn wait_readable(listener: &UnixListener, timeout: Duration) -> bool {
    let mut poll = libc::pollfd {
        fd: listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
    unsafe { libc::poll(&mut poll, 1, millis) > 0 }
}

/// uid and SMACK label of the peer (`SO_PEERCRED`, `SO_PEERSEC`).
pub fn credentials(stream: &UnixStream) -> io::Result<(u32, String)> {
    let fd = stream.as_raw_fd();
    let mut credentials = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut label = [0_u8; 256];
    let mut length = label.len() as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERSEC,
            label.as_mut_ptr().cast(),
            &mut length,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let label = &label[..(length as usize).min(label.len())];
    let label = String::from_utf8_lossy(label)
        .trim_end_matches('\0')
        .to_owned();
    Ok((credentials.uid, label))
}
