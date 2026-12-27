//! Points a host name at a listener of ours, for the whole TV.
//! tv-blockd is the only writer of `/etc/hosts`; every 2 s it adds what is in
//! [`FILE`]. tv-patchd's unit removes that file however tv-patchd ends, so an
//! app then reaches the real site again.
//!
//! A file and not a request on tv-blockd's socket: systemd can remove it when
//! tv-patchd was killed, and a restarted tv-blockd finds it again.
//!
//! Only the thread that runs the tweaks may change the file.

use std::fs;
use std::io;
use std::thread;
use std::time::{Duration, Instant};

const FILE: &str = "/run/tv-suite/hosts.redirect";
/// PID 1's mount namespace, which app namespaces follow.
const HOSTS: &str = "/proc/1/root/etc/hosts";
const WAIT: Duration = Duration::from_secs(10);

/// Points `host` at `address`; whether that works yet (it needs tv-blockd).
pub fn add(address: &str, host: &str) -> io::Result<bool> {
    let line = format!("{address} {host}");
    let current = fs::read_to_string(FILE).unwrap_or_default();
    if listed(&current, &line) {
        return Ok(active(&line));
    }
    fs::write(FILE, format!("{}{line}\n", without(&current, &line)))?;
    Ok(wait(&line, true))
}

/// Points `host` back at the real one; `false` = tv-blockd did not do that,
/// and the redirect stays, because apps still come here.
pub fn remove(address: &str, host: &str) -> io::Result<bool> {
    if !withdraw(address, host)? || wait(&format!("{address} {host}"), false) {
        return Ok(true);
    }
    add(address, host).map(|_| false)
}

/// Asks for the redirect to go, without waiting; whether there was one.
pub fn withdraw(address: &str, host: &str) -> io::Result<bool> {
    let line = format!("{address} {host}");
    let current = fs::read_to_string(FILE).unwrap_or_default();
    if !listed(&current, &line) {
        return Ok(false);
    }
    let rest = without(&current, &line);
    if rest.is_empty() {
        fs::remove_file(FILE)?;
    } else {
        fs::write(FILE, rest)?;
    }
    Ok(true)
}

fn listed(text: &str, line: &str) -> bool {
    text.lines().any(|other| other == line)
}

fn without(text: &str, line: &str) -> String {
    text.lines()
        .filter(|other| *other != line)
        .map(|other| format!("{other}\n"))
        .collect()
}

fn active(line: &str) -> bool {
    fs::read_to_string(HOSTS).is_ok_and(|hosts| listed(&hosts, line))
}

fn wait(line: &str, wanted: bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while active(line) != wanted {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(200));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_other_redirects_alone() {
        let text = "127.0.0.2 a.example\n127.0.0.3 b.example\n";
        assert!(listed(text, "127.0.0.2 a.example"));
        assert!(!listed(text, "127.0.0.2 a.exam"));
        assert_eq!(
            without(text, "127.0.0.2 a.example"),
            "127.0.0.3 b.example\n"
        );
        assert_eq!(without("127.0.0.2 a.example\n", "127.0.0.2 a.example"), "");
    }
}
